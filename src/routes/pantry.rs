use crate::{
    app_state::AppState,
    domains::pantry_domain::PantryDomain,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::pantry::PantryCommand,
    routes::{RoutePath, register},
    types::{MemberRole, method::Method},
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpResponse, Scope, web};
fn authorize(auth: &AuthContext, host: i32) -> Result<(), AppError> {
    require_role_for_host(auth, host, &[MemberRole::Member, MemberRole::Admin])?;
    if host <= 0 {
        return Err(AppError::BadRequest("Unknown site.".into()));
    }
    Ok(())
}
async fn read(
    auth: AuthContext,
    host: HostContext,
    data: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
    authorize(&auth, host.0.id)?;
    let site = host.0.id;
    let result = web::block(move || PantryDomain::new(data.db_pool.clone()).read(site))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(result))
}
async fn execute(
    auth: AuthContext,
    host: HostContext,
    data: web::Data<AppState>,
    input: web::Json<PantryCommand>,
) -> Result<HttpResponse, AppError> {
    authorize(&auth, host.0.id)?;
    let site = host.0.id;
    web::block(move || {
        PantryDomain::new(data.db_pool.clone()).execute(site, auth.user_id, input.into_inner())
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))??;
    Ok(HttpResponse::Ok().json(serde_json::json!({"saved": true})))
}
pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register(
            "pantry_read",
            Method::GET,
            path.as_str(),
            "",
            read,
            MemberRole::Member,
        ))
        .service(register(
            "pantry_execute",
            Method::POST,
            path.as_str(),
            "commands",
            execute,
            MemberRole::Member,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validator::MembershipContext;
    #[test]
    fn pantry_requires_membership_on_the_resolved_host() {
        let mut auth = AuthContext {
            user_id: 1,
            memberships: vec![],
        };
        assert!(authorize(&auth, 1).is_err());
        auth.memberships.push(MembershipContext {
            host_id: 2,
            role: MemberRole::Admin,
        });
        assert!(authorize(&auth, 1).is_err());
        auth.memberships.push(MembershipContext {
            host_id: 1,
            role: MemberRole::Member,
        });
        assert!(authorize(&auth, 1).is_ok());
    }
}
