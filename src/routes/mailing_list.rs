use actix_web::{HttpRequest, HttpResponse, Responder, Scope, web};
use std::collections::HashSet;
use std::time::Instant;
//use actix_web::http::header::{ContentDisposition, DispositionParam, DispositionType};
use chrono::{NaiveDateTime, Utc, Duration};
use diesel::prelude::*;
use crate::errors::app_error::AppError;
use crate::routes::{register, RoutePath};
use crate::types::method::Method;
//use diesel::sqlite::SqliteConnection;
//use image::{ImageFormat, Luma};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
//use uuid::Uuid;

use crate::app_state::AppState;
use crate::middleware::host_utils::require_host_id;
// use crate::registration::Registration;
//use crate::schema::mailing_list_subscribers;
use crate::schema::mailing_list_subscribers::dsl::*;
use crate::settings::Settings;
use crate::validator::AuthContext;
//use crate::{generate_ticket_ids, registration, users};
use hmac::{Hmac, Mac};
use base64::{engine::general_purpose, Engine as _};

use lettre::{Message, SmtpTransport, Transport};
use lettre::message::Mailbox;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Queryable, Selectable, Insertable, Identifiable, Serialize, Deserialize)]
#[diesel(table_name = crate::schema::mailing_list_subscribers)]
pub struct Subscriber {
    pub id: i32,
    pub host_id: i32,
    pub name: String,
    pub email: String,
    pub confirmed: bool,
    pub confirmation_token: Option<String>,
    pub unsubscribed: bool,
    pub created_at: NaiveDateTime,
    pub message: Option<String>,

}

#[derive(Debug, Insertable)]
#[diesel(table_name = crate::schema::mailing_list_subscribers)]
pub struct NewSubscriber<'a> {
    pub host_id: i32,
    pub name: &'a str,
    pub email: &'a str,
    pub confirmation_token: Option<&'a str>,
    pub message: Option<String>,

}

#[derive(Deserialize)]
pub struct SubscribeForm {
    pub name: String,
    pub email: String,
    pub nickname: Option<String>,      // honeypot
    pub company: Option<String>,       // honeypot
    pub website: Option<String>,       // honeypot
    pub form_started_at: Option<i64>,  // unix timestamp for timing check
    pub message: Option<String>,
}

fn normalize_email(addr: &str) -> String {
    let lower = addr.to_lowercase();
    if let Some((local, domain)) = lower.split_once('@') {
        if domain == "gmail.com" {
            return format!("{}@{}", local.replace('.', ""), domain);
        }
    }
    lower
}

fn validate_submission(form: &SubscribeForm) -> Result<(), &'static str> {
    let name_val = form.name.trim();
    let msg = form.message.as_deref().unwrap_or("").trim();

    if name_val.len() < 3 {
        return Err("Name too short.");
    }
    if !name_val.chars().any(|c| "aeiouAEIOU".contains(c)) {
        return Err("Name appears invalid.");
    }

    if !msg.is_empty() {
        if msg.len() < 10 {
            return Err("Message too short.");
        }
        if !msg.contains(' ') {
            return Err("Message appears invalid.");
        }
        let unique: HashSet<char> = msg.chars().collect();
        if msg.len() > 8 && unique.len() as f32 / msg.len() as f32 > 0.85 {
            return Err("Message appears to be random.");
        }
    }

    if let Some((local_part, _)) = form.email.split_once('@') {
        if local_part.matches('.').count() > 3 {
            return Err("Email address appears invalid.");
        }
    }

    Ok(())
}

fn get_client_ip(req: &HttpRequest) -> String {
    req.headers()
        .get("X-Forwarded-For")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| {
            req.peer_addr()
                .map(|a| a.ip().to_string())
                .unwrap_or_else(|| "unknown".to_string())
        })
}


#[derive(Serialize)]
pub struct PasswordResetContext<'a> {
    pub user_name: &'a str,
    pub reset_link: &'a str,
    pub site_name: &'a str,
}

