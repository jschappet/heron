use actix_session::Session;
use diesel::Connection;
use super::{meshcore_invites, onboarding};
use actix_web::{HttpRequest, HttpResponse, Scope, web};
use serde_json::json;

use crate::errors::app_error::AppError;
use crate::errors::auth_error::AuthError;
use crate::middleware::host_utils::require_host;
use crate::models::user_token::verify_user_token;
use crate::routes::{register, RoutePath};
use serde::Deserialize;
//use crate::models::offers::*;
//use crate::routes::offers_api;
use crate::app_state::AppState;
use crate::models::users::{self};
use crate::types::TokenPurpose;
use crate::types::method::Method;
#[derive(Deserialize)]
struct RegisterData {
    username: String,
    email: String,
    password: Option<String>,
    onboarding: Option<onboarding::Choice>,
}

use actix_web::web::Either;

async fn register_new_user(
    data: web::Data<AppState>,
    req: HttpRequest,
    payload: Either<web::Json<RegisterData>, web::Form<RegisterData>>,
    session: Session,
) -> Result<HttpResponse, AppError> {

    let incoming_host = require_host(&req).await.unwrap(); // safe because fallback exists
    let base_url = incoming_host.base_url.as_str();
    let site_name = incoming_host.display_name.as_str(); 

    let mut conn = data.db_conn()?;

    let form = match payload {
        Either::Left(json) => json.into_inner(),
        Either::Right(form) => form.into_inner(),
    };

    log::info!("Registering new user: {}", form.username);
    // Check if email or username exists

    let invite = if incoming_host.host_name == "regenerateskagit.org" {
        session.get::<String>(meshcore_invites::SESSION_KEY)
            .map_err(|_| AppError::Internal("Could not load MeshCore invite".into()))?
    } else {
        None
    };
    let member = if incoming_host.host_name == onboarding::SITE {
        let password = form.password.as_deref().unwrap_or_default();
        if password.chars().count() < 12 || password.len() > 72 || form.username.trim().is_empty()
            || form.username.len() > 100 || form.email.parse::<lettre::Address>().is_err() {
            return Err(AppError::BadRequest("Enter a username, valid email and a password with at least 12 characters and at most 72 bytes.".into()));
        }
        let choice = form.onboarding.as_ref().ok_or_else(|| AppError::BadRequest("Choose a Work Set.".into()))?;
        Some((onboarding::resolve(&mut conn, incoming_host.id, choice)?, password))
    } else { None };
    let result = users::register_user(
        &mut conn,
        &form.username.to_ascii_lowercase(),
        &form.email.to_ascii_lowercase(),
        base_url, 
        site_name, 
        &data.settings,
        |conn, user_id| {
            if let Some((source, password)) = &member {
                users::set_password(conn, user_id, password)?;
                onboarding::reserve(conn, incoming_host.id, user_id, source)?;
            }
            if let Some(id) = &invite {
                meshcore_invites::reserve(conn, incoming_host.id, id, user_id)?;
            }
            Ok(())
        },
    );
    if invite.is_some() && (result.is_ok() || matches!(&result, Err(AppError::NotFound(_)))) {
        session.remove(meshcore_invites::SESSION_KEY);
    }
    result?;

    Ok(HttpResponse::Ok().body("User registered successfully"))
}

async fn verify_account(
    host: crate::middleware::host::HostContext,
    data: web::Data<AppState>,
    token: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let token = token.into_inner();

    let verification = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let user_id = match verify_user_token(conn, &token, TokenPurpose::VerifyAccount) {
            Ok(user_id) => user_id,
            Err(error) => return Ok(Err(error)),
        };
        users::activate_user(conn, user_id)?;
        let linked = meshcore_invites::link_verified_user(conn, user_id)?;
        log::info!("User account verified for user_id: {}", user_id);
        Ok(Ok(linked))
    })?;

    match verification {
        Ok(linked) => {
            let location = if host.0.host_name == onboarding::SITE {
                "/join/?verified=1"
            } else if linked {
                "/login/?verified=1&meshcore=1"
            } else {
                "/login/?verified=1"
            };
            Ok(HttpResponse::Found().append_header(("Location", location)).finish())
        }
        Err(e) => {
            log::warn!("Failed to verify account: {}", e);

            let location = if host.0.host_name == onboarding::SITE {
                "/join/?error=invalid_or_expired_token"
            } else {
                "/login/?error=invalid_or_expired_token"
            };
            Ok(HttpResponse::Found()
                .append_header(("Location", location))
                .finish())
        }
    }
}

#[cfg(debug_assertions)]
async fn register_new_user_off(
    data: web::Data<AppState>,
    form: web::Json<RegisterData>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    log::info!("Registering new user: {}", form.username);
    // Check if email or username exists
    if users::get_user_by_username(&mut conn, &form.username.clone()).is_ok() {
        return Err(AppError::User("Username already exists".to_string()));
    }

    if users::get_user_by_email(&mut conn, form.email.clone()).is_ok() {
        return Err(AppError::User("Email already exists".to_string()));
    }

    // Create user
    match users::create_user(&mut conn, &form.username, Some(&form.email)) {
        Ok(user) => Ok(HttpResponse::Ok().json(user)),
        Err(_) => Err(AppError::User("Failed to create user".to_string())),
    }
}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
struct LoginData {
    username: String,
    password: String,
}

async fn login(
    host: crate::middleware::host::HostContext,
    session: Session,
    form: web::Form<LoginData>,
    data: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let form = form.into_inner();

    match users::authenticate_user(&mut conn, form.username.to_ascii_lowercase(), form.password) {
        Ok(user) => {
            if !user.is_active {
                log::warn!("User {} is not active", user.id);
                return Err(AppError::Auth(AuthError::Forbidden("Inactive user")));
            }
            crate::models::memberships::ensure_initial_membership(&mut conn, user.id, host.0.id)?;
            let onboarded = host.0.host_name == onboarding::SITE
                && onboarding::finish(&mut conn, host.0.id, user.id)?;
            // store user id in session
            log::info!("User {} logged in {}", user.username, user.id);
            session
                .insert("user_id", user.id)
                .expect("Failed to insert session");
            Ok(HttpResponse::Ok().json(json!({
                "message": format!("Welcome, {}!", user.username), "onboarded": onboarded
            })))
            //Ok(HttpResponse::Ok().body(format!("Welcome, {}!", user.username)))
        }
        Err(_) => Err(AppError::Auth(AuthError::Forbidden("Invalid credentials"))),
    }
}

async fn logout(session: Session) -> Result<HttpResponse, AppError> {
    log::debug!("Logging User out");

    session.remove("user_id");
    session.purge();

    Ok(HttpResponse::Ok().body("Logged out"))
}



/* =========================
   Public Scope
   ========================= */


pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .configure(|cfg| onboarding::configure(cfg, path))
        .configure(|cfg| super::member_password_reset::configure(cfg, path))
        .service(register(
            "register_new_user",
            Method::POST,
            path.as_str(),
            "register",
            register_new_user,
            crate::types::MemberRole::Public,
        ))
        .service(register(
            "verify_account",
            Method::GET,
            path.as_str(),
            "/token/{token}",
            verify_account,
            crate::types::MemberRole::Public,
        ))
        .service(register(
            "login",
            Method::POST,
            path.as_str(),
            "/login",
            login,
            crate::types::MemberRole::Public,
        ))
        .service(register(
            "logout",
            Method::POST,
            path.as_str(),
            "/logout",
            logout,
            crate::types::MemberRole::Member,
        ))
}
