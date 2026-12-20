//! Only authenticated member-site users may publish an issue through Heron.
use super::{RoutePath, register};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    types::{MemberRole, method::Method},
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpResponse, web};
use base64::{Engine, engine::general_purpose::STANDARD};
use diesel::prelude::*;
use serde::Deserialize;
use serde_json::json;
use std::{
    io::Cursor,
    path::PathBuf,
    time::{Duration, Instant},
};

const SITE: &str = "my.regenerateskagit.org";
const REPOSITORY: &str = "jschappet/my.regenereateskagit.org";
const MAX_IMAGE: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    page: String,
    summary: String,
    steps: String,
    expected: String,
    screenshot: Option<String>,
    public_consent: bool,
}

fn authorize(host: &HostContext, auth: &AuthContext) -> Result<(), AppError> {
    if host.0.host_name != SITE || host.0.id <= 0 {
        return Err(AppError::Unauthorized);
    }
    require_role_for_host(
        auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    Ok(())
}

fn issue_text(report: &Report) -> Result<(String, String), AppError> {
    let title = report.summary.trim();
    if !report.public_consent
        || title.is_empty()
        || title.chars().count() > 120
        || title.chars().any(char::is_control)
        || report.steps.chars().count() > 600
        || report.expected.chars().count() > 300
        || !report.page.starts_with('/')
        || report.page.len() > 200
        || !report
            .page
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-".contains(&b))
    {
        return Err(AppError::BadRequest(
            "Check the report and confirm public sharing.".into(),
        ));
    }
    // Keep submitted text literal, including mentions, links and Markdown images.
    let mut body = format!("Page: https://{SITE}{}", report.page);
    for (label, text) in [
        ("What happened", title),
        ("Steps to reproduce", report.steps.trim()),
        ("Expected result", report.expected.trim()),
    ] {
        if !text.is_empty() {
            body.push_str(&format!("\n\n### {label}\n\n"));
            body.push_str(
                &text
                    .replace('\r', "")
                    .lines()
                    .map(|line| format!("    {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }
    Ok((title.into(), body))
}

fn screenshot(data: &str) -> Result<Vec<u8>, AppError> {
    let invalid = || AppError::BadRequest("Choose a smaller screenshot or remove it.".into());
    let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
    if bytes.len() > MAX_IMAGE || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(invalid());
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| invalid())?;
    // Re-encode to strip metadata and discard anything appended to the image.
    let mut clean = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut clean, 90)
        .encode_image(&image)
        .map_err(|_| invalid())?;
    Ok(clean)
}

fn unavailable() -> HttpResponse {
    HttpResponse::ServiceUnavailable().json(json!({"message":"Issue reporting is unavailable. Please email skagit@regeneratecascadia.org."}))
}

#[derive(Deserialize)]
struct Created {
    number: u64,
}

fn github_request(
    client: &reqwest::Client,
    token: &str,
    title: &str,
    body: &str,
) -> reqwest::RequestBuilder {
    client
        .post(format!("https://api.github.com/repos/{REPOSITORY}/issues"))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "Heron-Skagit-Reports")
        .bearer_auth(token)
        .json(&json!({"title":title,"body":body}))
}

fn confirmation(auth: &AuthContext, username: &str, issue: Created, page: &str) -> HttpResponse {
    log::info!(
        "Report logged: user_id={} username={:?} repository={} issue=#{} page={}",
        auth.user_id,
        username,
        REPOSITORY,
        issue.number,
        page
    );
    HttpResponse::Created().json(json!({"submitted": true}))
}

async fn submit(
    auth: AuthContext,
    host: HostContext,
    data: web::Data<AppState>,
    input: web::Json<Report>,
) -> Result<HttpResponse, AppError> {
    authorize(&host, &auth)?;
    let report = input.into_inner();
    let (title, mut body) = issue_text(&report)?;
    let token = data.settings.github.skagit_issues_token.trim();
    if token.is_empty() {
        return Ok(unavailable());
    }
    {
        let key = format!("problem-report:{}:{}", host.0.id, auth.user_id);
        let mut limits = data
            .rate_limiter
            .lock()
            .map_err(|_| AppError::Internal("Report limit unavailable".into()))?;
        limits.retain(|k, t| {
            !k.starts_with("problem-report:") || t.elapsed() < Duration::from_secs(60)
        });
        if limits.contains_key(&key) {
            return Ok(HttpResponse::TooManyRequests()
                .json(json!({"message":"Please wait a minute between reports."})));
        }
        limits.insert(key, Instant::now());
    }
    // Resolve the session identity before posting. Release the connection before network I/O.
    let username = {
        use crate::schema::users;
        let mut conn = data.db_conn()?;
        users::table
            .find(auth.user_id)
            .select(users::username)
            .first::<String>(&mut conn)?
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| AppError::Internal("Issue client unavailable".into()))?;
    let mut attachment = None;
    if let Some(encoded) = report.screenshot {
        let bytes = web::block(move || screenshot(&encoded))
            .await
            .map_err(|_| AppError::Internal("Screenshot processing failed".into()))??;
        let config = &data.settings.web_config;
        let name = format!("problem-reports/{}.jpg", uuid::Uuid::new_v4());
        let url = super::uploads::upload_image_url(
            reqwest::Url::parse(&format!("https://{SITE}/")).unwrap(),
            &config.image_site_path,
            &name,
        )
        .map_err(|_| AppError::Internal("Invalid image URL".into()))?;
        let dir = PathBuf::from(&config.upload_dir);
        let file = dir.join(&name);
        if dir.as_os_str().is_empty() {
            return Ok(unavailable());
        }
        if tokio::fs::create_dir_all(dir.join("problem-reports"))
            .await
            .is_err()
            || tokio::fs::write(&file, bytes).await.is_err()
        {
            let _ = tokio::fs::remove_file(&file).await;
            return Ok(unavailable());
        }
        attachment = Some(file);
        body.push_str(&format!("\n\n![Screenshot]({url})"));
    }
    let response = github_request(&client, token, &title, &body).send().await;
    if let Ok(response) = response {
        if response.status() == reqwest::StatusCode::CREATED {
            if let Ok(issue) = response.json::<Created>().await {
                return Ok(confirmation(&auth, &username, issue, &report.page));
            }
        } else {
            log::warn!("GitHub issue creation returned {}", response.status());
        }
    }
    if let Some(file) = attachment {
        let _ = tokio::fs::remove_file(file).await;
    }
    Ok(HttpResponse::BadGateway()
        .json(json!({"message":"Could not confirm submission. Please contact support by email."})))
}

pub fn configure(cfg: &mut web::ServiceConfig, path: &RoutePath) {
    cfg.service(
        register(
            "member_problem_report",
            Method::POST,
            path.as_str(),
            "problem-report",
            submit,
            MemberRole::Member,
        )
        .app_data(web::JsonConfig::default().limit(3 * 1024 * 1024)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{middleware::host::HostInfo, validator::MembershipContext};
    use std::rc::Rc;

    fn sample() -> Report {
        Report {
            page: "/enter/task/".into(),
            summary: "Missing task".into(),
            steps: "Open a task\n![image](https://example.org)".into(),
            expected: "Show details".into(),
            screenshot: None,
            public_consent: true,
        }
    }

    #[actix_web::test]
    async fn confirmation_keeps_issue_and_reporter_in_server_logs_only() {
        let _ = env_logger::Builder::new()
            .filter_module("heron::routes::problem_reports", log::LevelFilter::Info)
            .is_test(true)
            .try_init();
        let auth = AuthContext {
            user_id: 42,
            memberships: vec![],
        };
        let response = confirmation(&auth, "sample-reporter", Created { number: 123 }, "/todos/");
        assert_eq!(response.status(), 201);
        assert!(!response.headers().contains_key("location"));
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            json!({"submitted":true})
        );
    }

    #[actix_web::test]
    async fn anonymous_request_cannot_create_issue() {
        use actix_web::{App, test};
        let app = test::init_service(
            App::new().service(
                web::scope("/api/member")
                    .configure(|cfg| configure(cfg, &RoutePath::new(&["/api", "member"]))),
            ),
        )
        .await;
        let req = test::TestRequest::post()
            .uri("/api/member/problem-report")
            .set_json(
                json!({"page":"/","summary":"Test","steps":"","expected":"","public_consent":true}),
            )
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 401);
    }
    #[test]
    fn active_membership_must_match_site() {
        let host = |name: &str| {
            HostContext(Rc::new(HostInfo {
                id: 1,
                slug: "skagit".into(),
                host_name: name.into(),
                display_name: "Test".into(),
                base_url: String::new(),
            }))
        };
        let mut auth = AuthContext {
            user_id: 5,
            memberships: vec![MembershipContext {
                host_id: 2,
                role: MemberRole::Admin,
            }],
        };
        assert!(authorize(&host(SITE), &auth).is_err());
        auth.memberships[0].host_id = 1;
        auth.memberships[0].role = MemberRole::Member;
        assert!(authorize(&host(SITE), &auth).is_ok());
        assert!(authorize(&host("regenerateskagit.org"), &auth).is_err());
    }
    #[test]
    fn requires_consent_and_path_only() {
        let mut r = sample();
        r.public_consent = false;
        assert!(issue_text(&r).is_err());
        r.public_consent = true;
        for path in [
            "/join/?invitation=private",
            "/reset-password/#private",
            "https://example.org/",
        ] {
            r.page = path.into();
            assert!(issue_text(&r).is_err());
        }
        r.page = "/".into();
        r.summary = "  ".into();
        assert!(issue_text(&r).is_err());
    }
    #[test]
    fn credential_is_only_in_the_header_and_destination_is_fixed() {
        let (title, body) = issue_text(&sample()).unwrap();
        let req = github_request(&reqwest::Client::new(), "fake-secret", &title, &body)
            .build()
            .unwrap();
        assert_eq!(req.method(), reqwest::Method::POST);
        assert_eq!(
            req.url().as_str(),
            "https://api.github.com/repos/jschappet/my.regenereateskagit.org/issues"
        );
        assert_eq!(req.headers()["Authorization"], "Bearer fake-secret");
        let json: serde_json::Value =
            serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(json, json!({"title":title,"body":body}));
        assert!(body.contains("https://my.regenerateskagit.org/enter/task/"));
        assert!(body.contains("\n    ![image]"));
        assert!(!body.contains("fake-secret"));
    }
    #[test]
    fn reencodes_images_and_rejects_malformed_data() {
        assert!(screenshot("bad").is_err());
        assert!(screenshot(&STANDARD.encode("<svg/>")).is_err());
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(12, 9))
            .unwrap();
        bytes.extend_from_slice(b"private metadata");
        let clean = screenshot(&STANDARD.encode(bytes)).unwrap();
        assert!(!clean.ends_with(b"private metadata"));
        assert_eq!(image::load_from_memory(&clean).unwrap().width(), 12);
    }
}
