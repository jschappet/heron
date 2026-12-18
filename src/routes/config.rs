use actix_web::{HttpRequest, HttpResponse, Responder, Scope, web};
//use reqwest::Method;
use serde::Serialize;

use crate::domains::ledger_domain::LedgerDomain;
use crate::errors::app_error::AppError;
use crate::middleware::host::{self, HostContext};
use crate::middleware::host_utils::require_host;
use crate::routes::{register, role_allows, routes, RoutePath};
use crate::services::contribute_events::ContributionDomain;
use crate::types::method::Method;
use crate::types::{ConfigHash, DraftStatus, MemberRole};
use crate::types::{Difficulty, Dietary, ConfigOption};
use crate::validator::AuthContext;


#[derive(Serialize)]
pub struct ConfigResponse {
    pub difficulty: Vec<ConfigOption>,
    pub dietary: Vec<ConfigOption>,
    pub draft_status: Vec<ConfigOption>,
    pub contexts: Vec<ConfigHash>,
    
}


pub async fn get_config_api(
    ledger_domain: web::Data<LedgerDomain>,
    host: HostContext,
) -> Result<HttpResponse, AppError> {
    
    //let contribution = ledger_domain.get_effort_contexts(); // You can handle errors as needed
    let contribution = match ledger_domain.get_effort_contexts(host.0.id, crate::types::Audience::Public) {
        Ok(contribution) => contribution,
        Err(e) => return Err(e),
    };

    let config = ConfigResponse {
        draft_status: DraftStatus::all(),
        difficulty: Difficulty::all(),
        dietary: Dietary::all(),
        contexts: contribution, 
    };

    Ok(HttpResponse::Ok().json(config))
}

use crate::{app_state::AppState, build_info, db::DbPool};
use diesel::{QueryableByName, RunQueryDsl, sql_query, sql_types::Integer};
use serde_json::json;
use std::{path::Path, time::Duration};

#[derive(QueryableByName)]
struct DatabaseProbe {
    #[diesel(sql_type = Integer)]
    value: i32,
}

fn database_responds(pool: &DbPool) -> bool {
    let Ok(mut conn) = pool.get_timeout(Duration::from_millis(300)) else {
        return false;
    };
    sql_query("SELECT 1 AS value")
        .get_result::<DatabaseProbe>(&mut conn)
        .is_ok_and(|probe| probe.value == 1)
}

async fn online(data: web::Data<AppState>) -> HttpResponse {
    let (db, uploads) = web::block(move || {
        (
            database_responds(&data.db_pool),
            Path::new(&data.settings.web_config.upload_dir).is_dir(),
        )
    })
    .await
    .unwrap_or((false, false));
    let status = |ok| if ok { "ok" } else { "fail" };
    HttpResponse::Ok().insert_header(("Cache-Control", "no-store")).json(json!({
        "build": build_info::BUILD_TIME,
        "build_date": build_info::BUILD_DATE,
        "status": {
            "db": status(db),
            "mail": "not_checked",
            "uploads": status(uploads)
        }
    }))
}

async fn ping(req: HttpRequest) -> HttpResponse {
    match require_host(&req).await {
        Ok(host) => {
            log::debug!("Ping from host: {} (ID: {})", host.display_name, host.id);
            HttpResponse::Ok().body(format!("Host ID: {}, Slug: {}", host.id, host.slug))
        }
        Err(resp) => resp,
    }
}

#[derive(serde::Serialize)]
pub struct Capability {
    pub key: &'static str,
    pub url: String,
    pub method: &'static str,
    pub auth: bool,
}


pub async fn capabilities(user: Option<AuthContext>, host: HostContext) -> impl Responder {
    
    let mut roles = match user {
        Some(ref ctx) => ctx.memberships.iter().filter(|m| m.host_id == host.0.id).map(|m| m.role).collect::<Vec<_>>(),
        None => vec![MemberRole::Public],
    };

    // Content permissions include reviewer/admin access without requiring duplicate memberships.
    if roles.contains(&MemberRole::Admin) { roles.push(MemberRole::Reviewer); }
    if roles.contains(&MemberRole::Reviewer) { roles.push(MemberRole::Member); }
    let routes = {
        let guard = routes().lock().unwrap();

        guard
            .iter()
            .filter(|r| role_allows(&roles, &r.roles))
            .map(|r| Capability {
                key: r.key,
                url: r.url(),
                method: r.method,
                auth: !matches!(r.roles.as_slice(), [MemberRole::Public]),
            })
            .collect::<Vec<_>>()
    };

    HttpResponse::Ok().insert_header(("Cache-Control", "private, no-store")).json(routes)
}




async fn alpine_min() -> impl Responder {
    HttpResponse::Ok()
        .content_type("application/javascript")
        .body(include_bytes!("../../alpine.min.js").as_ref())
}

async fn alpine_custom() -> impl Responder {
    HttpResponse::Ok()
        .content_type("application/javascript")
        .body(include_bytes!("../../alpine_custom.js").as_ref())
}

async fn heron_client() -> impl Responder {
    HttpResponse::Ok()
        .content_type("application/javascript")
        .body(include_bytes!("../../shared/api/heron-client.mjs").as_ref())
}