// Helper: Generate a secure token with expiry
fn generate_token(other_email: &str, secret: &str, expiry_minutes: i64) -> String {
    let expiry = Utc::now() + Duration::minutes(expiry_minutes);
    let payload = format!("{}:{}", other_email, expiry.timestamp());
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(payload.as_bytes());
    let sig = general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{}.{}.{}", other_email, expiry.timestamp(), sig)
}

// Helper: Validate token and check expiry
fn validate_token(token: &str, secret: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 { return None; }
    let other_email = parts[0];
    let expiry: i64 = parts[1].parse().ok()?;
    let sig = parts[2];
    if Utc::now().timestamp() > expiry { return None; }
    let payload = format!("{}:{}", other_email, expiry);
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(payload.as_bytes());
    let expected_sig = general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    if sig == expected_sig { Some(other_email.to_string()) } else { None }
}

// POST /subscribe
async fn subscribe(
    req: HttpRequest,
    data: web::Data<AppState>,
    form: web::Json <SubscribeForm>,
) -> impl Responder {

    // Get host ID — always returns a valid ID now
    let incoming_host_id = match require_host_id(&req).await {
        Ok(value) if value > 0 => value,
        Ok(_) => return HttpResponse::BadRequest().body("Unknown site."),
        Err(response) => return response,
    };

    // Honeypot checks
    let honeypot_triggered = [&form.nickname, &form.company, &form.website]
        .iter()
        .any(|f| f.as_deref().map(|s| !s.is_empty()).unwrap_or(false));
    if honeypot_triggered {
        return HttpResponse::Ok().body("Thank you for subscribing.");
    }

    // Timing check
    if let Some(started_at) = form.form_started_at {
        if Utc::now().timestamp() - started_at < 3 {
            return HttpResponse::BadRequest().body("Submission too fast.");
        }
    }

    // Rate limiting
    let client_ip = get_client_ip(&req);
    {
        let mut limiter = data.rate_limiter.lock().unwrap();
        if let Some(last_time) = limiter.get(&client_ip) {
            if last_time.elapsed().as_secs() < 10 {
                return HttpResponse::TooManyRequests().body("Too many requests. Please wait before trying again.");
            }
        }
        limiter.insert(client_ip, Instant::now());
    }

    // Basic validation
    if form.name.trim().is_empty() || form.email.trim().is_empty() || !form.email.contains('@') {
        return HttpResponse::BadRequest().body("Invalid input.");
    }

    // Spam heuristics
    if let Err(reason) = validate_submission(&form) {
        return HttpResponse::BadRequest().body(reason);
    }

    let secret = std::env::var("MAILING_LIST_SECRET").unwrap_or_else(|_| "changeme".to_string());
    let token = generate_token(&form.email, &secret, 60 * 24); // 24h expiry

    let normalized = normalize_email(&form.email);

    let mut conn = data.db_pool.get().expect("DB connection failed");
    let saved = conn.transaction::<(), diesel::result::Error, _>(|conn| {
        let existing = mailing_list_subscribers
            .filter(email.eq(&normalized))
            .filter(host_id.eq(incoming_host_id))
            .select(Subscriber::as_select())
            .first::<Subscriber>(conn)
            .optional()?;
        if let Some(sub) = existing {
            log::info!("Updating existing subscriber: {}", sub.email);
            diesel::update(mailing_list_subscribers.filter(email.eq(&normalized)).filter(host_id.eq(incoming_host_id)))
                .set((
                    name.eq(&form.name),
                    confirmation_token.eq(Some(token.clone())),
                    unsubscribed.eq(false),
                    confirmed.eq(false),
                    host_id.eq(incoming_host_id),
                    message.eq(&form.message),
                ))
                .execute(conn)?;
        } else {
            let new_sub = NewSubscriber {
                name: &form.name,
                email: &normalized,
                confirmation_token: Some(&token),
                host_id: incoming_host_id,
                message: form.message.clone(),
            };
            diesel::insert_into(mailing_list_subscribers)
                .values(&new_sub)
                .execute(conn)?;
        }
        crate::services::contact_messages::record(conn, incoming_host_id, &form.name, &normalized, form.message.as_deref())?;
        Ok(())
    });
    if let Err(error) = saved {
        log::error!("Contact submission could not be saved: {error}");
        return HttpResponse::InternalServerError().body("Your message could not be saved. Please try again.");
    }
    // TODO: Send confirmation email with link: /confirm/<token>
    // send_confirmation_email(&form.email, &token);

    HttpResponse::Ok().body("Check your email for a confirmation link.")
}

