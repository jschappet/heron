use actix_session::Session;
use actix_web::{HttpRequest, HttpResponse, web};
use chrono::Utc;
use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Text},
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use uuid::Uuid;

use crate::{
    app_state::AppState, errors::app_error::AppError, middleware::host::HostContext,
    models::role_groups, services::ledger_service::LedgerService,
};

pub(super) const SESSION_KEY: &str = "meshcore_invite";
const INVITE_LIFETIME: i64 = 7 * 24 * 60 * 60;

#[derive(Deserialize)]
pub(super) struct InviteRequest {
    experiment_id: Uuid,
    event_id: String,
}

#[derive(QueryableByName)]
struct Invite {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Integer)]
    host_id: i32,
    #[diesel(sql_type = Text)]
    experiment_id: String,
}

fn authorize_bot(req: &HttpRequest) -> Result<(), AppError> {
    let secret = std::env::var("MESHCORE_INVITE_BOT_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or(AppError::Unauthorized)?;
    let supplied = req
        .headers()
        .get("Authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(AppError::Unauthorized)?;
    let mut expected =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC supports any key length");
    expected.update(b"meshcore-invite");
    let mut actual =
        Hmac::<Sha256>::new_from_slice(supplied.as_bytes()).expect("HMAC supports any key length");
    actual.update(b"meshcore-invite");
    actual
        .verify_slice(&expected.finalize().into_bytes())
        .map_err(|_| AppError::Unauthorized)
}

fn require_experiment(
    conn: &mut SqliteConnection,
    host: i32,
    experiment: &str,
) -> Result<(), AppError> {
    diesel::sql_query(
        "SELECT e.id AS id FROM entities e
         JOIN draft_documents dd ON dd.document_id=e.id
         JOIN drafts d ON d.id=dd.current_draft_id AND d.host_id=e.host_id
         WHERE e.id=? AND e.host_id=? AND d.doc_type='experiment' AND d.status!='deleted'",
    )
    .bind::<Text, _>(experiment)
    .bind::<Integer, _>(host)
    .get_result::<Experiment>(conn)
    .optional()?
    .ok_or_else(|| AppError::BadRequest("Unknown experiment on this site".into()))?;
    Ok(())
}

#[derive(QueryableByName)]
struct Experiment {
    #[diesel(sql_type = Text, column_name = id)]
    _id: String,
}

pub(super) async fn create(
    state: web::Data<AppState>,
    host: HostContext,
    request: HttpRequest,
    input: web::Json<InviteRequest>,
) -> Result<HttpResponse, AppError> {
    let host_id = super::meshcore::site(&host)?;
    authorize_bot(&request)?;
    if input.event_id.is_empty()
        || input.event_id.len() > 128
        || !input
            .event_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(AppError::BadRequest("Invalid welcome event ID".into()));
    }
    let invite = save(
        &mut *state.db_conn()?,
        host_id,
        &input,
        Utc::now().timestamp(),
    )?;
    let invite_url =
        super::member_shares::absolute(&host.0.base_url, &format!("/api/meshcore/{}", invite.id))?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"invite_url":invite_url})))
}

fn save(
    conn: &mut SqliteConnection,
    host: i32,
    input: &InviteRequest,
    now: i64,
) -> Result<Invite, AppError> {
    let experiment = input.experiment_id.to_string();
    conn.immediate_transaction(|conn| {
        let existing = diesel::sql_query("SELECT id, host_id, experiment_id FROM meshcore_invites WHERE host_id=? AND event_id=?")
            .bind::<Integer, _>(host).bind::<Text, _>(&input.event_id).get_result::<Invite>(conn).optional()?;
        if let Some(invite) = existing {
            if invite.experiment_id != experiment {
                return Err(AppError::Conflict("Welcome event already assigned to another experiment".into()));
            }
            return Ok(invite);
        }
        require_experiment(conn, host, &experiment)?;
        let id = Uuid::new_v4().simple().to_string();
        diesel::sql_query("INSERT INTO meshcore_invites (id, host_id, experiment_id, event_id, expires_at) VALUES (?,?,?,?,?)")
            .bind::<Text, _>(&id).bind::<Integer, _>(host).bind::<Text, _>(&experiment)
            .bind::<Text, _>(&input.event_id).bind::<BigInt, _>(now + INVITE_LIFETIME).execute(conn)?;
        Ok(Invite { id, host_id: host, experiment_id: experiment })
    })
}

pub(super) async fn open(
    state: web::Data<AppState>,
    host: HostContext,
    session: Session,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let host = super::meshcore::site(&host)?;
    let mut conn = state.db_conn()?;
    let id = id.into_inner();
    let invite = available(&mut conn, host, &id)?;
    session
        .insert(SESSION_KEY, &invite.id)
        .map_err(|_| AppError::Internal("Could not save MeshCore invite".into()))?;
    Ok(HttpResponse::SeeOther()
        .insert_header(("Location", "/meshcore/"))
        .insert_header(("Cache-Control", "no-store"))
        .insert_header(("Referrer-Policy", "no-referrer"))
        .finish())
}

