use actix_session::{SessionMiddleware, storage::CookieSessionStore};
use actix_web::{App, cookie::Key, http::StatusCode, test, web};
use heron::routes::{RoutePath, authentication, member};

#[actix_web::test]
async fn password_recovery_does_not_shadow_existing_auth_routes() {
    let app = test::init_service(
        App::new()
            .wrap(SessionMiddleware::new(
                CookieSessionStore::default(),
                Key::generate(),
            ))
            .service(
                web::scope("/api/auth")
                    .service(authentication::scope(&RoutePath::new(&["/api", "auth"]))),
            ),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/auth/logout")
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    for path in [
        "/api/auth/login",
        "/api/auth/register",
        "/api/auth/password-reset/request",
        "/api/auth/password-reset/complete",
    ] {
        let response =
            test::call_service(&app, test::TestRequest::post().uri(path).to_request()).await;
        // Dependencies are deliberately absent: extraction may fail, dispatch must succeed.
        assert_ne!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{path} was shadowed"
        );
        assert_ne!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{path} lost its POST handler"
        );
    }
}

#[actix_web::test]
async fn ledger_summary_does_not_shadow_existing_member_routes() {
    let app = test::init_service(App::new().service(
        web::scope("/api/member").service(member::scope(&RoutePath::new(&["/api", "member"]))),
    ))
    .await;
    for path in [
        "/api/member/content",
        "/api/member/flows",
        "/api/member/ledger-summary",
    ] {
        let response =
            test::call_service(&app, test::TestRequest::get().uri(path).to_request()).await;
        assert_ne!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{path} was shadowed"
        );
        assert_ne!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{path} lost its GET handler"
        );
    }
}

#[actix_web::test]
async fn invitation_and_visibility_post_routes_are_not_shadowed_by_get_resources() {
    use heron::routes::{experiment_invitations,experiment_viewer};
    let app=test::init_service(App::new()
        .service(web::scope("/api/experiment-invitations").service(experiment_invitations::scope(&RoutePath::new(&["/api","experiment-invitations"]))))
        .service(web::scope("/api/experiments").service(experiment_viewer::scope(&RoutePath::new(&["/api","experiments"]))))).await;
    for path in [
        "/api/experiment-invitations/experiment/ef54c86c-753e-46c5-911e-98a1f66f4b5b",
        "/api/experiments/ef54c86c-753e-46c5-911e-98a1f66f4b5b/visibility",
    ] {
        for method in [actix_web::http::Method::GET,actix_web::http::Method::POST] {
            let response=test::call_service(&app,test::TestRequest::default().method(method.clone()).uri(path).to_request()).await;
            // Missing authentication/data may fail extraction; routing must reach the handler.
            assert_ne!(response.status(),StatusCode::METHOD_NOT_ALLOWED,"{method} {path} was shadowed");
            assert_ne!(response.status(),StatusCode::NOT_FOUND,"{method} {path} was not registered");
        }
    }
}
