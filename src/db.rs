
use diesel::r2d2::{ConnectionManager, Pool, PooledConnection};
use diesel::{ sql_query, sql_types::Text, QueryResult, QueryableByName, RunQueryDsl, SqliteConnection};

use diesel::sql_types::{Integer,  Nullable, Timestamp};
use serde::Serialize;

/// Alias for a pooled connection
pub type DbConn = PooledConnection<ConnectionManager<SqliteConnection>>;
pub type DbPool = Pool<ConnectionManager<SqliteConnection>> ;


/// SQLite serializes writers even when requests run on separate workers.
/// Apply connection-local settings to every connection, including replacements.
#[derive(Debug)]
struct SqliteOptions;
impl diesel::r2d2::CustomizeConnection<SqliteConnection, diesel::r2d2::Error> for SqliteOptions {
    fn on_acquire(&self, conn: &mut SqliteConnection) -> Result<(), diesel::r2d2::Error> {
        use diesel::connection::SimpleConnection;
        conn.batch_execute("PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON;")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

pub fn create_pool(url: &str) -> Result<DbPool, Box<dyn std::error::Error>> {
    use diesel::{Connection, connection::SimpleConnection};
    // Set the persistent journal mode once, before opening the worker pool.
    // Changing journal mode on every checkout would itself contend for locks.
    let mut startup = SqliteConnection::establish(url)?;
    startup.batch_execute("PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL;")?;
    let pool = Pool::builder()
        .connection_customizer(Box::new(SqliteOptions))
        .build(ConnectionManager::<SqliteConnection>::new(url))?;
    Ok(pool)
}

use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

use crate::errors::app_error::AppError;

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!();

pub fn run_migrations(conn: &mut SqliteConnection) -> Result<(), AppError> {
    // SQLite needs this for foreign keys to actually work
    diesel::sql_query("PRAGMA foreign_keys = ON;")
        .execute(conn)?;

    // Run all pending migrations
    conn.run_pending_migrations(MIGRATIONS)
        .map(|_| ())
        .map_err(|e| {
            log::error!("Database migrations failed: {:?}", e);
            AppError::Internal("Database migrations failed".to_string())
        })
}



#[derive(QueryableByName, Serialize, Debug)]
pub struct PendingRegistration {
    #[diesel(sql_type = Integer)]
    pub registration_id: i32,

    #[diesel(sql_type = Text)]
    pub event_id: String,
    
    #[diesel(sql_type = Integer)]
    pub user_id: i32,
    
    #[diesel(sql_type = Text)]
    pub person_name: String,
    
    #[diesel(sql_type = Text)]
    pub email: String,
    #[diesel(sql_type = Text)]
    pub phone: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub source: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    pub comments: Option<String>,
    #[diesel(sql_type = Timestamp)]
    pub event_created_at: chrono::NaiveDateTime,
    #[diesel(sql_type = Text)]
    pub username: String,
}



pub fn load_pending_registrations(
    conn: &mut SqliteConnection,
    event_id: &str,
) -> QueryResult<Vec<PendingRegistration>> {
    sql_query(
        r#"
        SELECT 
            r.id registration_id, 
            r.event_id event_id,
            u.id user_id,
            u.username, 
            r.name person_name,
            r.email as email,
            r.source as source,
            r.phone as phone,
            r.comments as comments,
            e.created_at event_created_at
        FROM registration r
        JOIN users u ON u.id = r.user_id
        JOIN events e ON e.id = r.event_id
        WHERE r.event_id = ? AND r.attend = 1
        AND NOT EXISTS (
            SELECT 1 FROM ticket t
            WHERE t.user_id = r.user_id AND t.event_id = r.event_id
        )
        "#
    )
    .bind::<Text, _>(event_id)
    .load::<PendingRegistration>(conn)
}

#[cfg(test)]
mod concurrency_tests {
    use super::*;
    use diesel::{Connection, connection::SimpleConnection, sql_types::BigInt};
    use std::sync::{Arc, Barrier};
    #[derive(QueryableByName)]
    struct Count { #[diesel(sql_type=BigInt)] count: i64 }

    #[test]
    fn default_connections_reproduce_lock_and_configured_workers_preserve_all_writes() {
        let file=tempfile::NamedTempFile::new().unwrap();
        let path=file.path().to_str().unwrap();
        let mut raw=SqliteConnection::establish(path).unwrap();
        raw.batch_execute("CREATE TABLE writes(id INTEGER PRIMARY KEY, worker INTEGER);").unwrap();
        let mut other=SqliteConnection::establish(path).unwrap();
        raw.batch_execute("BEGIN IMMEDIATE;").unwrap();
        assert!(diesel::sql_query("INSERT INTO writes(worker) VALUES(0)").execute(&mut other).is_err());
        raw.batch_execute("ROLLBACK;").unwrap();
        drop(raw);drop(other);
        let pool=create_pool(path).unwrap();
        let barrier=Arc::new(Barrier::new(8));
        let threads=(0..8).map(|worker|{
            let pool=pool.clone();let barrier=barrier.clone();
            std::thread::spawn(move||{
                let mut c=pool.get().unwrap();barrier.wait();
                for _ in 0..30 {
                    c.immediate_transaction::<_,diesel::result::Error,_>(|c|{
                        diesel::sql_query("INSERT INTO writes(worker) VALUES(?)").bind::<Integer,_>(worker).execute(c)?;
                        Ok(())
                    }).unwrap();
                    diesel::sql_query("SELECT COUNT(*) AS count FROM writes").get_result::<Count>(&mut c).unwrap();
                }
            })
        }).collect::<Vec<_>>();
        for t in threads {t.join().unwrap();}
        let count=diesel::sql_query("SELECT COUNT(*) AS count FROM writes").get_result::<Count>(&mut pool.get().unwrap()).unwrap().count;
        assert_eq!(count,240);
    }

    #[test]
    fn busy_writer_waits_for_commit_and_wal_reader_still_completes() {
        let file=tempfile::NamedTempFile::new().unwrap();let pool=create_pool(file.path().to_str().unwrap()).unwrap();
        let mut writer=pool.get().unwrap();writer.batch_execute("CREATE TABLE counter(value INTEGER); INSERT INTO counter VALUES(0); BEGIN IMMEDIATE; UPDATE counter SET value=1;").unwrap();
        let mut reader=pool.get().unwrap();
        assert_eq!(diesel::sql_query("SELECT value AS count FROM counter").get_result::<Count>(&mut reader).unwrap().count,0);
        let barrier=Arc::new(Barrier::new(2));let ready=barrier.clone();let other=pool.clone();
        let thread=std::thread::spawn(move||{let mut c=other.get().unwrap();ready.wait();diesel::sql_query("UPDATE counter SET value=value+1").execute(&mut c).unwrap();});
        barrier.wait();std::thread::sleep(std::time::Duration::from_millis(150));writer.batch_execute("COMMIT;").unwrap();thread.join().unwrap();
        assert_eq!(diesel::sql_query("SELECT value AS count FROM counter").get_result::<Count>(&mut reader).unwrap().count,2);
    }
}
