use crate::db::{DbConn, DbPool};
use crate::errors::app_error::AppError;
use crate::schema::hosts::dsl::*;
use diesel::prelude::*;
use serde::Serialize;
use crate::schema::hosts::dsl::hosts as hosts_dsl;

/// DB struct for hosts
#[derive(Queryable, Serialize)]
pub struct Host {
    pub id: i32,
    pub slug: String,
    pub host_name: String,
    pub display_name: String,
    pub base_url: String,
    pub created_at: chrono::NaiveDateTime,
    pub active: bool,
}



#[derive(Clone)]
pub struct HostDomain {
    service: HostsService,
}

impl HostDomain {
    pub fn new(pool: DbPool) -> Self {
        Self {
            service: HostsService::new(pool),
        }
    }

    pub fn get_host_by_name(
        &self,
        host_name_str: &str,
    ) -> Result<Host, AppError> {
        self.service.get_host_by_name(host_name_str)
    }

    pub fn get_host_list(&self) -> Result<Vec<Host>, AppError> {
        self.service.get_host_list()
    }

    pub fn setup_hosts(&self) -> Result<Vec<Host>, AppError> {
        let mut conn = self.service.db_conn()?;
        setup_hosts(&mut conn)?;
        hosts_dsl.load::<Host>(&mut conn).map_err(AppError::Db)
    }

}

#[derive(Clone)]
pub struct HostsService {
    db_pool: DbPool,
}

impl HostsService {
    pub fn new(db_pool: DbPool) -> Self {
        Self { db_pool }
    }

    pub fn db_conn(&self) -> Result<DbConn, AppError> {
        self.db_pool
            .get()
            .map_err(|err| AppError::User(err.to_string()))
    }

    pub fn get_host_list(&self) -> Result<Vec<Host>, AppError> {
        let mut conn = self.db_conn()?;
        match hosts_dsl.load::<Host>(&mut conn) {
            Ok(hosts_list) => Ok(hosts_list),
            Err(e) => Err(AppError::Db(e)),
        }
            
    }

    pub fn get_host_by_name(&self, host_name_str: &str) -> Result<Host, AppError> {
        let mut conn = self.db_conn()?;
    
        let host_entry = hosts
            .filter(host_name.eq(host_name_str))
            .first::<Host>(&mut conn)
            .optional()
            .map_err(AppError::Db)?;

        // If not found, return a fallback "Unknown" host
        let host_entry = match host_entry {
            Some(host) => host,
            None => Host {
                id: 0,                     // your reserved ID for unknown
                slug: "unknown".into(),
                host_name: "unknown".into(),
                display_name: "Unknown Host".into(),
                base_url: "".into(),
                created_at: chrono::Utc::now().naive_utc(),
                active: false,
            },
        };
        Ok(host_entry)
    }
}

/// Add known site identities without replacing IDs or changing existing records.
fn setup_hosts(conn: &mut diesel::SqliteConnection) -> Result<(), AppError> {
    conn.transaction(|conn| {
        for (site_slug, hostname, title) in [
            ("regenerateskagit", "regenerateskagit.org", "Regenerate Skagit"),
            ("dev", "dev.regenerateskagit.org", "[DEV] Regenerate Skagit"),
            ("revillagesociety", "revillagesociety.org", "Revillage Society"),
            ("workshop", "workshop.schappet.com", "Workshop"),
            ("my-regenerateskagit", "my.regenerateskagit.org", "My Regenerate Skagit"),
        ] {
            if hosts_dsl.filter(host_name.eq(hostname)).first::<Host>(conn).optional()?.is_none() {
                diesel::insert_into(hosts_dsl).values((
                    slug.eq(site_slug), host_name.eq(hostname), display_name.eq(title),
                    base_url.eq(format!("https://{hostname}")), active.eq(true),
                )).execute(conn)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod setup_tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    #[test]
    fn setup_is_repeatable_and_preserves_existing_hosts() {
        let mut conn = diesel::SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-02-11-010643_newHostTable/up.sql")).unwrap();
        setup_hosts(&mut conn).unwrap();
        diesel::update(hosts_dsl.filter(host_name.eq("workshop.schappet.com")))
            .set(display_name.eq("Custom Workshop")).execute(&mut conn).unwrap();
        setup_hosts(&mut conn).unwrap();
        assert_eq!(hosts_dsl.count().get_result::<i64>(&mut conn).unwrap(), 6);
        let workshop = hosts_dsl.filter(host_name.eq("workshop.schappet.com")).first::<Host>(&mut conn).unwrap();
        assert_eq!(workshop.display_name, "Custom Workshop");
    }
}