// GET /confirm/<token>
async fn confirm(
    data: web::Data<AppState>,
    token: web::Path<String>,
) -> impl Responder {
    let secret = std::env::var("MAILING_LIST_SECRET").unwrap_or_else(|_| "changeme".to_string());
    if let Some(email_val) = validate_token(&token, &secret) {
        let mut conn = data.db_pool.get().expect("DB connection failed");
        let updated = diesel::update(mailing_list_subscribers.filter(email.eq(&email_val)))
            .set((confirmed.eq(true), confirmation_token.eq::<Option<String>>(None)))
            .execute(&mut conn)
            .expect("DB update error");
        if updated > 0 {
            return HttpResponse::Ok().body("Subscription confirmed! Thank you.");
        }
    }
    HttpResponse::BadRequest().body("Invalid or expired confirmation link.")
}

// GET /unsubscribe/<token>
async fn unsubscribe(
    data: web::Data<AppState>,
    token: web::Path<String>,
) -> impl Responder {
    let secret = std::env::var("MAILING_LIST_SECRET").unwrap_or_else(|_| "changeme".to_string());
    if let Some(email_val) = validate_token(&token, &secret) {
        let mut conn = data.db_pool.get().expect("DB connection failed");
        let updated = diesel::update(mailing_list_subscribers.filter(email.eq(&email_val)))
            .set(unsubscribed.eq(true))
            .execute(&mut conn)
            .expect("DB update error");
        if updated > 0 {
            return HttpResponse::Ok().body("You have been unsubscribed. Goodbye!");
        }
    }
    HttpResponse::BadRequest().body("Invalid or expired unsubscribe link.")
}


#[derive(Debug, Serialize, Queryable, Selectable)]
#[diesel(table_name = crate::schema::mailing_list_subscribers)]
pub struct SubscriberView {
    pub name: String,
    pub email: String,
    pub created_at: NaiveDateTime,
    pub message: Option<String>,
}

async fn list_subscribers(
    req: HttpRequest,
    _auth: AuthContext,
    data: web::Data<AppState>
    ) -> Result<HttpResponse, AppError> {
        // Get host ID — always returns a valid ID now
    let incoming_host_id = require_host_id(&req).await.unwrap(); // safe because fallback exists
    
    let mut conn = data.db_pool.get().expect("DB connection failed");
    let subs = mailing_list_subscribers
    .filter(host_id.eq(incoming_host_id))
    .order(created_at.desc())
    .select(SubscriberView::as_select())
    .load::<SubscriberView>(&mut conn)?;

    Ok(HttpResponse::Ok().json(subs))
}


pub fn send_templated_email<T: serde::Serialize>(
    to_email: &str,
    user_name: &str,
    subject: &str,
    html_template: &str,
    text_template: &str,
    context: &T,
    settings: &Settings,
) -> Result<(), Box<dyn std::error::Error>> {

        
    
    let mut handlebars = Handlebars::new();

    handlebars.register_template_file("html", html_template)?;
    handlebars.register_template_file("text", text_template)?;

    let html_body = handlebars.render("html", context)?;
    let text_body = handlebars.render("text", context)?;

    let from_email = settings.smtp.username.parse()?;

let in_message = Message::builder()
    .from(from_email)
    .to(Mailbox::new(Some(user_name.to_string()), to_email.parse()?))
    .subject(subject)
    .multipart(
        lettre::message::MultiPart::alternative_plain_html(
            text_body,
            html_body,
        ),
    )?;

    let mailer = SmtpTransport::relay(settings.smtp.server.as_str())?
        .credentials((
            settings.smtp.username.as_str(),
            settings.smtp.password.as_str(),
        ).into())
        .port(settings.smtp.port)
        .build();

// log::info!(
//     "SMTP config: server={}, port={}, username={}",
//     settings.smtp.server,
//     settings.smtp.port,
//     settings.smtp.username
// );
//log::info!("Full email message: {:?}", in_message);

match mailer.send(&in_message) {
    Ok(res) => {
        log::info!("Email sent successfully: {:?}", res);
    }
    Err(e ) => {
        log::error!("SMTP send failed: {:?}", e);

        //if let Some(source) = e.source() {
        //    log::error!("Underlying cause: {:?}", source);
        //}

        return Err(e.into());
    }
}
    Ok(())
}


