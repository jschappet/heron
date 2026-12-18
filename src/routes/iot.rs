use crate::services::{
    iot_enrollment::{self, Action, Error, Status},
    iot_metrics::{self, Reading},
};
use crate::{
    app_state::AppState,
    types::{MemberRole, method::Method},
    validator::{AuthContext, require_role_for_host},
};
use crate::{
    middleware::{host::HostInfo, host_utils::require_host},
    routes::{RoutePath, register},
};
use actix_web::{FromRequest, HttpRequest, HttpResponse, Scope, web};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::IpAddr, rc::Rc};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Firmware {
    name: String,
    version: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    device_id: String,
    name: String,
    ip_address: IpAddr,
    port: u16,
    deployed_code: Firmware,
    capabilities: Vec<String>,
}
fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}
async fn known_host(req: &HttpRequest) -> Result<Rc<HostInfo>, HttpResponse> {
    let host = require_host(req).await?;
    if host.id <= 0 {
        return Err(HttpResponse::BadRequest().json(json!({"error":"Unknown host"})));
    }
    Ok(host)
}
async fn viewer(req: &HttpRequest, admin: bool) -> Result<AuthContext, HttpResponse> {
    let host = known_host(req).await?;
    let auth = AuthContext::extract(req)
        .await
        .map_err(|_| HttpResponse::Unauthorized().finish())?;
    let roles = if admin {
        vec![MemberRole::Admin]
    } else {
        vec![MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin]
    };
    require_role_for_host(&auth, host.id, &roles)
        .map_err(|_| HttpResponse::Forbidden().finish())?;
    Ok(auth)
}
fn failure(e: Error) -> HttpResponse {
    match e {
        Error::Forbidden => HttpResponse::Forbidden()
            .json(json!({"error":"Credential revoked or belongs to another host/device"})),
        Error::Conflict => HttpResponse::Conflict().json(
            json!({"error":"Conflicting report, invalid state, or replacement approval required"}),
        ),
        Error::RateLimited => HttpResponse::TooManyRequests()
            .insert_header(("Retry-After", "10800"))
            .json(json!({"error":"IoT limit reached","retry_after_seconds":10800})),
        Error::Unavailable => HttpResponse::ServiceUnavailable().finish(),
        Error::NotFound => HttpResponse::NotFound().finish(),
        Error::Database(e) => {
            log::error!("IoT database operation failed: {}", e);
            HttpResponse::InternalServerError().json(json!({"error":"Unable to save IoT data"}))
        }
    }
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub async fn post_iot(
    req: HttpRequest,
    body: web::Json<Value>,
    data: web::Data<AppState>,
) -> HttpResponse {
    let host = match known_host(&req).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let hash = match req
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(iot_enrollment::token_hash)
    {
        Some(h) => h,
        None => {
            return HttpResponse::Unauthorized()
                .insert_header(("WWW-Authenticate", "Bearer"))
                .json(json!({"error":"Expected a device-generated 256-bit lowercase hex token"}));
        }
    };
    let mut payload = body.into_inner();
    let reading=match payload.as_object_mut().and_then(|p|p.remove("reading")) {
        None=>None,
        Some(v)=>match serde_json::from_value::<Reading>(v) {
            Ok(r) if r.is_valid()=>Some(r),
            _=>return HttpResponse::BadRequest().json(json!({"error":"Invalid reading envelope or data limits (object, 12 KiB, depth 8)"})),
        }
    };
    let registration = match serde_json::from_value::<Registration>(payload) {
        Ok(r)
            if valid_text(&r.device_id, 80)
                && valid_text(&r.name, 160)
                && valid_text(&r.deployed_code.name, 120)
                && valid_text(&r.deployed_code.version, 80)
                && r.port > 0
                && r.capabilities.len() <= 32
                && r.capabilities.iter().all(|c| valid_text(c, 80)) =>
        {
            r
        }
        _ => {
            return HttpResponse::BadRequest().json(json!({"error":"Invalid registration fields"}));
        }
    };
    let host_id = host.id;
    let result = web::block(move || {
        let mut conn = data.db_pool.get().map_err(|_| Error::Unavailable)?;
        let metadata = serde_json::to_value(&registration).expect("registration");
        iot_enrollment::submit(
            &mut conn,
            host_id,
            &registration.device_id,
            &hash,
            &metadata,
            reading.as_ref(),
            now(),
        )
    })
    .await;
    match result {
        Ok(Ok(result)) if result.status == Status::Provisional => HttpResponse::Accepted()
            .insert_header(("Retry-After", "10800"))
            .json(result),
        Ok(Ok(result)) => HttpResponse::Created().json(result),
        Ok(Err(e)) => failure(e),
        Err(_) => HttpResponse::InternalServerError().finish(),
    }
}
pub async fn get_devices(req: HttpRequest, data: web::Data<AppState>) -> HttpResponse {
    if let Err(r) = viewer(&req, false).await {
        return r;
    }
    let host = match known_host(&req).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let id = host.id;
    match web::block(move || {
        let mut conn = data.db_pool.get().map_err(|e| e.to_string())?;
        iot_metrics::devices(&mut conn, id).map_err(|e| e.to_string())
    })
    .await
    {
        Ok(Ok(devices)) => HttpResponse::Ok().json(json!({"devices":devices})),
        _ => HttpResponse::InternalServerError().finish(),
    }
}
#[derive(Deserialize)]
pub struct EnrollmentQuery {
    before_id: Option<i32>,
}
pub async fn get_enrollments(
    req: HttpRequest,
    query: web::Query<EnrollmentQuery>,
    data: web::Data<AppState>,
) -> HttpResponse {
    if let Err(r) = viewer(&req, true).await {
        return r;
    }
    let host = match known_host(&req).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let id = host.id;
    let before = query.before_id.unwrap_or(i32::MAX);
    match web::block(move || {
        let mut conn = data.db_pool.get().map_err(|_| Error::Unavailable)?;
        iot_enrollment::list(&mut conn, id, before)
    })
    .await
    {
        Ok(Ok(rows)) => {
            let next = if rows.len() == 50 {
                rows.last().map(|e| e.id)
            } else {
                None
            };
            HttpResponse::Ok().json(json!({"enrollments":rows,"next_before_id":next}))
        }
        Ok(Err(e)) => failure(e),
        Err(_) => HttpResponse::InternalServerError().finish(),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    action: Action,
    replaces: Option<i32>,
}
pub async fn decide(
    req: HttpRequest,
    id: web::Path<i32>,
    body: web::Json<Decision>,
    data: web::Data<AppState>,
) -> HttpResponse {
    let auth = match viewer(&req, true).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    // Non-simple header cannot be sent by cross-origin forms. No CORS grants are
    // configured for these routes; browsers must preflight cross-origin requests.
    if req
        .headers()
        .get("X-IoT-Admin")
        .and_then(|h| h.to_str().ok())
        != Some("1")
    {
        return HttpResponse::Forbidden().json(json!({"error":"Missing admin request header"}));
    }
    let host = match known_host(&req).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let host_id = host.id;
    let body = body.into_inner();
    let id = id.into_inner();
    match web::block(move || {
        let mut conn = data.db_pool.get().map_err(|_| Error::Unavailable)?;
        iot_enrollment::decide(
            &mut conn,
            host_id,
            id,
            auth.user_id,
            body.action,
            body.replaces,
            now(),
        )
    })
    .await
    {
        Ok(Ok(())) => HttpResponse::Ok().json(json!({"ok":true})),
        Ok(Err(e)) => failure(e),
        Err(_) => HttpResponse::InternalServerError().finish(),
    }
}
#[derive(Deserialize)]
pub struct MetricsQuery {
    limit: Option<u16>,
    before_id: Option<i64>,
    since: Option<i64>,
    until: Option<i64>,
    before_observed_at: Option<i64>,
}

pub async fn get_metrics(
    req: HttpRequest,
    device_id: web::Path<String>,
    query: web::Query<MetricsQuery>,
    data: web::Data<AppState>,
) -> HttpResponse {
    if let Err(response) = viewer(&req, false).await {
        return response;
    }
    let host = match known_host(&req).await {
        Ok(host) => host,
        Err(response) => return response,
    };
    let limit = query.limit.unwrap_or(100);
    let before_id = query.before_id.unwrap_or(i64::MAX);
    if !valid_text(&device_id, 80) || !(1..=500).contains(&limit) || before_id <= 0 {
        return HttpResponse::BadRequest().json(
            json!({"error": "Expected valid device ID, limit 1–500 and positive before_id"}),
        );
    }
    let window = match (query.since, query.until, query.before_observed_at, query.before_id) {
        (None, None, None, _) => None,
        (Some(since), Some(until), None, None) if since <= until && until < i64::MAX => {
            Some((since..=until, (until + 1, 0)))
        }
        (Some(since), Some(until), Some(observed_at), Some(id))
            if (since..=until).contains(&observed_at) =>
        {
            Some((since..=observed_at, (observed_at, id)))
        }
        _ => return HttpResponse::BadRequest().json(json!({
            "error": "Provide since and until as inclusive Unix seconds, and pair before_observed_at with before_id for a window cursor."
        })),
    };
    let bounded = window.is_some();
    let host_id = host.id;
    let device_id = device_id.into_inner();
    let lookup_id = device_id.clone();
    let pool = data.db_pool.clone();
    let result = web::block(move || -> Result<_, String> {
        let mut conn = pool.get().map_err(|e| e.to_string())?;
        let fetch_limit = i64::from(limit) + 1;
        let mut records = match window {
            Some((bounds, before)) => {
                iot_metrics::metrics_in_window(&mut conn, host_id, &lookup_id, bounds, before, fetch_limit)
            }
            None => iot_metrics::metrics(&mut conn, host_id, &lookup_id, before_id, fetch_limit),
        }
        .map_err(|e| e.to_string())?;

        let has_more = records.len() > usize::from(limit);
        records.truncate(usize::from(limit));
        let next = records
            .last()
            .filter(|_| has_more)
            .map(|row| (row.observed_at_unix, row.id));
        let metrics = records
            .into_iter()
            .map(|row| {
                let reading: Value =
                    serde_json::from_str(&row.reading_json).map_err(|e| e.to_string())?;
                Ok(json!({"id": row.id, "received_at_unix": row.received_at_unix, "reading": reading}))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok((metrics, next))
    })
    .await;
    match result {
        Ok(Ok((metrics, next))) => {
            let mut response = json!({
                "device_id": device_id,
                "metrics": metrics,
                "next_before_id": next.map(|(_, id)| id),
            });
            if bounded {
                response["next_before_observed_at"] =
                    json!(next.map(|(observed_at, _)| observed_at));
            }
            HttpResponse::Ok().json(response)
        }
        error => {
            log::error!("IoT metric lookup failed: {:?}", error);
            HttpResponse::InternalServerError().json(json!({"error": "Unable to load metrics"}))
        }
    }
}

pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .app_data(web::JsonConfig::default().limit(16 * 1024))
        .service(register(
            "iot_sensor",
            Method::POST,
            path.as_str(),
            "",
            post_iot,
            MemberRole::Public,
        ))
        .service(register(
            "iot_devices",
            Method::GET,
            path.as_str(),
            "/devices",
            get_devices,
            MemberRole::Public,
        ))
        .service(register(
            "iot_device_metrics",
            Method::GET,
            path.as_str(),
            "/devices/{device_id}/metrics",
            get_metrics,
            MemberRole::Public,
        ))
        .service(register(
            "iot_enrollments",
            Method::GET,
            path.as_str(),
            "/enrollments",
            get_enrollments,
            MemberRole::Public,
        ))
        .service(register(
            "iot_enrollment_decide",
            Method::POST,
            path.as_str(),
            "/enrollments/{id}",
            decide,
            MemberRole::Public,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::middleware::host::{HostContext, HostInfo};
    use actix_session::{Session, SessionMiddleware, storage::CookieSessionStore};
    use actix_web::{App, HttpMessage, cookie::Key, http::StatusCode, test};
    use diesel::{
        connection::SimpleConnection,
        r2d2::{ConnectionManager, Pool},
    };
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    async fn test_session(session: Session, id: web::Path<i32>) -> HttpResponse {
        session.insert("user_id", id.into_inner()).unwrap();
        HttpResponse::Ok().finish()
    }
    #[actix_web::test]
    async fn iot_http_enrollment_and_host_admin_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::<diesel::SqliteConnection>::new(
                dir.path().join("test.db").to_str().unwrap(),
            ))
            .unwrap();
        {
            let mut conn = pool.get().unwrap();
            conn.batch_execute(
                "CREATE TABLE hosts(id INTEGER PRIMARY KEY);INSERT INTO hosts VALUES(1),(2);",
            )
            .unwrap();
            for sql in [
                include_str!("../../migrations/2026-10-09-000000_iot_metrics/up.sql"),
                include_str!("../../migrations/2026-10-09-000001_iot_devices/up.sql"),
                include_str!("../../migrations/2026-10-09-000002_temperature_metrics/up.sql"),
                include_str!("../../migrations/2026-10-28-000000_iot_enrollment/up.sql"),
            ] {
                conn.batch_execute(sql).unwrap();
            }
            // Match the columns selected by the actual AuthContext extractor.
            conn.batch_execute("CREATE TABLE users(id INTEGER PRIMARY KEY, username TEXT NOT NULL, email TEXT NOT NULL DEFAULT '', password_hash TEXT NOT NULL DEFAULT '', created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, profile_picture TEXT, user_details TEXT NOT NULL DEFAULT '{}', is_active BOOL NOT NULL DEFAULT 1); CREATE TABLE roles(id INTEGER PRIMARY KEY,name TEXT); CREATE TABLE memberships(id INTEGER PRIMARY KEY,user_id INTEGER,host_id INTEGER,role_id INTEGER,active BOOL); INSERT INTO roles VALUES(1,'admin'),(2,'member'); INSERT INTO users(id,username) VALUES(1,'admin'),(2,'other-admin'),(3,'member'),(4,'stranger'); INSERT INTO memberships VALUES(1,1,1,1,1),(2,2,2,1,1),(3,3,1,2,1);").unwrap();
        }
        let data = web::Data::new(AppState {
            db_pool: pool,
            settings: crate::settings::Settings::default(),
            hb: Arc::new(handlebars::Handlebars::new()),
            rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        });
        let app = test::init_service(
            App::new()
                .app_data(data.clone())
                .wrap(SessionMiddleware::new(
                    CookieSessionStore::default(),
                    Key::generate(),
                ))
                .wrap_fn(|req, srv| {
                    use actix_web::dev::Service;
                    req.extensions_mut().insert(HostContext(Rc::new(HostInfo {
                        id: 1,
                        slug: "workshop".into(),
                        host_name: "workshop.test".into(),
                        display_name: "Workshop".into(),
                        base_url: "https://workshop.test".into(),
                    })));
                    srv.call(req)
                })
                .route("/session/{id}", web::get().to(test_session))
                .service(web::scope("/iot").service(scope(&RoutePath::new(&["/iot"])))),
        )
        .await;
        let payload = json!({"device_id":"a","name":"Workshop","ip_address":"192.168.1.2","port":80,"deployed_code":{"name":"test","version":"1"},"capabilities":["meshcore"],"reading":{"schema":"meshcore","schema_version":1,"report_id":"r1","boot_id":"boot","observed_at_unix":1,"window_start_ms":0,"window_end_ms":1,"window_duration_ms":1,"data":{"message_count":2}}});
        let response = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/iot")
                .set_json(&payload)
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let token = format!("Bearer {}", "a".repeat(64));
        let response = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/iot")
                .insert_header(("Authorization", token.clone()))
                .set_json(&payload)
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body["retry_after_seconds"], 10800);
        assert_eq!(body["report_id"], "r1");
        // Device credentials do not authorize browser reads.
        assert_eq!(
            test::call_service(
                &app,
                test::TestRequest::get()
                    .uri("/iot/devices")
                    .insert_header(("Authorization", token.clone()))
                    .to_request()
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        let mut cookies = Vec::new();
        for user in 1..=4 {
            let r = test::call_service(
                &app,
                test::TestRequest::get()
                    .uri(&format!("/session/{user}"))
                    .to_request(),
            )
            .await;
            cookies.push(r.response().cookies().next().unwrap().into_owned());
        }
        for (idx, expected) in [
            (0, StatusCode::OK),
            (1, StatusCode::FORBIDDEN),
            (2, StatusCode::FORBIDDEN),
            (3, StatusCode::FORBIDDEN),
        ] {
            let r = test::call_service(
                &app,
                test::TestRequest::get()
                    .uri("/iot/enrollments")
                    .cookie(cookies[idx].clone())
                    .to_request(),
            )
            .await;
            assert_eq!(r.status(), expected, "user {}", idx + 1);
        }
        let r = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/iot/enrollments/1")
                .cookie(cookies[0].clone())
                .set_json(json!({"action":"approve"}))
                .to_request(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/iot/enrollments/1")
                .cookie(cookies[1].clone())
                .insert_header(("X-IoT-Admin", "1"))
                .set_json(json!({"action":"approve"}))
                .to_request(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/iot/enrollments/1")
                .cookie(cookies[0].clone())
                .insert_header(("X-IoT-Admin", "1"))
                .set_json(json!({"action":"approve"}))
                .to_request(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK);
        let r = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/iot/devices/a/metrics")
                .cookie(cookies[2].clone())
                .to_request(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = test::read_body_json(r).await;
        assert_eq!(body["metrics"][0]["reading"], payload["reading"]);
        let r = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/iot/devices/a/metrics")
                .cookie(cookies[1].clone())
                .to_request(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        // Use out-of-order arrivals, equal timestamps, and rows outside the window.
        {
            let mut conn = data.db_pool.get().unwrap();
            for (report, observed_at) in [
                ("upper", 30),
                ("tie-a", 20),
                ("lower", 10),
                ("tie-b", 20),
                ("future", 31),
            ] {
                let mut reading: Reading =
                    serde_json::from_value(payload["reading"].clone()).unwrap();
                reading.report_id = report.to_owned();
                reading.observed_at_unix = observed_at;
                iot_metrics::save(&mut conn, 1, "a", &reading, 60).unwrap();
                iot_metrics::save(&mut conn, 1, "other", &reading, 60).unwrap();
                iot_metrics::save(&mut conn, 2, "a", &reading, 60).unwrap();
            }
        }
        let mut cursor = String::new();
        for reports in [["upper", "tie-b"], ["tie-a", "lower"]] {
            let request = test::TestRequest::get()
                .uri(&format!(
                    "/iot/devices/a/metrics?since=10&until=30&limit=2{cursor}"
                ))
                .cookie(cookies[2].clone())
                .to_request();
            let response = test::call_service(&app, request).await;
            assert_eq!(response.status(), StatusCode::OK);
            let page: Value = test::read_body_json(response).await;
            let rows = page["metrics"].as_array().unwrap();
            assert_eq!(rows.len(), reports.len());
            for (row, report) in rows.iter().zip(reports) {
                assert_eq!(row["reading"]["report_id"], report);
            }
            if cursor.is_empty() {
                assert_eq!(page["next_before_observed_at"], 20);
                assert_eq!(page["next_before_id"], rows[1]["id"]);
                cursor = format!(
                    "&before_observed_at={}&before_id={}",
                    page["next_before_observed_at"], page["next_before_id"]
                );
            } else {
                assert!(page["next_before_id"].is_null());
                assert!(page["next_before_observed_at"].is_null());
            }
        }
        let response = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/iot/devices/a/metrics?since=10&until=30&before_id=5")
                .cookie(cookies[2].clone())
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let mut oversized = payload.clone();
        oversized["reading"]["data"] = json!({"text":"x".repeat(17*1024)});
        let r = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/iot")
                .insert_header(("Authorization", token))
                .set_json(&oversized)
                .to_request(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
}
