//! Member-site recovery: single-use, host-bound credentials, never consumed by GET.
use super::{RoutePath, register};
use crate::types::method::Method;
use crate::{
    app_state::AppState, errors::app_error::AppError, middleware::host::HostContext, models::users,
    types::MemberRole,
};
use actix_web::{HttpRequest, HttpResponse, web};
use diesel::{
    prelude::*,
    sql_types::{Integer, Text},
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
fn hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
#[derive(Deserialize)]
pub(crate) struct RequestReset {
    pub(crate) email: String,
}
#[derive(Deserialize)]
struct CompleteReset {
    token: String,
    password: String,
}
#[derive(QueryableByName)]
struct Account {
    #[diesel(sql_type=Integer)]
    user_id: i32,
}
const MESSAGE: &str =
    "If an eligible account matches that email, you’ll receive a password reset link shortly.";
pub(crate) async fn request(
    data: web::Data<AppState>,
    host: HostContext,
    req: HttpRequest,
    input: web::Json<RequestReset>,
) -> Result<HttpResponse, AppError> {
    let email = input.email.trim().to_ascii_lowercase();
    email
        .parse::<lettre::Address>()
        .map_err(|_| AppError::BadRequest("Enter a valid email address".into()))?;
    if email.len() > 254 {
        return Err(AppError::BadRequest("Email address is too long".into()));
    }
    // Bound email and remote-address requests; responses never reveal account existence.
    let keys = [
        (
            format!("member-reset-email:{}:{}", host.0.id, hash(&email)),
            60,
        ),
        (
            format!(
                "member-reset-ip:{}:{}",
                host.0.id,
                req.peer_addr()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_default()
            ),
            3,
        ),
    ];
    {
        let mut limits = data
            .rate_limiter
            .lock()
            .map_err(|_| AppError::Internal("Please try again".into()))?;
        if keys.iter().any(|(key, seconds)| {
            limits
                .get(key)
                .is_some_and(|at| at.elapsed().as_secs() < *seconds)
        }) {
            return Ok(HttpResponse::Ok().json(json!({"message":MESSAGE})));
        }
        limits.retain(|key, at| !key.starts_with("member-reset-") || at.elapsed().as_secs() < 3600);
        for (key, _) in keys {
            limits.insert(key, std::time::Instant::now());
        }
    }
    let mut conn = data.db_conn()?;
    use crate::schema::users::dsl as u;
    let user = u::users
        .filter(
            diesel::dsl::sql::<diesel::sql_types::Bool>("lower(email)=").bind::<Text, _>(&email),
        )
        .first::<users::User>(&mut conn)
        .optional()?;
    if let Some(user) = user.filter(|u| u.is_active || u.password_hash.is_empty()) {
        // Existing membership on another host is not authority to recover this account here.
        let memberships = crate::models::memberships::get_memberships_for_user(&mut conn, user.id)?;
        #[derive(QueryableByName)]
        struct Count {
            #[diesel(sql_type=diesel::sql_types::BigInt)]
            count: i64,
        }
        let invited = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM member_invitations WHERE recipient_id=? AND host_id=?",
        )
        .bind::<Integer, _>(user.id)
        .bind::<Integer, _>(host.0.id)
        .get_result::<Count>(&mut conn)?
        .count
            > 0;
        if !memberships
            .iter()
            .any(|m| m.host_id == host.0.id && m.active)
            && !invited
        {
            return Ok(HttpResponse::Ok().json(json!({"message":MESSAGE})));
        }
        let token = uuid::Uuid::new_v4().to_string();
        conn.immediate_transaction::<_,AppError,_>(|conn|{
   diesel::sql_query("UPDATE member_password_resets SET used_at=CURRENT_TIMESTAMP WHERE user_id=? AND host_id=? AND used_at IS NULL").bind::<Integer,_>(user.id).bind::<Integer,_>(host.0.id).execute(conn)?;
   diesel::sql_query("INSERT INTO member_password_resets(token_hash,user_id,host_id,expires_at) VALUES (?,?,?,datetime('now','+30 minutes'))").bind::<Text,_>(hash(&token)).bind::<Integer,_>(user.id).bind::<Integer,_>(host.0.id).execute(conn)?;Ok(())
  })?;
        drop(conn);
        let settings = data.settings.clone();
        let url = format!(
            "{}/reset-password/#token={token}",
            host.0.base_url.trim_end_matches('/')
        );
        let site = host.0.display_name.clone();
        let result=web::block(move||->Result<(),String>{
   use lettre::{Message,SmtpTransport,Transport,transport::smtp::authentication::Credentials};
   let from=if settings.email.smtp_from_email.trim().is_empty(){&settings.smtp.username}else{&settings.email.smtp_from_email};
   let mail=Message::builder().from(from.parse().map_err(|_|"Email sender is not configured")?).to(user.email.parse().map_err(|_|"Invalid recipient")?).subject(format!("Reset your {site} password"))
    .body(format!("Reset your password using this private link:\n\n{url}\n\nThis link expires in 30 minutes and can be used once. If you did not request this, you can ignore this email.")).map_err(|e|e.to_string())?;
   SmtpTransport::relay(&settings.smtp.server).map_err(|e|e.to_string())?.port(settings.smtp.port).timeout(Some(std::time::Duration::from_secs(30))).credentials(Credentials::new(settings.smtp.username,settings.smtp.password)).build().send(&mail).map_err(|e|e.to_string())?;Ok(())
  }).await;
        if !matches!(result, Ok(Ok(()))) {
            log::error!("Member password recovery email failed (host {})", host.0.id);
        }
    }
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"message":MESSAGE})))
}
pub(crate) fn complete_password(
    conn: &mut SqliteConnection,
    host: i32,
    token: &str,
    password: &str,
) -> Result<(), AppError> {
    if password.len() < 12 || password.len() > 72 {
        return Err(AppError::BadRequest(
            "Use a password between 12 and 72 bytes".into(),
        ));
    }
    uuid::Uuid::parse_str(token)
        .map_err(|_| AppError::BadRequest("Invalid or expired password reset link".into()))?;
    conn.immediate_transaction::<_,AppError,_>(|conn|{
  let account=diesel::sql_query("SELECT user_id FROM member_password_resets WHERE token_hash=? AND host_id=? AND used_at IS NULL AND expires_at>CURRENT_TIMESTAMP")
   .bind::<Text,_>(hash(token)).bind::<Integer,_>(host).get_result::<Account>(conn).optional()?.ok_or_else(||AppError::BadRequest("Invalid or expired password reset link".into()))?;
  let user=users::get_user(conn,account.user_id)?;
  if !user.is_active&&!user.password_hash.is_empty(){return Err(AppError::BadRequest("This account cannot reset its password".into()));}
  users::set_password(conn,user.id,password)?;
  if !user.is_active {users::activate_user(conn,user.id)?;crate::models::memberships::ensure_initial_membership(conn,user.id,host)?;}
  diesel::sql_query("UPDATE member_password_resets SET used_at=CURRENT_TIMESTAMP WHERE user_id=? AND used_at IS NULL").bind::<Integer,_>(user.id).execute(conn)?;
  diesel::sql_query("UPDATE member_invitations SET setup_hash=NULL WHERE recipient_id=?").bind::<Integer,_>(user.id).execute(conn)?;
  Ok(())
 })
}
async fn complete(
    data: web::Data<AppState>,
    host: HostContext,
    input: web::Json<CompleteReset>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    complete_password(&mut conn, host.0.id, &input.token, &input.password)?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"message":"Your password has been updated. Sign in with your new password."})))
}
pub fn configure(cfg: &mut web::ServiceConfig, path: &RoutePath) {
    cfg.service(register(
        "member_password_reset_request",
        Method::POST,
        path.as_str(),
        "password-reset/request",
        request,
        MemberRole::Public,
    ))
    .service(register(
        "member_password_reset_complete",
        Method::POST,
        path.as_str(),
        "password-reset/complete",
        complete,
        MemberRole::Public,
    ));
}
