use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use serde::{Deserialize, Serialize};

use crate::schema::memberships;

#[derive(Queryable, Serialize, Deserialize, Debug, Clone)]
pub struct Membership {
    pub id: i32,
    pub user_id: i32,
    pub role_id: i32,
    pub host_id: i32,

    pub active: bool,
    pub created_at: chrono::NaiveDateTime,
    pub ended_at: Option<chrono::NaiveDateTime>,
}

#[derive(Insertable, Deserialize)]
#[diesel(table_name = memberships)]
pub struct NewMembership {
    pub user_id: i32,
    pub role_id: i32,
    pub host_id: i32,
    pub active: bool,
    
}

pub fn create_membership(
    conn: &mut SqliteConnection,
    new: &NewMembership,
) -> QueryResult<Membership> {
    diesel::insert_into(memberships::table)
        .values(new)
        .execute(conn)?;

    memberships::table.order(memberships::id.desc()).first(conn)
}

pub fn get_memberships(conn: &mut SqliteConnection) -> QueryResult<Vec<Membership>> {
    memberships::table.load(conn)
}

pub fn get_memberships_for_user(
    conn: &mut SqliteConnection,
    user_id: i32,
) -> QueryResult<Vec<Membership>> {
    memberships::table
        .filter(memberships::user_id.eq(user_id))
        .load(conn)
}

pub fn _deactivate_membership(conn: &mut SqliteConnection, id: i32) -> QueryResult<Membership> {
    diesel::update(memberships::table.find(id))
        .set(memberships::active.eq(false))
        .execute(conn)?;

    memberships::table.find(id).first(conn)
}

pub fn delete_membership(conn: &mut SqliteConnection, id: i32) -> QueryResult<usize> {
    diesel::delete(memberships::table.find(id)).execute(conn)
}

/// Grant the initial member role for a site; never undo a previous revocation.
pub fn ensure_initial_membership(
    conn: &mut SqliteConnection,
    user: i32,
    host: i32,
) -> QueryResult<()> {
    use crate::schema::{hosts, roles};
    conn.transaction(|conn| {
        let valid_host = hosts::table.find(host).filter(hosts::active.eq(true))
            .filter(hosts::id.ne(0)).select(hosts::id).first::<i32>(conn).optional()?;
        if valid_host.is_none() {
            return Ok(());
        }
        let previous = memberships::table.filter(memberships::user_id.eq(user))
            .filter(memberships::host_id.eq(host)).select(memberships::id)
            .first::<i32>(conn).optional()?;
        if previous.is_none() {
            let member_role = roles::table.filter(roles::name.eq("member"))
                .select(roles::id).first::<i32>(conn)?;
            diesel::insert_into(memberships::table).values(&NewMembership {
                user_id: user, host_id: host, role_id: member_role, active: true,
            }).on_conflict_do_nothing().execute(conn)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod initial_membership_tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    #[test]
    fn defaults_are_host_specific_repeatable_and_preserve_revocations() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute("CREATE TABLE hosts(id INTEGER PRIMARY KEY, active BOOLEAN NOT NULL);
            INSERT INTO hosts VALUES (0, 0), (1, 1), (2, 1);
            CREATE TABLE roles(id INTEGER PRIMARY KEY, name TEXT NOT NULL);
            INSERT INTO roles VALUES (1, 'member');
            CREATE TABLE memberships(id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL,
                role_id INTEGER NOT NULL, host_id INTEGER NOT NULL, active BOOLEAN NOT NULL,
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, ended_at TIMESTAMP);").unwrap();
        ensure_initial_membership(&mut conn, 7, 0).unwrap();
        ensure_initial_membership(&mut conn, 7, 1).unwrap();
        ensure_initial_membership(&mut conn, 7, 1).unwrap();
        assert_eq!(get_memberships(&mut conn).unwrap().len(), 1);
        diesel::update(memberships::table).set(memberships::active.eq(false)).execute(&mut conn).unwrap();
        ensure_initial_membership(&mut conn, 7, 1).unwrap();
        assert!(!get_memberships(&mut conn).unwrap()[0].active);
        ensure_initial_membership(&mut conn, 7, 2).unwrap();
        assert_eq!(get_memberships(&mut conn).unwrap().len(), 2);
    }
}