/// Sends a user account confirmation email with a verification link.
///
/// # Arguments
///
/// * `to_email` - Recipient's email address.
/// * `user_name` - Recipient's display name (for personalization).
/// * `token` - Verification token to include in the confirmation link.
///
/// # Errors
///
/// Returns any error that occurs during email construction or sending.
pub fn send_account_confirmation_email(
    to_email: &str,
    user_name: &str,
    token: &str,
    host_base_url: &str,
    host_display_name: &str,
    settings: &Settings,
) -> Result<(), Box<dyn std::error::Error>> {
    let verification_link = format!(
        "{}/api/auth/token/{}",
        //settings.email.base_url,
        host_base_url,
        token
    );

    let context = AccountVerificationContext {
        user_name,
        verification_link: &verification_link,
        site_name: host_display_name
    };

    send_templated_email(
        to_email,
        user_name,
        format!("Verify Your {} Account", host_display_name).as_str(),
        "templates/email/verify_token.hbs",
        "templates/email/verify_token_text.hbs",
        &context,
        settings,
    )
}

/// Sends a password reset email with a reset link.
/// # Arguments
/// * `to_email` - Recipient's email address.
/// * `user_name` - Recipient's display
/// * `token` - Password reset token to include in the reset link.
/// # Errors
/// Returns any error that occurs during email construction or sending. 
///    
pub fn send_password_reset_email(
    to_email: &str,
    user_name: &str,
    token: &str,
    host_base_url: &str,
    host_display_name: &str,
    settings: &Settings,
) -> Result<(), Box<dyn std::error::Error>> {
    let reset_link = format!(
        "{}/api/users/reset-password/{}",
        host_base_url,
        token
    );

    let context = PasswordResetContext {
        user_name,
        reset_link: &reset_link,
        site_name: host_display_name
    };

    send_templated_email(
        to_email,
        user_name,
        &settings.email.reset_password_subject,
        "templates/email/reset_password.hbs",
        "templates/email/reset_password_text.hbs",
        &context,
        settings,
    )
}



pub fn _send_account_confirmation_email_old(
    to_email: &str,
    user_name: &str,
    token: &str,
    host_display_name: &str, 
    settings: &Settings,
) -> Result<(), Box<dyn std::error::Error>> {
    // Build verification link
    let verification_link = format!(
        "{}/api/token/verify/{}",
        settings.email.base_url,
        token
    );


    // Initialize Handlebars
    let mut handlebars = Handlebars::new();

    // Load template from file
    handlebars.register_template_file(
        "verify_token",
        "templates/email/verify_token.hbs",
    )?;

    let context = AccountVerificationContext {
        user_name,
        verification_link: &verification_link,
        site_name: host_display_name
    };


    let html_body = handlebars.render("verify_token", &context)?;

    // Load template from file
    handlebars.register_template_file(
        "verify_token_text",
        "templates/email/verify_token_text.hbs",
    )?;

    let text_body = handlebars.render("verify_token_text", &context)?;

    // Construct the email
    let message_builder = Message::builder()
    
        .from(settings.email.smtp_from_email.parse()?)
        .to(Mailbox::new(Some(user_name.to_string()), to_email.parse()?))
        .subject(settings.email.verify_token_subject.clone())
        .multipart(
            lettre::message::MultiPart::alternative_plain_html(
                text_body,
                html_body,
            )
        )?;

    // SMTP transport
    let mailer = SmtpTransport::relay(settings.smtp.server.as_str())?
        .credentials((settings.smtp.username.as_str(), 
            settings.smtp.password.as_str()).into())
        .build();

    // Send the email
    mailer.send(&message_builder)?;
    Ok(())
}


