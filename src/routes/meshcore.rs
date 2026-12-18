use super::{RoutePath, register};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    types::{MemberRole, method::Method},
    validator::AuthContext,
};
use actix_web::{HttpRequest, HttpResponse, Scope, web};
use chrono::Utc;
use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Nullable, Text},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

const LIFETIME: i64 = 30 * 60;

pub fn scope(path: &RoutePath) -> Scope {
    let context = path.as_str();
    web::scope("")
        .app_data(web::JsonConfig::default().limit(8192))
        .service(register(
            "meshcore-verification",
            Method::GET,
            context,
            "/verification",
            status,
            MemberRole::Member,
        ))
        .service(register(
            "meshcore-start",
            Method::POST,
            context,
            "/start",
            start,
            MemberRole::Member,
        ))
        .service(register(
            "meshcore-confirm",
            Method::POST,
            context,
            "/confirm",
            confirm,
            MemberRole::Member,
        ))
        .service(register(
            "meshcore-invite-create",
            Method::POST,
            context,
            "/invites",
            super::meshcore_invites::create,
            MemberRole::Public,
        ))
        .service(
            register(
                "meshcore-invite-open",
                Method::GET,
                context,
                "/{id}",
                super::meshcore_invites::open,
                MemberRole::Public,
            )
            .guard(actix_web::guard::Get()),
        )
        .service(register(
            "meshcore-reception",
            Method::POST,
            context,
            "/{id}",
            receive,
            MemberRole::Public,
        ))
}

pub(super) fn site(host: &HostContext) -> Result<i32, AppError> {
    if host.0.host_name != "regenerateskagit.org" {
        return Err(AppError::NotFound(
            "MeshCore is available on Regenerate Skagit".into(),
        ));
    }
    Ok(host.0.id)
}

#[derive(QueryableByName)]
struct Verification {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    transport: String,
    #[diesel(sql_type = Text)]
    code: String,
    #[diesel(sql_type = BigInt)]
    expires_at: i64,
    #[diesel(sql_type = Nullable<Text>)]
    event_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    reception: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    passphrase: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    return_expires_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    confirmed_at: Option<i64>,
}

impl Verification {
    fn public_status(&self, now: i64) -> Value {
        let state = if self.confirmed_at.is_some() {
            "confirmed"
        } else if self.return_expires_at.unwrap_or(self.expires_at) <= now {
            "expired"
        } else if self.event_id.is_some() {
            "received"
        } else {
            "waiting"
        };
        json!({
            "state": state,
            "transport": self.transport,
            "command": (state == "waiting").then(|| format!("skagit verify {} {}", self.id, self.code)),
        })
    }
}

fn owned(conn: &mut SqliteConnection, host: i32, user: i32) -> QueryResult<Option<Verification>> {
    diesel::sql_query("SELECT * FROM meshcore_verifications WHERE host_id=? AND user_id=?")
        .bind::<Integer, _>(host)
        .bind::<Integer, _>(user)
        .get_result(conn)
        .optional()
}

fn available_transports() -> Value {
    let dm = std::env::var("MESHCORE_DM_CONTACT")
        .ok()
        .filter(|name| !name.trim().is_empty());
    let channel = std::env::var("MESHCORE_CHANNEL_ENABLED").as_deref() == Ok("true");
    json!({"dm": dm, "channel": channel})
}

fn response(value: Value) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(value)
}

async fn status(
    state: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
) -> Result<HttpResponse, AppError> {
    let host = site(&host)?;
    let mut conn = state.db_conn()?;
    let result = owned(&mut conn, host, auth.user_id)?;
    let mut result = result.map_or(json!({"state":"new"}), |row| {
        row.public_status(Utc::now().timestamp())
    });
    result["transports"] = available_transports();
    Ok(response(result))
}

#[derive(Deserialize)]
struct Start {
    transport: String,
}

fn token() -> String {
    Uuid::new_v4().simple().to_string()
}