pub fn scope(path: &RoutePath) -> Scope {
    use super::story_prompts;
    web::scope("")
        .service(register("published_story_prompts", Method::GET, path.as_str(), "/story-prompts", story_prompts::published, MemberRole::Public))
        .service(web::resource("/story-prompts/draft")
            .route(web::get().to(story_prompts::editor))
            .route(web::put().to(story_prompts::save)))
        .service(register("heron_client", Method::GET, path.as_str(), "/heron-client.mjs", heron_client, MemberRole::Public))
        .service(register("config", Method::GET, path.as_str(), "", get_config_api, MemberRole::Public))
        .service(register("online", Method::GET, path.as_str(), "/ONLINE", online, MemberRole::Public))
        .service(register("ping", Method::GET, path.as_str(), "/ping", ping, MemberRole::Public))
        .service(register("capabilities", Method::GET, path.as_str(), "/capabilities", capabilities, MemberRole::Public))
        .service(register("alpine.min.js", Method::GET, path.as_str(), "/alpine.min.js", alpine_min, MemberRole::Public))
        .service(register("alpine_custom.js", Method::GET, path.as_str(), "/alpine_custom.js", alpine_custom, MemberRole::Public))
}
#[cfg(test)]
mod client_module_tests {
    use super::*;
    use actix_web::{App, test};

    #[actix_web::test]
    async fn backend_serves_adapter_and_its_relative_module_dependency() {
        let app = test::init_service(App::new()
            .route("/api/config/alpine_custom.js", web::get().to(alpine_custom))
            .route("/api/config/heron-client.mjs", web::get().to(heron_client))).await;
        let response = test::call_service(&app,test::TestRequest::get().uri("/api/config/alpine_custom.js").to_request()).await;
        assert!(response.status().is_success());
        let body = test::read_body(response).await;
        assert!(std::str::from_utf8(&body).unwrap().contains("from './heron-client.mjs'"));
        let response = test::call_service(&app,test::TestRequest::get().uri("/api/config/heron-client.mjs").to_request()).await;
        assert!(response.status().is_success());
        assert_eq!(response.headers().get("Content-Type").unwrap(),"application/javascript");
        let body = test::read_body(response).await;
        assert_eq!(body.as_ref(),include_bytes!("../../shared/api/heron-client.mjs"));
    }

    #[actix_web::test]
    async fn online_checks_the_configured_directory_and_db_without_smtp() {
        let root = tempfile::tempdir().unwrap();
        let upload_dir = root.path().join("configured-uploads");
        let mut settings = crate::settings::Settings::default();
        settings.web_config.upload_dir = upload_dir.to_str().unwrap().to_owned();
        let pool = diesel::r2d2::Pool::builder()
            .max_size(1)
            .build(diesel::r2d2::ConnectionManager::<diesel::SqliteConnection>::new(":memory:"))
            .unwrap();
        let app = test::init_service(App::new()
            .app_data(web::Data::new(AppState {
                db_pool: pool.clone(),
                hb: std::sync::Arc::new(handlebars::Handlebars::new()),
                settings,
                rate_limiter: Default::default(),
            }))
            .service(web::scope("/api/config").service(scope(&RoutePath::new(&["/api", "config"])))))
            .await;

        for (kind, expected) in [("missing", "fail"), ("file", "fail"), ("directory", "ok")] {
            if kind == "file" {
                std::fs::write(&upload_dir, b"not a directory").unwrap();
            } else if kind == "directory" {
                std::fs::remove_file(&upload_dir).unwrap();
                std::fs::create_dir(&upload_dir).unwrap();
            }
            let response = test::call_service(&app,
                test::TestRequest::get().uri("/api/config/ONLINE").to_request()).await;
            assert!(response.status().is_success());
            assert_eq!(response.headers().get("Cache-Control").unwrap(), "no-store");
            let json: serde_json::Value = test::read_body_json(response).await;
            assert_eq!(json["build"], build_info::BUILD_TIME);
            assert_eq!(json["status"]["db"], "ok");
            assert_eq!(json["status"]["uploads"], expected, "{kind}");
            assert_eq!(json["status"]["mail"], "not_checked");
        }

        let _held_connection = pool.get().unwrap();
        let json: serde_json::Value = test::call_and_read_body_json(&app,
            test::TestRequest::get().uri("/api/config/ONLINE").to_request()).await;
        assert_eq!(json["status"]["db"], "fail");
        assert_eq!(json["status"]["uploads"], "ok");
    }

    #[actix_web::test]
    async fn role_dependent_capabilities_are_not_cacheable() {
        let host = HostContext(std::rc::Rc::new(crate::middleware::host::HostInfo {
            id:1,slug:"test".into(),host_name:"test.local".into(),display_name:"Test".into(),base_url:"https://test.local".into()
        }));
        let request = test::TestRequest::default().to_http_request();
        let response = capabilities(None,host).await.respond_to(&request);
        assert_eq!(response.headers().get("Cache-Control").unwrap(),"private, no-store");
    }
}
