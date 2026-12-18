use tempfile::NamedTempFile;
use crate::db::DbPool;

#[allow(dead_code)]
pub fn setup_test_db() -> (NamedTempFile, DbPool, i32) {
    use crate::models::users::create_user;
    use diesel::SqliteConnection;
    use diesel::r2d2::{ConnectionManager, Pool};

    let tmp = NamedTempFile::new().unwrap();
    let db_url = tmp.path().to_str().unwrap().to_string();

    let manager = ConnectionManager::<SqliteConnection>::new(db_url);
    let pool = Pool::builder().build(manager).unwrap();

    {
        let mut conn = pool.get().unwrap();
        let _ = crate::db::run_migrations(&mut conn);

        let this_user_id = create_user(&mut conn,
             "testuser", Some("test@example.com"))
            .unwrap().id;
        return (tmp, pool, this_user_id);
    }
}

/// Minimal draft fixtures use the actual ledger DDL rather than duplicating its schema.
#[cfg(test)]
pub fn install_draft_graph(conn: &mut diesel::SqliteConnection) {
    use diesel::connection::SimpleConnection;
    conn.batch_execute("CREATE TABLE IF NOT EXISTS hosts(id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS users(id INTEGER PRIMARY KEY);
        INSERT OR IGNORE INTO hosts(id) VALUES (1),(2);
        INSERT OR IGNORE INTO users(id) VALUES (7),(8),(9);").unwrap();
    conn.batch_execute(include_str!("../../migrations/2026-03-07-165116_ledger_recreate_schema/up.sql")).unwrap();
    // The checked-in April DDL assumes these columns already exist on deployed databases.
    conn.batch_execute("ALTER TABLE entities ADD COLUMN entity_type_id TEXT;
        ALTER TABLE entities ADD COLUMN canonical_entity_id TEXT;").unwrap();
    conn.batch_execute(include_str!("../../migrations/2026-04-03-143221_entitiesUpdates/up.sql")).unwrap();
    conn.batch_execute(include_str!("../../migrations/2026-11-05-000002_draft_graph/up.sql")).unwrap();
}
