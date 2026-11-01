//! Credentials, sample limits, approval and replacement are serialized in SQLite transactions.
use super::iot_metrics::{self, Reading, SaveOutcome};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Text},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum Error {
    Database(diesel::result::Error),
    Unavailable,
    Forbidden,
    Conflict,
    RateLimited,
    NotFound,
}
impl From<diesel::result::Error> for Error {
    fn from(e: diesel::result::Error) -> Self {
        Self::Database(e)
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Provisional,
    Approved,
    Revoked,
}
impl Status {
    fn parse(s: &str) -> Result<Self, Error> {
        match s {
            "provisional" => Ok(Self::Provisional),
            "approved" => Ok(Self::Approved),
            "revoked" => Ok(Self::Revoked),
            _ => Err(Error::Forbidden),
        }
    }
}
#[derive(QueryableByName)]
struct Enrollment {
    #[diesel(sql_type = Integer)]
    id: i32,
    #[diesel(sql_type = Integer)]
    host_id: i32,
    #[diesel(sql_type = Text)]
    device_id: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Text)]
    metadata_json: String,
    #[diesel(sql_type = BigInt)]
    created_at_unix: i64,
}
#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}
#[derive(QueryableByName)]
struct Sample {
    #[diesel(sql_type = Text)]
    reading_json: String,
    #[diesel(sql_type = BigInt)]
    received_at_unix: i64,
}
#[derive(Serialize)]
pub struct Submission {
    pub ok: bool,
    pub status: Status,
    pub device_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_id: Option<String>,
    pub metric_duplicate: bool,
    pub sample_recorded: bool,
    pub sample_count: usize,
    pub retry_after_seconds: u32,
}
pub fn token_hash(token: &str) -> Option<String> {
    // 256-bit random token, encoded as exactly 64 lowercase hex characters.
    if token.len() != 64
        || !token
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return None;
    }
    Some(format!("{:x}", Sha256::digest(token.as_bytes())))
}
fn samples(conn: &mut SqliteConnection, id: i32) -> QueryResult<Vec<Sample>> {
    diesel::sql_query("SELECT reading_json, received_at_unix FROM iot_samples WHERE enrollment_id = ? ORDER BY received_at_unix, report_id")
        .bind::<Integer,_>(id).load(conn)
}
fn decode(s: &str) -> Result<Value, Error> {
    serde_json::from_str(s)
        .map_err(|e| Error::Database(diesel::result::Error::DeserializationError(Box::new(e))))
}
pub fn submit(
    conn: &mut SqliteConnection,
    host: i32,
    device: &str,
    hash: &str,
    metadata: &Value,
    reading: Option<&Reading>,
    now: i64,
) -> Result<Submission, Error> {
    diesel::sql_query("PRAGMA busy_timeout=2500").execute(conn)?;
    conn.immediate_transaction(|conn| {
        if host <= 0 { return Err(Error::Forbidden); }
        let existing = diesel::sql_query("SELECT * FROM iot_enrollments WHERE token_hash=?").bind::<Text,_>(hash).get_result::<Enrollment>(conn).optional()?;
        if let Some(e) = &existing {
            if e.host_id != host || e.device_id != device || e.status == "revoked" { return Err(Error::Forbidden); }
        }
        // Pending traffic cannot exhaust an approved device's quota. Unknown and
        // provisional tokens share one bucket, so random tokens cannot grow this table.
        let bucket = existing.as_ref().filter(|e|e.status == "approved").map_or(0,|e|e.id);
        let limit = if bucket == 0 {120} else {600};
        diesel::sql_query("INSERT INTO iot_request_limits(host_id,bucket,minute,requests) VALUES (?,?,?,1) ON CONFLICT(host_id,bucket) DO UPDATE SET minute=excluded.minute, requests=CASE WHEN minute=excluded.minute THEN requests+1 ELSE 1 END")
            .bind::<Integer,_>(host).bind::<Integer,_>(bucket).bind::<BigInt,_>(now / 60).execute(conn)?;
        let n = diesel::sql_query("SELECT requests AS n FROM iot_request_limits WHERE host_id=? AND bucket=?").bind::<Integer,_>(host).bind::<Integer,_>(bucket).get_result::<Count>(conn)?.n;
        if n > limit { return Err(Error::RateLimited); }
        let enrollment = match existing {
            Some(e) => {
                if e.host_id != host || e.device_id != device { return Err(Error::Forbidden); }
                e
            },
            None => {
                let pending = diesel::sql_query("SELECT COUNT(*) AS n FROM iot_enrollments WHERE host_id=? AND status='provisional'").bind::<Integer,_>(host).get_result::<Count>(conn)?.n;
                let recent = diesel::sql_query("SELECT COUNT(*) AS n FROM iot_enrollments WHERE host_id=? AND created_at_unix > ?").bind::<Integer,_>(host).bind::<BigInt,_>(now-3600).get_result::<Count>(conn)?.n;
                if pending >= 100 || recent >= 20 { return Err(Error::RateLimited); }
                diesel::sql_query("INSERT INTO iot_enrollments(host_id,device_id,token_hash,status,metadata_json,created_at_unix) VALUES (?,?,?,'provisional',?,?)")
                    .bind::<Integer,_>(host).bind::<Text,_>(device).bind::<Text,_>(hash).bind::<Text,_>(metadata.to_string()).bind::<BigInt,_>(now).execute(conn)?;
                diesel::sql_query("SELECT * FROM iot_enrollments WHERE token_hash=?").bind::<Text,_>(hash).get_result::<Enrollment>(conn)?
            }
        };
        let status = Status::parse(&enrollment.status)?;
        if status == Status::Revoked { return Err(Error::Forbidden); }
        let mut duplicate = false;
        let mut recorded = false;
        let saved = samples(conn, enrollment.id)?;
        if let Some(reading) = reading {
            if status == Status::Approved {
                match iot_metrics::save(conn,host,device,reading,now)? {
                    SaveOutcome::Created => (), SaveOutcome::Duplicate => duplicate=true,
                    SaveOutcome::Conflict => return Err(Error::Conflict),
                }
            } else {
                let canonical = serde_json::to_value(reading).expect("validated reading");
                let previous = saved.iter().find(|s| decode(&s.reading_json).ok().is_some_and(|v| v["report_id"] == reading.report_id));
                if let Some(previous) = previous {
                    if !iot_metrics::same_json(&decode(&previous.reading_json)?, &canonical) { return Err(Error::Conflict); }
                    duplicate = true;
                } else if saved.len() < 5 {
                    diesel::sql_query("INSERT INTO iot_samples(enrollment_id, report_id, reading_json, received_at_unix) VALUES(?,?,?,?)")
                        .bind::<Integer,_>(enrollment.id).bind::<Text,_>(&reading.report_id).bind::<Text,_>(canonical.to_string()).bind::<BigInt,_>(now).execute(conn)?;
                    recorded=true;
                }
            }
        }
        if status == Status::Approved { update_device(conn,host,device,metadata,now)?; }
        Ok(Submission { ok:true,status,device_id:device.into(),report_id:reading.map(|r|r.report_id.clone()),metric_duplicate:duplicate,sample_recorded:recorded,sample_count:saved.len()+usize::from(recorded),retry_after_seconds:if status==Status::Provisional {10800} else {0} })
    })
}
fn update_device(
    conn: &mut SqliteConnection,
    host: i32,
    device: &str,
    metadata: &Value,
    now: i64,
) -> Result<(), Error> {
    let ip: std::net::IpAddr = metadata["ip_address"]
        .as_str()
        .unwrap_or("")
        .parse()
        .map_err(|_| Error::Conflict)?;
    let port = metadata["port"].as_u64().unwrap_or(80) as u16;
    iot_metrics::save_device(
        conn,
        host,
        device,
        metadata["name"].as_str().unwrap_or(device),
        &format!("http://{}/sensor", std::net::SocketAddr::new(ip, port)),
        now,
    )?;
    Ok(())
}
#[derive(Serialize)]
pub struct EnrollmentView {
    pub id: i32,
    pub device_id: String,
    pub status: Status,
    pub metadata: Value,
    pub created_at_unix: i64,
    pub replaces_enrollment_id: Option<i32>,
    pub samples: Vec<Value>,
    pub events: Vec<Value>,
}
#[derive(QueryableByName)]
struct Event {
    #[diesel(sql_type = Integer)]
    actor_user_id: i32,
    #[diesel(sql_type = Text)]
    action: String,
    #[diesel(sql_type = BigInt)]
    created_at_unix: i64,
}
pub fn list(
    conn: &mut SqliteConnection,
    host: i32,
    before: i32,
) -> Result<Vec<EnrollmentView>, Error> {
    let rows = diesel::sql_query(
        "SELECT * FROM iot_enrollments WHERE host_id=? AND id < ? ORDER BY id DESC LIMIT 50",
    )
    .bind::<Integer, _>(host)
    .bind::<Integer, _>(before)
    .load::<Enrollment>(conn)?;
    rows.into_iter().map(|e| {
        let samples = samples(conn,e.id)?.into_iter().map(|s| Ok(json!({"reading":decode(&s.reading_json)?,"received_at_unix":s.received_at_unix}))).collect::<Result<Vec<_>,Error>>()?;
        let events = diesel::sql_query("SELECT actor_user_id,action,created_at_unix FROM iot_enrollment_events WHERE enrollment_id=? ORDER BY id")
            .bind::<Integer,_>(e.id).load::<Event>(conn)?.into_iter().map(|a|json!({"actor_user_id":a.actor_user_id,"action":a.action,"created_at_unix":a.created_at_unix})).collect();
        let replaces_enrollment_id=previous_identity(conn,host,&e.device_id,e.id)?.map(|p|p.id);
        Ok(EnrollmentView { id:e.id,device_id:e.device_id,status:Status::parse(&e.status)?,metadata:decode(&e.metadata_json)?,created_at_unix:e.created_at_unix,replaces_enrollment_id,samples,events })
    }).collect()
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Approve,
    Revoke,
}
fn audit(
    conn: &mut SqliteConnection,
    id: i32,
    actor: i32,
    action: &str,
    now: i64,
) -> QueryResult<usize> {
    diesel::sql_query("INSERT INTO iot_enrollment_events(enrollment_id,actor_user_id,action,created_at_unix) VALUES(?,?,?,?)")
        .bind::<Integer,_>(id).bind::<Integer,_>(actor).bind::<Text,_>(action).bind::<BigInt,_>(now).execute(conn)
}
fn previous_identity(
    conn: &mut SqliteConnection,
    host: i32,
    device: &str,
    id: i32,
) -> Result<Option<Enrollment>, Error> {
    Ok(diesel::sql_query("SELECT * FROM iot_enrollments WHERE host_id=? AND device_id=? AND id != ? AND (status='approved' OR EXISTS (SELECT 1 FROM iot_enrollment_events a WHERE a.enrollment_id=iot_enrollments.id AND a.action='approved')) ORDER BY CASE status WHEN 'approved' THEN 0 ELSE 1 END, id DESC LIMIT 1")
                    .bind::<Integer,_>(host).bind::<Text,_>(device).bind::<Integer,_>(id).get_result::<Enrollment>(conn).optional()?)
}
pub fn decide(
    conn: &mut SqliteConnection,
    host: i32,
    id: i32,
    actor: i32,
    action: Action,
    replaces: Option<i32>,
    now: i64,
) -> Result<(), Error> {
    diesel::sql_query("PRAGMA busy_timeout=2500").execute(conn)?;
    conn.immediate_transaction(|conn| {
        let e = diesel::sql_query("SELECT * FROM iot_enrollments WHERE id=? AND host_id=?")
            .bind::<Integer, _>(id)
            .bind::<Integer, _>(host)
            .get_result::<Enrollment>(conn)
            .optional()?
            .ok_or(Error::NotFound)?;
        let status = Status::parse(&e.status)?;
        match action {
            Action::Revoke => {
                if status != Status::Revoked {
                    diesel::sql_query("UPDATE iot_enrollments SET status='revoked' WHERE id=?")
                        .bind::<Integer, _>(id)
                        .execute(conn)?;
                    audit(conn, id, actor, "revoked", now)?;
                }
            }
            Action::Approve => {
                if status == Status::Approved {
                    return Ok(());
                }
                if status != Status::Provisional {
                    return Err(Error::Conflict);
                }
                // Even a previously revoked identity requires an explicit replacement decision.
                let previous = previous_identity(conn, host, &e.device_id, id)?;
                if previous.as_ref().map(|p| p.id) != replaces {
                    return Err(Error::Conflict);
                }
                if let Some(old) = previous {
                    diesel::sql_query("UPDATE iot_enrollments SET status='revoked' WHERE id=?")
                        .bind::<Integer, _>(old.id)
                        .execute(conn)?;
                    audit(conn, old.id, actor, "replaced", now)?;
                }
                for sample in samples(conn, id)? {
                    let reading: Reading =
                        serde_json::from_str(&sample.reading_json).map_err(|_| Error::Conflict)?;
                    if iot_metrics::save(
                        conn,
                        host,
                        &e.device_id,
                        &reading,
                        sample.received_at_unix,
                    )? == SaveOutcome::Conflict
                    {
                        return Err(Error::Conflict);
                    }
                }
                diesel::sql_query("UPDATE iot_enrollments SET status='approved' WHERE id=?")
                    .bind::<Integer, _>(id)
                    .execute(conn)?;
                audit(conn, id, actor, "approved", now)?;
                update_device(conn, host, &e.device_id, &decode(&e.metadata_json)?, now)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;
    pub fn setup(conn: &mut SqliteConnection) {
        conn.batch_execute("PRAGMA foreign_keys=ON; CREATE TABLE hosts(id INTEGER PRIMARY KEY); INSERT INTO hosts VALUES(1),(2);").unwrap();
        for sql in [
            include_str!("../../migrations/2026-10-09-000000_iot_metrics/up.sql"),
            include_str!("../../migrations/2026-10-09-000001_iot_devices/up.sql"),
            include_str!("../../migrations/2026-10-09-000002_temperature_metrics/up.sql"),
            include_str!("../../migrations/2026-10-28-000000_iot_enrollment/up.sql"),
        ] {
            conn.batch_execute(sql).unwrap();
        }
    }
    fn db() -> SqliteConnection {
        let mut c = SqliteConnection::establish(":memory:").unwrap();
        setup(&mut c);
        c
    }
    fn reading(id: usize) -> Reading {
        serde_json::from_value(json!({"schema":"meshcore_message_count","schema_version":2,"report_id":format!("report-{id}"),"boot_id":"boot","observed_at_unix":1793145000_i64,"window_start_ms":0,"window_end_ms":300000,"window_duration_ms":300000,"data":{"public_count":5,"dm_count":2,"nested":{"labels":["<script>alert(1)</script>",null,true]}}})).unwrap()
    }
    fn metadata() -> Value {
        json!({"device_id":"a","name":"Workshop","ip_address":"192.168.1.2","port":80,"deployed_code":{"name":"test","version":"1"},"capabilities":["meshcore"]})
    }
    fn send(c: &mut SqliteConnection, id: usize) -> Result<Submission, Error> {
        submit(
            c,
            1,
            "a",
            &token_hash(&"a".repeat(64)).unwrap(),
            &metadata(),
            Some(&reading(id)),
            10000,
        )
    }
    #[test]
    fn iot_lifecycle_caps_retries_replacement_and_revocation() {
        let mut c = db();
        assert_eq!(send(&mut c, 0).unwrap().sample_count, 1);
        assert!(send(&mut c, 0).unwrap().metric_duplicate);
        let mut changed = reading(0);
        changed.data["dm_count"] = json!(99);
        let hash = token_hash(&"a".repeat(64)).unwrap();
        assert!(matches!(
            submit(&mut c, 1, "a", &hash, &metadata(), Some(&changed), 10000),
            Err(Error::Conflict)
        ));
        for n in 1..9 {
            let result = send(&mut c, n).unwrap();
            assert_eq!(result.sample_count, (n + 1).min(5));
            assert_eq!(result.sample_recorded, n < 5);
        }
        assert!(
            iot_metrics::metrics(&mut c, 1, "a", i64::MAX, 100)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            submit(&mut c, 2, "a", &hash, &metadata(), Some(&reading(1)), 10000),
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            submit(&mut c, 1, "b", &hash, &metadata(), None, 10000),
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            decide(&mut c, 2, 1, 7, Action::Approve, None, 10001),
            Err(Error::NotFound)
        ));
        decide(&mut c, 1, 1, 7, Action::Approve, None, 10001).unwrap();
        assert_eq!(
            iot_metrics::metrics(&mut c, 1, "a", i64::MAX, 100)
                .unwrap()
                .len(),
            5
        );
        assert_eq!(send(&mut c, 6).unwrap().status, Status::Approved);
        assert!(send(&mut c, 0).unwrap().metric_duplicate);
        assert!(
            iot_metrics::metrics(&mut c, 2, "a", i64::MAX, 100)
                .unwrap()
                .is_empty()
        );
        let replacement = token_hash(&"b".repeat(64)).unwrap();
        submit(
            &mut c,
            1,
            "a",
            &replacement,
            &metadata(),
            Some(&reading(10)),
            10002,
        )
        .unwrap();
        assert!(matches!(
            decide(&mut c, 1, 2, 7, Action::Approve, None, 10003),
            Err(Error::Conflict)
        ));
        decide(&mut c, 1, 2, 7, Action::Approve, Some(1), 10003).unwrap();
        assert!(matches!(send(&mut c, 7), Err(Error::Forbidden)));
        decide(&mut c, 1, 2, 7, Action::Revoke, None, 10004).unwrap();
        assert!(matches!(
            submit(&mut c, 1, "a", &replacement, &metadata(), None, 10005),
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            decide(&mut c, 1, 2, 7, Action::Approve, None, 10006),
            Err(Error::Conflict)
        ));
        assert_eq!(
            iot_metrics::metrics(&mut c, 1, "a", i64::MAX, 100)
                .unwrap()
                .len(),
            7
        );
        let rows = list(&mut c, 1, i32::MAX).unwrap();
        assert_eq!(rows[0].events.len(), 2);
        assert_eq!(rows[1].events.len(), 2);
        assert!(list(&mut c, 2, i32::MAX).unwrap().is_empty());
    }
    #[test]
    fn iot_generic_validation_legacy_roundtrip_and_retries() {
        let mut c = db();
        let mut r = reading(0);
        assert!(r.is_valid());
        iot_metrics::save(&mut c, 1, "a", &r, 1).unwrap();
        let rows = iot_metrics::metrics(&mut c, 1, "a", i64::MAX, 10).unwrap();
        assert_eq!(
            decode(&rows[0].reading_json).unwrap(),
            serde_json::to_value(&r).unwrap()
        );
        r.data = json!({"dm_count":2,"nested":{"labels":["<script>alert(1)</script>",null,true]},"public_count":5});
        assert_eq!(
            iot_metrics::save(&mut c, 1, "a", &r, 2).unwrap(),
            SaveOutcome::Duplicate
        );
        for (schema, data) in [
            ("touch_count", json!({"gpio":4,"count":3,"total_count":3})),
            (
                "temperature",
                json!({"gpio":4,"temperature_c":22.5,"humidity_percent":50.0}),
            ),
        ] {
            r.schema = schema.into();
            r.schema_version = 1;
            r.report_id = schema.into();
            r.data = data;
            assert!(r.is_valid());
            iot_metrics::save(&mut c, 1, "a", &r, 3).unwrap();
            assert_eq!(
                iot_metrics::save(&mut c, 1, "a", &r, 4).unwrap(),
                SaveOutcome::Duplicate
            );
        }
        r.window_start_ms = u32::MAX - 99;
        r.window_end_ms = 100;
        r.window_duration_ms = 200;
        assert!(r.is_valid());
        r.window_duration_ms = 201;
        assert!(!r.is_valid());
        r = reading(0);
        r.observed_at_unix = 0;
        assert!(!r.is_valid());
        r.time_quality = Some(iot_metrics::TimeQuality::Unknown);
        assert!(r.is_valid());
        r.data = json!([]);
        assert!(!r.is_valid());
        r = reading(0);
        r.data = json!({"text":"x".repeat(12*1024)});
        assert!(!r.is_valid());
        r = reading(0);
        let mut value = json!(0);
        for _ in 0..10 {
            value = json!({"x":value});
        }
        r.data = value;
        assert!(!r.is_valid());
        r = reading(0);
        r.schema = "../../bad".into();
        assert!(!r.is_valid());
        r = reading(0);
        r.schema_version = 0;
        assert!(!r.is_valid());
        assert!(token_hash("shared-token").is_none());
        assert_ne!(token_hash(&"a".repeat(64)).unwrap(), "a".repeat(64));
    }
    #[test]
    fn iot_enrollment_quota_and_approval_rollback() {
        let mut c = db();
        for n in 0..20 {
            submit(
                &mut c,
                1,
                &format!("d{n}"),
                &format!("{n:064x}"),
                &metadata(),
                None,
                10000,
            )
            .unwrap();
        }
        assert!(matches!(
            submit(
                &mut c,
                1,
                "overflow",
                &"f".repeat(64),
                &metadata(),
                None,
                10000
            ),
            Err(Error::RateLimited)
        ));
        submit(
            &mut c,
            1,
            "overflow",
            &"f".repeat(64),
            &metadata(),
            None,
            14000,
        )
        .unwrap();
        let mut c = db();
        send(&mut c, 0).unwrap();
        decide(&mut c, 1, 1, 7, Action::Approve, None, 1).unwrap();
        let mut r = reading(0);
        r.data = json!({"different":true});
        submit(&mut c, 1, "a", &"f".repeat(64), &metadata(), Some(&r), 2).unwrap();
        assert!(matches!(
            decide(&mut c, 1, 2, 7, Action::Approve, Some(1), 3),
            Err(Error::Conflict)
        ));
        assert_eq!(
            list(&mut c, 1, i32::MAX).unwrap()[1].status,
            Status::Approved
        );
    }
    #[test]
    fn iot_numeric_retry_equality_preserves_large_integers() {
        assert!(iot_metrics::same_json(&json!({"t":22}), &json!({"t":22.0})));
        assert!(!iot_metrics::same_json(
            &json!(9007199254740993_u64),
            &json!(9007199254740992.0)
        ));
        assert!(!iot_metrics::same_json(
            &json!(u64::MAX),
            &json!(18446744073709551616.0)
        ));
        let mut c = db();
        let mut r = reading(0);
        r.data = json!({"temperature_c":22.0});
        iot_metrics::save(&mut c, 1, "a", &r, 1).unwrap();
        r.data = json!({"temperature_c":22});
        assert_eq!(
            iot_metrics::save(&mut c, 1, "a", &r, 2).unwrap(),
            SaveOutcome::Duplicate
        );
    }
    #[test]
    fn iot_pending_flood_does_not_consume_approved_quota() {
        let mut c = db();
        send(&mut c, 0).unwrap();
        decide(&mut c, 1, 1, 7, Action::Approve, None, 10000).unwrap();
        let pending = "b".repeat(64);
        for _ in 0..119 {
            submit(&mut c, 1, "pending", &pending, &metadata(), None, 10000).unwrap();
        }
        assert!(matches!(
            submit(&mut c, 1, "pending", &pending, &metadata(), None, 10000),
            Err(Error::RateLimited)
        ));
        assert_eq!(send(&mut c, 2).unwrap().status, Status::Approved);
        for _ in 0..599 {
            send(&mut c, 2).unwrap();
        }
        assert!(matches!(send(&mut c, 2), Err(Error::RateLimited)));
        assert!(
            submit(
                &mut c,
                1,
                "a",
                &token_hash(&"a".repeat(64)).unwrap(),
                &metadata(),
                None,
                10060
            )
            .is_ok()
        );
        // Pending record count is bounded independently of the rolling hourly cap.
        let mut c = db();
        for n in 0..100 {
            submit(
                &mut c,
                1,
                &format!("d{n}"),
                &format!("{n:064x}"),
                &metadata(),
                None,
                10000 + (n / 20) * 3601,
            )
            .unwrap();
        }
        assert!(matches!(
            submit(
                &mut c,
                1,
                "extra",
                &"f".repeat(64),
                &metadata(),
                None,
                100000
            ),
            Err(Error::RateLimited)
        ));
    }
    #[test]
    fn iot_concurrent_samples_never_exceed_five() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_str().unwrap().to_owned();
        setup(&mut SqliteConnection::establish(&path).unwrap());
        let threads: Vec<_> = (0..12)
            .map(|id| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut c = SqliteConnection::establish(&path).unwrap();
                    send(&mut c, id).unwrap();
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let mut c = SqliteConnection::establish(&path).unwrap();
        assert_eq!(list(&mut c, 1, i32::MAX).unwrap()[0].samples.len(), 5);
    }
    #[test]
    fn iot_migration_preserves_historical_data() {
        let mut c = SqliteConnection::establish(":memory:").unwrap();
        c.batch_execute("CREATE TABLE hosts(id INTEGER PRIMARY KEY); INSERT INTO hosts VALUES(1);")
            .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-10-09-000000_iot_metrics/up.sql"
        ))
        .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-10-09-000001_iot_devices/up.sql"
        ))
        .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-10-09-000002_temperature_metrics/up.sql"
        ))
        .unwrap();
        let mut r = reading(0);
        r.schema = "touch_count".into();
        r.schema_version = 1;
        r.data = json!({"gpio":4,"count":3,"total_count":3});
        let json = serde_json::to_string(&r).unwrap();
        diesel::sql_query("INSERT INTO iot_metrics(host_id,device_id,report_id,boot_id,schema_name,schema_version,observed_at_unix,received_at_unix,window_start_ms,window_end_ms,window_duration_ms,gpio,count,total_count,reading_json) VALUES(1,'a','report-0','boot','touch_count',1,1793145000,1,0,300000,300000,4,3,3,?)").bind::<Text,_>(&json).execute(&mut c).unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-10-28-000000_iot_enrollment/up.sql"
        ))
        .unwrap();
        assert_eq!(
            iot_metrics::metrics(&mut c, 1, "a", i64::MAX, 10).unwrap()[0].reading_json,
            json
        );
        assert_eq!(
            iot_metrics::save(&mut c, 1, "a", &r, 3).unwrap(),
            SaveOutcome::Duplicate
        );
    }
}