use handlebars::Handlebars;

#[derive(Serialize)]
struct AccountVerificationContext<'a> {
    user_name: &'a str,
    verification_link: &'a str,
    pub site_name: &'a str,
}



fn _send_confirmation_email(to_email: &str, new_name: &str, token: &str) -> Result<(), Box<dyn std::error::Error>> {
    let confirmation_link = format!("https://revillagesociety.org/api/subscribe/confirm/{}", token);

    let new_email = Message::builder()
        .from("ReVillage Society <noreply@revillagesociety.org>".parse()?)
        .to(Mailbox::new(Some(new_name.to_string()), to_email.parse()?))
        .subject("Please confirm your subscription")
        .multipart(
            lettre::message::MultiPart::alternative_plain_html(
                format!("Click to confirm: {}", confirmation_link),
                format!(
                    "<p>Hello {},</p><p>Please confirm your subscription by clicking the link below:</p><p><a href=\"{}\">Confirm Subscription</a></p>",
                    new_name, confirmation_link
                ),
            )   
        )?;

    let mailer = SmtpTransport::relay("smtp.revillagesociety.org")?
        .credentials(("smtp-username", "smtp-password").into())
        .build();

    mailer.send(&new_email)?;
    Ok(())
}


#[cfg(test)]
mod integration_tests {
    use super::*;
    //use crate::{models::user_token::verify_user_token, test_support::db::setup_test_db};

    #[test]
    fn verify_handlebars_templates() {
        let mut handlebars = Handlebars::new();
        handlebars.register_template_file("html", "templates/email/verify_token.hbs").unwrap();
        handlebars.register_template_file("text", "templates/email/verify_token_text.hbs").unwrap();
        let context = AccountVerificationContext {
            user_name: "river&bank",
            verification_link: "https://example.org/api/auth/token/sample",
            site_name: "Regenerate Skagit",
        };

        let html = handlebars.render("html", &context).unwrap();
        let text = handlebars.render("text", &context).unwrap();
        for body in [&html, &text] {
            assert!(body.contains("Welcome to Regenerate Skagit!"));
            assert!(body.contains("within one hour"));
            assert!(body.contains(context.verification_link));
        }
        assert!(html.contains("<strong>Your username</strong>"));
        assert!(html.contains("river&amp;bank"));
        assert!(html.contains(&format!(r#"href="{}""#, context.verification_link)));
        assert!(text.contains("\nYour username: river&bank\n"));
    }
}

pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
    // POST /subscribe
.service(register(
    "subscribe",
    Method::POST,
    path.as_str(),
    "subscribe",
    subscribe,
    crate::types::MemberRole::Public,
))

// GET /confirm/{token}
.service(register(
    "confirm_subscription",
    Method::GET,
    path.as_str(),
    "confirm/{token}",
    confirm,
    crate::types::MemberRole::Public,
))

// GET /unsubscribe/{token}
.service(register(
    "unsubscribe",
    Method::GET,
    path.as_str(),
    "unsubscribe/{token}",
    unsubscribe,
    crate::types::MemberRole::Public,
))

}


// GET /mailing_list
pub fn admin_scope(path: &RoutePath) -> Scope {
    web::scope("")
    .service(register(
    "list_subscribers",
    Method::GET,
    path.as_str(),
    "mailing_list",
    list_subscribers,
    crate::types::MemberRole::Admin,
))
}

// .service(subscribe)
//         .service(confirm)
//         .service(unsubscribe)
//         .service(list_subscribers)