async fn start(
    state: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    input: web::Json<Start>,
) -> Result<HttpResponse, AppError> {
    let host = site(&host)?;
    if !matches!(input.transport.as_str(), "channel" | "dm") {
        return Err(AppError::BadRequest(
            "Choose channel or DM verification".into(),
        ));
    }
    let transports = available_transports();
    if (input.transport == "dm" && transports["dm"].is_null())
        || (input.transport == "channel" && transports["channel"] != true)
    {
        return Err(AppError::BadRequest(
            "That verification option is unavailable".into(),
        ));
    }
    let now = Utc::now().timestamp();
    let mut conn = state.db_conn()?;
    let result = conn.immediate_transaction::<_, AppError, _>(|conn| {
        if let Some(row) = owned(conn, host, auth.user_id)? {
            if row.confirmed_at.is_some() || row.return_expires_at.unwrap_or(row.expires_at) > now {
                return Ok(row.public_status(now));
            }
        }
        // Keep prior accepted event records available for durable bot retries.
        diesel::sql_query("UPDATE meshcore_verifications SET user_id=NULL WHERE host_id=? AND user_id=?")
            .bind::<Integer, _>(host).bind::<Integer, _>(auth.user_id).execute(conn)?;
        diesel::sql_query("INSERT INTO meshcore_verifications (id,host_id,user_id,transport,code,expires_at) VALUES (?,?,?,?,?,?)")
            .bind::<Text, _>(&token()[..12]).bind::<Integer, _>(host).bind::<Integer, _>(auth.user_id)
            .bind::<Text, _>(&input.transport).bind::<Text, _>(&token()[..16]).bind::<BigInt, _>(now + LIFETIME).execute(conn)?;
        Ok(owned(conn, host, auth.user_id)?.ok_or(diesel::result::Error::NotFound)?.public_status(now))
    })?;
    Ok(response(result))
}

async fn receive(
    state: web::Data<AppState>,
    host: HostContext,
    req: HttpRequest,
    id: web::Path<String>,
    input: web::Json<Value>,
) -> Result<HttpResponse, AppError> {
    let host = site(&host)?;
    let id = id.into_inner();
    let event = input["event_id"].as_str().unwrap_or_default();
    let code = input["code"].as_str().unwrap_or_default();
    let transport = input["transport"].as_str().unwrap_or("channel");
    if input["registration_id"].as_str() != Some(id.as_str())
        || event.len() != 64
        || !event.bytes().all(|byte| byte.is_ascii_hexdigit())
        || req
            .headers()
            .get("Idempotency-Key")
            .and_then(|value| value.to_str().ok())
            != Some(event)
        || input["received_at"]
            .as_str()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .is_none()
        || input["sender_timestamp"].as_u64().is_none()
    {
        return Err(AppError::BadRequest("Invalid MeshCore reception".into()));
    }
    let mut conn = state.db_conn()?;
    let passphrase = record_reception(
        &mut conn,
        host,
        &id,
        event,
        code,
        transport,
        &input,
        Utc::now().timestamp(),
    )?;
    Ok(response(json!({"passphrase":passphrase})))
}

fn record_reception(
    conn: &mut SqliteConnection,
    host: i32,
    id: &str,
    event: &str,
    code: &str,
    transport: &str,
    input: &Value,
    now: i64,
) -> Result<String, AppError> {
    let payload = input.to_string();
    conn.immediate_transaction::<_, AppError, _>(|conn| {
        let existing = diesel::sql_query("SELECT * FROM meshcore_verifications WHERE event_id=? AND host_id=?")
            .bind::<Text, _>(event).bind::<Integer, _>(host).get_result::<Verification>(conn).optional()?;
        if let Some(row) = existing {
            if row.reception.as_deref() != Some(payload.as_str()) {
                return Err(AppError::Conflict("Event ID already used for another reception".into()));
            }
            return row.passphrase.ok_or_else(|| AppError::Internal("Missing saved reply".into()));
        }
        let row = diesel::sql_query("SELECT * FROM meshcore_verifications WHERE id=? AND host_id=? AND user_id IS NOT NULL")
            .bind::<Text, _>(id).bind::<Integer, _>(host).get_result::<Verification>(conn).optional()?
            .filter(|row| row.transport == transport && row.code == code && row.expires_at > now)
            .ok_or_else(|| AppError::BadRequest("Invalid or expired verification code".into()))?;
        if row.event_id.is_some() {
            return Err(AppError::Conflict("Verification code already received".into()));
        }
        let passphrase = token()[..16].to_owned();
        diesel::sql_query("UPDATE meshcore_verifications SET event_id=?, reception=?, passphrase=?, return_expires_at=? WHERE id=?")
            .bind::<Text, _>(event).bind::<Text, _>(&payload).bind::<Text, _>(&passphrase)
            .bind::<BigInt, _>(now + LIFETIME).bind::<Text, _>(id).execute(conn)?;
        Ok(passphrase)
    })
}