fn available(conn: &mut SqliteConnection, host: i32, id: &str) -> Result<Invite, AppError> {
    diesel::sql_query("SELECT id, host_id, experiment_id FROM meshcore_invites WHERE id=? AND host_id=? AND user_id IS NULL AND expires_at>?")
        .bind::<Text, _>(id).bind::<Integer, _>(host).bind::<BigInt, _>(Utc::now().timestamp())
        .get_result::<Invite>(conn).optional()?.ok_or_else(|| AppError::NotFound("MeshCore invite is invalid, expired, or used".into()))
}

pub(super) fn reserve(
    conn: &mut SqliteConnection,
    host: i32,
    id: &str,
    user: i32,
) -> Result<(), AppError> {
    let invite = available(conn, host, id)?;
    require_experiment(conn, host, &invite.experiment_id)?;
    let changed =
        diesel::sql_query("UPDATE meshcore_invites SET user_id=? WHERE id=? AND user_id IS NULL")
            .bind::<Integer, _>(user)
            .bind::<Text, _>(&invite.id)
            .execute(conn)?;
    if changed == 0 {
        return Err(AppError::Conflict(
            "MeshCore invite was already used".into(),
        ));
    }
    Ok(())
}

pub(super) fn link_verified_user(conn: &mut SqliteConnection, user: i32) -> Result<bool, AppError> {
    let invite = diesel::sql_query("SELECT id, host_id, experiment_id FROM meshcore_invites WHERE user_id=? AND linked_at IS NULL")
        .bind::<Integer, _>(user).get_result::<Invite>(conn).optional()?;
    let Some(invite) = invite else {
        return Ok(false);
    };
    let person = LedgerService::get_user_entity_id(conn, invite.host_id, user)?;
    if role_groups::edge(
        conn,
        &person,
        &invite.experiment_id,
        invite.host_id,
        "participates_in",
    )? > 0
    {
        role_groups::event(
            conn,
            &person,
            &invite.experiment_id,
            invite.host_id,
            "meshcore_registered",
            json!({"source":"meshcore"}),
        )?;
    }
    diesel::sql_query("UPDATE meshcore_invites SET linked_at=? WHERE id=?")
        .bind::<BigInt, _>(Utc::now().timestamp())
        .bind::<Text, _>(&invite.id)
        .execute(conn)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }

    #[test]
    fn invite_reopens_until_reserved_and_links_the_registered_user_once() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(
            "CREATE TABLE draft_documents (document_id TEXT PRIMARY KEY, current_draft_id INTEGER);
             CREATE TABLE drafts (id INTEGER PRIMARY KEY, host_id INTEGER, doc_type TEXT, status TEXT, submitted_by INTEGER);"
        ).unwrap();
        crate::test_support::db::install_draft_graph(&mut conn);
        conn.batch_execute(
            "INSERT INTO drafts VALUES (1,1,'experiment','published',7);
             INSERT INTO entities (id,name,entity_type,host_id,created_by,canonical_entity_id)
             VALUES ('00000000-0000-4000-8000-000000000001','Radio','document',1,'system',NULL),
                    ('person','Registrant','Person',1,'system',NULL);
             INSERT INTO entity_users (entity_id,user_id,role,status) VALUES ('person',7,'member','active');
             INSERT INTO draft_documents VALUES ('00000000-0000-4000-8000-000000000001',1);"
        ).unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-22-000002_meshcore_invites/up.sql"
        ))
        .unwrap();

        let input = InviteRequest {
            experiment_id: Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap(),
            event_id: "first-contact".into(),
        };
        let now = Utc::now().timestamp();
        assert!(matches!(
            save(&mut conn, 2, &input, now),
            Err(AppError::BadRequest(_))
        ));
        let invite = save(&mut conn, 1, &input, now).unwrap();
        assert_eq!(save(&mut conn, 1, &input, now).unwrap().id, invite.id);
        let conflicting = InviteRequest {
            experiment_id: Uuid::nil(),
            event_id: input.event_id,
        };
        assert!(matches!(
            save(&mut conn, 1, &conflicting, now),
            Err(AppError::Conflict(_))
        ));
        assert!(available(&mut conn, 2, &invite.id).is_err());
        for _ in 0..2 {
            assert_eq!(available(&mut conn, 1, &invite.id).unwrap().id, invite.id);
        }

        reserve(&mut conn, 1, &invite.id, 7).unwrap();
        assert!(available(&mut conn, 1, &invite.id).is_err());
        assert!(reserve(&mut conn, 1, &invite.id, 8).is_err());
        assert!(!link_verified_user(&mut conn, 8).unwrap());
        assert!(link_verified_user(&mut conn, 7).unwrap());
        assert!(!link_verified_user(&mut conn, 7).unwrap());
        let relationship = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM entity_relationships WHERE from_entity='person' AND to_entity=? AND relationship_type='participates_in'"
        ).bind::<Text, _>(&invite.experiment_id).get_result::<Count>(&mut conn).unwrap();
        assert_eq!(relationship.count, 1);
        let event = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM flow_events WHERE from_entity='person' AND to_entity=? AND resource_type='meshcore_registered'"
        ).bind::<Text, _>(&invite.experiment_id).get_result::<Count>(&mut conn).unwrap();
        assert_eq!(event.count, 1);
    }
}
