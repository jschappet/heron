use actix_web::middleware::NormalizePath;
//use actix_web::web::Payload;
use actix_web::{App, HttpServer, middleware as mw, web};
//use actix_web::{App, Error, FromRequest, HttpRequest, HttpResponse, HttpServer, Responder, get, middleware as mw, post, web};
use actix_session::{SessionMiddleware, storage::CookieSessionStore};
use actix_web::cookie::{ Key, SameSite};

mod dev_sites;

use dotenvy;
//mod offers;
mod types;
//mod send_email;
mod build_info;
mod services;
mod schema;
mod registration;
//mod mailing_list;
mod settings;
mod models;
mod routes;
mod errors;
mod test_support;
// mod extract_host; //rewriting to middleware
mod middleware;

//use weekly_answers::{insert_weekly_answers, get_answers_by_question, NewWeeklyAnswer};

//use diesel::r2d2::{self, ConnectionManager};
use handlebars::Handlebars;
use crate::domains::draft_domain::DraftDomain;
use crate::domains::ledger_domain::LedgerDomain;
use crate::domains::member_domain::MemberDomain;

//use registration::{create_registration, update_registration_user_id, get_registrations, NewRegistration, RegisterQuery};
mod mailmerge;
mod app_state;
use crate::db::run_migrations;
use crate::middleware::host::HostMiddleware;
//use crate::models::users::{self};
use crate::app_state::AppState;
use crate::services::contribute_events::ContributionDomain;
use crate::services::hosts::HostDomain;


use crate::settings::Settings;
mod domains;
use crate::domains::weekly_reflection_domain::WeeklyReflectionDomain;

use actix_identity::{IdentityMiddleware};


mod db;


use env_logger::Env;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
mod validator;


fn check_smtp_login(smtp: &crate::settings::SmtpConfig) -> std::io::Result<()> {
    use lettre::{SmtpTransport, transport::smtp::authentication::Credentials};

    if smtp.server.trim().is_empty() || smtp.port == 0
        || smtp.username.trim().is_empty() || smtp.password.is_empty()
    {
        return Err(std::io::Error::other("SMTP connection settings are incomplete"));
    }
    let transport = SmtpTransport::relay(&smtp.server)
        .map_err(|_| std::io::Error::other("Invalid SMTP relay configuration"))?
        .port(smtp.port)
        .timeout(Some(std::time::Duration::from_secs(5)))
        .credentials(Credentials::new(smtp.username.clone(), smtp.password.clone()))
        .build();
    match transport.test_connection() {
        Ok(true) => {
            println!("SMTP authentication and NOOP succeeded. No mail was sent.");
            Ok(())
        }
        _ => Err(std::io::Error::other("SMTP connection, authentication, or NOOP failed")),
    }
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {

    dotenvy::dotenv().ok();



    let settings = Settings::new()
        .expect("Config failed to load");

    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-smtp")) {
        return check_smtp_login(&settings.smtp);
    }


// 2️⃣ Print route registry after scopes are built
// {
//     let api = routes::api_scope("/api");

//     let r = routes().lock().unwrap();
//     println!("Registered routes at startup:");
//     for route in r.iter() {
//         println!(
//             "{} {} -> {} (auth={:?}) [{}:{}]",
//             route.method, route.url(), route.key, route.roles, "",""
//         );
//     }
// }
    
    env_logger::Builder::from_env(Env::default().default_filter_or(settings.debug.clone())).init();
    log::info!("Starting server...");

    log::debug!("Settings: {:?}", settings.clone());
    log::info!("Build Info: {} {}", build_info::BUILD_DATE, build_info::BUILD_TIME);
    let bind_address = settings.clone().get_bind();

    let database_url = settings.database.url.clone();
    
    let pool = crate::db::create_pool(&database_url)
        .expect("Failed to configure SQLite connection pool.");

    {
        let mut conn = pool.get().expect("Failed to get DB connection");
        run_migrations(&mut conn).expect("Failed to run migrations");
    }

    let mut handlebars = Handlebars::new();
        handlebars
        .register_template_file("pending_registrations", "./templates/pending_registrations.hbs")
        .expect("Could not register template");


    let app_state = AppState {
        db_pool: pool.clone(),
        hb: Arc::new(handlebars),
        settings: settings.clone(),
        rate_limiter: Arc::new(Mutex::new(HashMap::new())),
    };

    let session_key = settings.web_config.cookie_key.clone();
        
    let contribution_domain = ContributionDomain::new(pool.clone());
    let host_domain = HostDomain::new(pool.clone());

    let weekly_reflection_domain = WeeklyReflectionDomain::new(pool.clone());
    let ledger_domain = LedgerDomain::new(pool.clone());
    let member_domain = MemberDomain::new(pool.clone());
    let draft_domain = DraftDomain::new(pool.clone());


    //let admin_middleware = AdminMiddleware::new();
    // {
    //     let r = routes().lock().unwrap();
    //     println!("Registered routes at startup:");
    //     for route in r.iter() {
    //     println!(
    //         "{} {} -> {} (auth={:?}) [{}:{}]",
    //         route.method, route.url(), route.key, route.roles, "",""
    //     );
    // }
    // }



    let dev_sites = settings.active_dev_sites();

    HttpServer::new(move || {

        let key = Key::from(session_key.as_bytes());
        // Build cookie separately

        let session_middleware = SessionMiddleware::builder(
            CookieSessionStore::default(),
            key,
        )
        .cookie_name(settings.web_config.cookie_name.clone()) // name of the cookie
        .cookie_secure(!cfg!(debug_assertions)) // HTTP only for local debug builds
        .cookie_http_only(true)
        .cookie_same_site(SameSite::Lax)
        //.cookie_max_age(Duration::days(30)) // <-- 30-day session
        .build();
                


        let mut app = App::new()
            .wrap(HostMiddleware::new(app_state.db_pool.clone(), dev_sites.clone()))
            .app_data(web::Data::new(ledger_domain.clone()))
            .app_data(web::Data::new(draft_domain.clone()))
            .app_data(web::Data::new(member_domain.clone()))
            .app_data(web::Data::new(contribution_domain.clone())) // inject domain
            .app_data(web::Data::new(host_domain.clone())) // inject domain
            .app_data(web::Data::new(weekly_reflection_domain.clone()))
            

            .wrap(mw::Logger::default())
            .wrap(session_middleware)
            .wrap(NormalizePath::trim())
            .wrap(IdentityMiddleware::default())
            .app_data(web::Data::new(app_state.clone()))
            //.app_data(web::Data::new(app_state.db_pool.clone()))
            
            .service(routes::api_scope("/api"))
            
            //.wrap(admin_middleware)
            //.service(routes::admin_scope())
            //.configure(routes::authentication::config)
            
            ;   
 
        // Protected routes with Basic Auth
        app = app.service(
            web::scope("/api")

            //.configure(mailing_list::config)
            .configure(registration::config)
            .configure(mailmerge::config)

        );

        // Conditionally include static files in development

        if cfg!(debug_assertions) {
            app = app.service(dev_sites::shared_assets(std::path::Path::new("./webroot")));
            for site in &dev_sites {
                app = app.service(dev_sites::static_files(
                    site.root.clone(), Some(site.hostname.clone()),
                ));
            }
            // Preserve the existing localhost/webroot workflow.
            app = app.service(dev_sites::static_files("./webroot".into(), None));
        }
        app
    })
    .bind(bind_address)?
    .run()
    .await
}