#[derive(Deserialize)]
struct Confirmation {
    passphrase: String,
}

async fn confirm(
    state: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    input: web::Json<Confirmation>,
) -> Result<HttpResponse, AppError> {
    let host = site(&host)?;
    let now = Utc::now().timestamp();
    let mut conn = state.db_conn()?;
    let changed = diesel::sql_query(
        "UPDATE meshcore_verifications SET confirmed_at=COALESCE(confirmed_at, ?) WHERE host_id=? AND user_id=? AND passphrase=? AND (confirmed_at IS NOT NULL OR return_expires_at>?)"
    ).bind::<BigInt, _>(now).bind::<Integer, _>(host).bind::<Integer, _>(auth.user_id)
        .bind::<Text, _>(input.passphrase.trim()).bind::<BigInt, _>(now).execute(&mut conn)?;
    if changed == 0 {
        return Err(AppError::BadRequest("Invalid or expired reply code".into()));
    }
    Ok(response(json!({"state":"confirmed"})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    #[test]
    fn accepted_reception_survives_restart_and_expiry() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let path = temp.path().to_str().unwrap();
        let mut conn = SqliteConnection::establish(path).unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-22-000001_meshcore/up.sql"
        ))
        .unwrap();
        conn.batch_execute("INSERT INTO meshcore_verifications (id, host_id, user_id, transport, code, expires_at) VALUES ('abc', 1, 2, 'dm', 'test', 100)").unwrap();
        let reception = json!({"path":null,"snr_db":null,"rssi_dbm":null});
        assert!(matches!(
            record_reception(&mut conn, 1, "abc", "event1", "wrong", "dm", &reception, 99),
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            record_reception(&mut conn, 1, "abc", "event1", "test", "dm", &reception, 100),
            Err(AppError::BadRequest(_))
        ));
        let reply =
            record_reception(&mut conn, 1, "abc", "event1", "test", "dm", &reception, 99).unwrap();
        assert_eq!(
            owned(&mut conn, 1, 2).unwrap().unwrap().public_status(99)["state"],
            "received"
        );
        drop(conn);

        let mut conn = SqliteConnection::establish(path).unwrap();
        assert_eq!(
            record_reception(&mut conn, 1, "abc", "event1", "test", "dm", &reception, 101).unwrap(),
            reply
        );
        assert!(matches!(
            record_reception(
                &mut conn,
                1,
                "abc",
                "event1",
                "test",
                "dm",
                &json!({"snr_db":10}),
                101
            ),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            record_reception(&mut conn, 1, "abc", "event2", "test", "dm", &reception, 99),
            Err(AppError::Conflict(_))
        ));
    }
    #[test]
    fn concurrent_duplicate_receptions_share_a_passphrase() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let pool = crate::db::create_pool(temp.path().to_str().unwrap()).unwrap();
        {
            let mut conn = pool.get().unwrap();
            conn.batch_execute(
                "CREATE TABLE hosts (id INTEGER PRIMARY KEY);
                 CREATE TABLE users (id INTEGER PRIMARY KEY);
                 INSERT INTO hosts VALUES (1);
                 INSERT INTO users VALUES (2);",
            )
            .unwrap();
            conn.batch_execute(include_str!(
                "../../migrations/2026-11-22-000001_meshcore/up.sql"
            ))
            .unwrap();
            conn.batch_execute("INSERT INTO meshcore_verifications (id, host_id, user_id, transport, code, expires_at) VALUES ('abc', 1, 2, 'dm', 'test', 100)").unwrap();
        }
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let jobs: Vec<_> = (0..2)
            .map(|_| {
                let pool = pool.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut conn = pool.get().unwrap();
                    barrier.wait();
                    record_reception(&mut conn, 1, "abc", "event1", "test", "dm", &json!({}), 99)
                        .unwrap()
                })
            })
            .collect();
        let replies: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
        assert_eq!(replies[0], replies[1]);
    }
}
