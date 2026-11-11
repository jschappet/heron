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

use serde_json::json;
use std::path::Path;

// Example DB and Mail modules; adapt to your code
mod db {
    pub fn ping() -> Result<(), ()> {
        // lightweight DB check, e.g. SELECT 1
        Ok(())
    }
}

mod mail {
    pub fn ping() -> Result<(), ()> {
        // lightweight SMTP check (connection test only)
        Ok(())
    }
}

use crate::build_info;


async fn online() -> impl Responder {
    // Build info from env

    // System health checks
    let db_status = if db::ping().is_ok() { "ok" } else { "fail" };
    let mail_status = if mail::ping().is_ok() { "ok" } else { "fail" };
    let uploads_status = if Path::new("/shared/uploads").exists() { "ok" } else { "fail" };

    HttpResponse::Ok().json(json!({
        "build": build_info::BUILD_TIME,
        "build_date": build_info::BUILD_DATE,
        "status": {
            "db": db_status,
            "mail": mail_status,
            "uploads": uploads_status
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
    web::scope("")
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
    async fn role_dependent_capabilities_are_not_cacheable() {
        let host = HostContext(std::rc::Rc::new(crate::middleware::host::HostInfo {
            id:1,slug:"test".into(),host_name:"test.local".into(),display_name:"Test".into(),base_url:"https://test.local".into()
        }));
        let request = test::TestRequest::default().to_http_request();
        let response = capabilities(None,host).await.respond_to(&request);
        assert_eq!(response.headers().get("Cache-Control").unwrap(),"private, no-store");
    }
}
