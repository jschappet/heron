//! Explicit public snapshots, with crawler-readable preview metadata at the shared URL.
use super::{RoutePath, register};
use crate::types::method::Method;
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::{
        draft_revisions,
        drafts::{Draft, get_draft},
        users,
    },
    services::ledger_service::LedgerService,
    types::{DocType, JsonField, MemberRole},
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpRequest, HttpResponse, Scope, web};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Integer, Text},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
const DEFAULT_PHOTO: &str = "/api/shares/default-photo.jpg";

pub(crate) fn experiment_feedback_counts(
    conn: &mut SqliteConnection,
    host: i32,
    owner: i32,
) -> QueryResult<std::collections::BTreeMap<String, i64>> {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = Text)]
        document_id: String,
        #[diesel(sql_type = BigInt)]
        count: i64,
    }
    let counts = diesel::sql_query(
        "WITH owned_experiments AS (
            SELECT dd.document_id, d.host_id, d.submitted_by
            FROM draft_documents dd JOIN drafts d ON d.id=dd.current_draft_id
            WHERE d.host_id=? AND d.submitted_by=? AND d.doc_type='experiment' AND d.status!='deleted'
        ), experiment_shares AS (
            SELECT e.document_id, s.id AS share_id FROM owned_experiments e
            JOIN member_shares s ON s.document_id=e.document_id AND s.host_id=e.host_id
                AND s.owner_id=e.submitted_by AND s.document_type='experiment'
            UNION
            SELECT e.document_id, s.id AS share_id FROM owned_experiments e
            JOIN entity_relationships r ON r.from_entity=e.document_id AND r.host_id=e.host_id
                AND r.relationship_type='has_invitation'
            JOIN member_shares s ON s.document_id=r.to_entity AND s.host_id=e.host_id
                AND s.owner_id=e.submitted_by AND s.document_type='invitation'
            WHERE EXISTS (
                SELECT 1 FROM entity_relationships i
                JOIN entities g ON g.id=i.to_entity AND g.host_id=i.host_id
                WHERE i.from_entity=s.document_id AND i.host_id=e.host_id
                    AND i.relationship_type='invites_into' AND g.entity_type='role_group'
                    AND json_extract(g.details,'$.role')='feedback'
                    AND json_extract(g.details,'$.experiment_id')=e.document_id
            )
        )
        SELECT s.document_id, COUNT(*) AS count FROM experiment_shares s
        JOIN member_share_responses r ON r.share_id=s.share_id AND r.kind='feedback'
        GROUP BY s.document_id",
    )
    .bind::<Integer, _>(host)
    .bind::<Integer, _>(owner)
    .load::<Count>(conn)?;
    Ok(counts.into_iter().map(|row| (row.document_id, row.count)).collect())
}

pub(crate) fn absolute(base: &str, path: &str) -> Result<String, AppError> {
    let base = reqwest::Url::parse(base)
        .map_err(|_| AppError::Internal("Site base URL is not configured".into()))?;
    let url = base
        .join(path)
        .map_err(|_| AppError::BadRequest("Use a valid photo URL".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(AppError::BadRequest(
            "Use an HTTP or HTTPS photo URL without credentials".into(),
        ));
    }
    Ok(url.to_string())
}
pub(crate) fn photo(base: &str, image: Option<&str>) -> Result<String, AppError> {
    absolute(
        base,
        image
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(DEFAULT_PHOTO)
            .trim(),
    )
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
pub(crate) fn preview_html(
    title: &str,
    description: &str,
    image: &str,
    url: &str,
    target: &str,
) -> String {
    let target_script = serde_json::to_string(target)
        .unwrap()
        .replace('<', "\\u003c");
    let (title, description, image, url, target) = (
        escape(title),
        escape(description),
        escape(image),
        escape(url),
        escape(target),
    );
    format!(
        r#"<!doctype html><html lang="en" prefix="og: https://ogp.me/ns#"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} · Regenerate Skagit</title><meta name="description" content="{description}"><meta name="robots" content="noindex,follow"><meta name="referrer" content="no-referrer"><link rel="canonical" href="{url}"><meta property="og:type" content="website"><meta property="og:site_name" content="Regenerate Skagit"><meta property="og:title" content="{title}"><meta property="og:description" content="{description}"><meta property="og:image" content="{image}"><meta property="og:image:alt" content="Photo accompanying {title}"><meta property="og:url" content="{url}"><meta name="twitter:card" content="summary_large_image"><meta name="twitter:title" content="{title}"><meta name="twitter:description" content="{description}"><meta name="twitter:image" content="{image}"></head><body style="font:18px/1.6 system-ui;max-width:700px;margin:50px auto;padding:20px"><img src="{image}" alt="Photo accompanying {title}" style="width:100%;max-height:360px;object-fit:cover"><h1>{title}</h1><p>{description}</p><a href="{target}">Open this invitation or experiment</a><script>location.replace({target_script}+location.hash);</script></body></html>"#
    )
}
fn metadata_response(html: String) -> HttpResponse {
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .insert_header(("Cache-Control", "public, max-age=60"))
        .insert_header(("X-Content-Type-Options", "nosniff"))
        .body(html)
}
pub(crate) fn invitation_preview(
    title: &str,
    description: &str,
    image: &str,
    base: &str,
    id: &str,
) -> Result<HttpResponse, AppError> {
    let url = absolute(base, &format!("/api/invitations/{id}/share"))?;
    Ok(metadata_response(preview_html(
        title,
        description,
        image,
        &url,
        &format!("/invitations/?id={id}"),
    )))
}
#[derive(QueryableByName, Serialize)]
struct Share {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Integer)]
    host_id: i32,
    #[diesel(sql_type=Integer)]
    owner_id: i32,
    #[diesel(sql_type=Text)]
    document_id: String,
    #[diesel(sql_type=Text)]
    document_type: String,
    #[diesel(sql_type=Text)]
    title: String,
    #[diesel(sql_type=Text)]
    description: String,
    #[diesel(sql_type=Text)]
    image: String,
    #[diesel(sql_type=Text)]
    body: String,
    #[diesel(sql_type=Text)]
    author: String,
    #[diesel(sql_type=Bool)]
    active: bool,
}
fn lookup(conn: &mut SqliteConnection, id: &str, host: i32) -> Result<Share, AppError> {
    Uuid::parse_str(id).map_err(|_| AppError::NotFound("Share not found".into()))?;
    Ok(
        diesel::sql_query("SELECT * FROM member_shares WHERE id=? AND host_id=? AND active=1")
            .bind::<Text, _>(id)
            .bind::<Integer, _>(host)
            .get_result(conn)?,
    )
}
#[derive(Deserialize)]
pub(crate) struct Create {
    pub(crate) document_id: Uuid,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) image: Option<String>,
    pub(crate) body: String,
}
fn owned(conn: &mut SqliteConnection, id: &str, host: i32, user: i32) -> Result<Draft, AppError> {
    let head = draft_revisions::document_head(conn, id)?;
    let draft = get_draft(conn, head)?;
    if draft.host_id != host
        || draft.submitted_by != user
        || draft.status == "deleted"
        || !matches!(draft.doc_type, DocType::Invitation | DocType::Experiment)
    {
        return Err(AppError::NotFound("Shareable document not found".into()));
    }
    Ok(draft)
}
fn record(
    conn: &mut SqliteConnection,
    share: &Share,
    user: i32,
    action: &str,
) -> Result<(), AppError> {
    let actor = LedgerService::get_user_entity_id(conn, share.host_id, user)?;
    let now = chrono::Utc::now().naive_utc();
    let event = crate::models::flow_events::NewFlowEvent {
        id: Uuid::new_v4().to_string(),
        timestamp: now,
        recorded_at: now,
        from_entity: actor.clone(),
        to_entity: share.document_id.clone(),
        host_id: share.host_id,
        resource_type: action.into(),
        quantity_value: 1.,
        quantity_unit: "count".into(),
        notes: None,
        details: JsonField(json!({"share_id":share.id})),
        created_by: actor,
    };
    diesel::insert_into(crate::schema::flow_events::table)
        .values(event)
        .execute(conn)?;
    Ok(())
}
pub(crate) async fn create(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    input: web::Json<Create>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let title = input.title.trim();
    let description = input
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty()
        || title.chars().count() > 180
        || description.chars().count() < 20
        || description.chars().count() > 300
        || input.body.len() > 100_000
    {
        return Err(AppError::BadRequest("Add a title (up to 180 characters) and a description of 20–300 characters. Keep shared text under 100 KB.".into()));
    }
    let image = photo(&host.0.base_url, input.image.as_deref())?;
    let mut conn = data.db_conn()?;
    let share=conn.immediate_transaction::<_,AppError,_>(|conn|{
  let document=input.document_id.to_string();let draft=owned(conn,&document,host.0.id,auth.user_id)?;
  let user=users::get_user(conn,auth.user_id)?;
  let author=user.user_details.0.get("display_name").and_then(|v|v.as_str()).unwrap_or("A Regenerate Skagit member");
  let author=if draft.doc_type==DocType::Experiment && draft.author.as_deref()==Some("Anonymous") {"Anonymous"} else {author};
  let id=Uuid::new_v4().to_string();let kind=if draft.doc_type==DocType::Invitation{"invitation"}else{"experiment"};
  // An owner explicitly submits only the title, description, image, and public text shown in the preview.
  // No draft details, notebook, step drafts, recipient data, or ledger metadata is serialized.
  diesel::sql_query("INSERT INTO member_shares(id,host_id,owner_id,document_id,document_type,title,description,image,body,author) VALUES (?,?,?,?,?,?,?,?,?,?) ON CONFLICT(host_id,owner_id,document_id) DO UPDATE SET title=excluded.title,description=excluded.description,image=excluded.image,body=excluded.body,author=excluded.author,active=1")
   .bind::<Text,_>(&id).bind::<Integer,_>(host.0.id).bind::<Integer,_>(auth.user_id).bind::<Text,_>(&document).bind::<Text,_>(kind).bind::<Text,_>(title).bind::<Text,_>(&description).bind::<Text,_>(&image).bind::<Text,_>(&input.body).bind::<Text,_>(author).execute(conn)?;
  let share=diesel::sql_query("SELECT * FROM member_shares WHERE host_id=? AND owner_id=? AND document_id=?").bind::<Integer,_>(host.0.id).bind::<Integer,_>(auth.user_id).bind::<Text,_>(&document).get_result::<Share>(conn)?;
  record(conn,&share,auth.user_id,"document_shared")?;Ok(share)
 })?;
    Ok(HttpResponse::Ok().json(json!({"id":share.id,"url":absolute(&host.0.base_url,&format!("/api/shares/{}/preview",share.id))?})))
}
#[derive(QueryableByName, Serialize)]
struct Follower {
    #[diesel(sql_type=Text)]
    name: String,
}
#[derive(QueryableByName, Serialize)]
struct ShareResponse {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    kind: String,
    #[diesel(sql_type=Text)]
    body: String,
    #[diesel(sql_type=Text)]
    name: String,
    #[diesel(sql_type=Text)]
    created_at: String,
}
#[derive(Deserialize)]
pub(crate) struct Respond {
    pub(crate) id: Uuid,
    pub(crate) kind: String,
    pub(crate) body: String,
    #[serde(default)]
    pub(crate) name: String,
}
// A public response is a visitor's report, not a verified outcome or membership.
// Text stays in the owner's inbox; it is never added to public share metadata.
pub(crate) async fn respond(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    req: HttpRequest,
    input: web::Json<Respond>,
) -> Result<HttpResponse, AppError> {
    let body = input.body.trim();
    let name = input.name.trim();
    if !matches!(input.kind.as_str(), "feedback" | "story" | "outcome")
        || body.is_empty()
        || body.chars().count() > 10000
        || name.chars().count() > 120
    {
        return Err(AppError::BadRequest("Choose feedback, story, or outcome and add up to 10,000 characters. Names can be up to 120 characters.".into()));
    }
    let mut conn = data.db_conn()?;
    let share = lookup(&mut conn, &id, host.0.id)?;
    let invitation_group=if share.document_type=="invitation"{crate::models::role_groups::invitation_group(&mut conn,&share.document_id,host.0.id)?}else{None};
    if share.document_type != "experiment" && !invitation_group.as_ref().is_some_and(|g|g.active&&g.role=="feedback") {
        return Err(AppError::BadRequest(
            "Responses are available on shared experiments.".into(),
        ));
    }
    let response_id = input.id.to_string();
    // Only identical retries succeed: a response ID cannot overwrite another report.
    let existing = diesel::sql_query(
        "SELECT id,kind,body,name,created_at FROM member_share_responses WHERE id=? AND share_id=?",
    )
    .bind::<Text, _>(&response_id)
    .bind::<Text, _>(&share.id)
    .get_result::<ShareResponse>(&mut conn)
    .optional()?;
    if let Some(existing) = existing {
        if existing.kind != input.kind || existing.body != body || existing.name != name {
            return Err(AppError::BadRequest(
                "This response was already sent. Start a new response to send different text."
                    .into(),
            ));
        }
        return Ok(HttpResponse::Ok().json(json!({"received":true})));
    }
    let key = format!(
        "share-response:{}:{}",
        host.0.id,
        req.peer_addr()
            .map(|a| a.ip().to_string())
            .unwrap_or_default()
    );
    {
        let mut limits = data
            .rate_limiter
            .lock()
            .map_err(|_| AppError::Internal("Please try again".into()))?;
        if limits
            .get(&key)
            .is_some_and(|at| at.elapsed().as_secs() < 15)
        {
            return Ok(HttpResponse::TooManyRequests().json(
                json!({"message":"Please wait a few seconds before sending another response."}),
            ));
        }
        limits.retain(|key, at| !key.starts_with("share-response:") || at.elapsed().as_secs() < 60);
        limits.insert(key, std::time::Instant::now());
    }
    conn.immediate_transaction::<_,AppError,_>(|conn|{
        // Recheck revocation while holding the write lock.
        lookup(conn,&id,host.0.id)?;
        if let Some(group)=invitation_group.as_ref(){
            super::experiment_viewer::experiment(conn,&group.experiment_id,host.0.id)?;
            let head=draft_revisions::document_head(conn,&share.document_id)?;
            let document=get_draft(conn,head)?;
            if document.status=="deleted"||document.host_id!=host.0.id||document.submitted_by!=share.owner_id{return Err(AppError::NotFound("Invitation not available".into()));}
        }
        let added = diesel::sql_query("INSERT INTO member_share_responses(id,share_id,kind,body,name) VALUES (?,?,?,?,?) ON CONFLICT(id) DO NOTHING")
            .bind::<Text,_>(&response_id).bind::<Text,_>(&share.id).bind::<Text,_>(&input.kind).bind::<Text,_>(body).bind::<Text,_>(name).execute(conn)?;
        if added == 0 {return Err(AppError::BadRequest("Please try sending a new response.".into()));}
        if let Some(group)=invitation_group.as_ref(){
            let actor=format!("anonymous-invitation-responses-{}",host.0.id);
            diesel::sql_query("INSERT INTO entities(id,name,entity_type,host_id,created_by,canonical_entity_id) VALUES(?,?,'private_actor',?,'system',?) ON CONFLICT(id) DO NOTHING")
                .bind::<Text,_>(&actor).bind::<Text,_>(format!("Anonymous invitation responses {}",host.0.id)).bind::<Integer,_>(host.0.id).bind::<Text,_>(&actor).execute(conn)?;
            crate::models::role_groups::event(conn,&actor,&group.id,host.0.id,"invitation_feedback_received",json!({"response_id":response_id,"share_id":share.id,"kind":input.kind}))?;
        }
        Ok(())
    })?;
    Ok(HttpResponse::Created().json(json!({"received":true})))
}
pub(crate) async fn current(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    owned(&mut conn, &id, host.0.id, auth.user_id)?;
    let share = diesel::sql_query(
        "SELECT * FROM member_shares WHERE host_id=? AND owner_id=? AND document_id=?",
    )
    .bind::<Integer, _>(host.0.id)
    .bind::<Integer, _>(auth.user_id)
    .bind::<Text, _>(&*id)
    .get_result::<Share>(&mut conn)
    .optional()?;
    let responses = if let Some(share) = share.as_ref() {
        diesel::sql_query("SELECT id,kind,body,name,created_at FROM member_share_responses WHERE share_id=? ORDER BY created_at DESC,id DESC")
            .bind::<Text,_>(&share.id).load::<ShareResponse>(&mut conn)?
    } else {
        Vec::new()
    };
    let followers = if let Some(share) = share.as_ref() {
        diesel::sql_query("SELECT COALESCE(json_extract(u.user_details,'$.display_name'),'A Regenerate Skagit member') AS name FROM member_share_follows f JOIN users u ON u.id=f.user_id WHERE f.share_id=? ORDER BY f.created_at")
         .bind::<Text,_>(&share.id).load::<Follower>(&mut conn)?
    } else {
        Vec::new()
    };
    Ok(HttpResponse::Ok().insert_header(("Cache-Control","no-store")).json(share.map(|share|json!({"responses":responses,"followers":followers,"id":share.id,"active":share.active,"title":share.title,"description":share.description,"image":share.image,"body":share.body,"url":absolute(&host.0.base_url,&format!("/api/shares/{}/preview",share.id)).ok()}))))
}
pub(crate) async fn view(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: Option<AuthContext>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let share = lookup(&mut conn, &id, host.0.id)?;
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type=diesel::sql_types::BigInt)]
        count: i64,
    }
    let following = if let Some(auth) = auth.as_ref() {
        diesel::sql_query(
            "SELECT COUNT(*) AS count FROM member_share_follows WHERE share_id=? AND user_id=?",
        )
        .bind::<Text, _>(&share.id)
        .bind::<Integer, _>(auth.user_id)
        .get_result::<Count>(&mut conn)?
        .count
            > 0
    } else {
        false
    };
    let viewer_available = if share.document_type == "experiment" {
        diesel::sql_query("SELECT COUNT(*) AS count FROM experiment_view_sections WHERE experiment_id=?")
            .bind::<Text,_>(&share.document_id).get_result::<Count>(&mut conn)?.count > 0
    } else { false };
    Ok(HttpResponse::Ok().insert_header(("Cache-Control","no-store")).json(json!({"id":share.id,"title":share.title,"description":share.description,"image":share.image,"body":share.body,"author":share.author,"viewer_url":if viewer_available{Some(format!("/view/?id={}",share.document_id))}else{None},"kind":share.document_type,"is_owner":auth.is_some_and(|a|a.user_id==share.owner_id),"following_requested":following,"url":absolute(&host.0.base_url,&format!("/api/shares/{}/preview",share.id))?})))
}
pub(crate) async fn preview(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let share = lookup(&mut conn, &id, host.0.id)?;
    let url = absolute(
        &host.0.base_url,
        &format!("/api/shares/{}/preview", share.id),
    )?;
    Ok(metadata_response(preview_html(
        &share.title,
        &share.description,
        &share.image,
        &url,
        &if share.document_type=="invitation"{format!("/invitations/?share={}",share.id)}else{format!("/shares/?id={}", share.id)},
    )))
}
pub(crate) async fn revoke(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let share = lookup(&mut conn, &id, host.0.id)?;
    if share.owner_id != auth.user_id {
        return Err(AppError::Unauthorized);
    }
    conn.immediate_transaction::<_, AppError, _>(|conn| {
        diesel::sql_query("UPDATE member_shares SET active=0 WHERE id=?")
            .bind::<Text, _>(&share.id)
            .execute(conn)?;
        record(conn, &share, auth.user_id, "document_share_revoked")
    })?;
    Ok(HttpResponse::Ok().finish())
}
pub(crate) async fn follow(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    conn.immediate_transaction::<_,AppError,_>(|conn|{let share=lookup(conn,&id,host.0.id)?;
 if share.owner_id==auth.user_id{return Err(AppError::BadRequest("This is your own share".into()));}
 let added=diesel::sql_query("INSERT INTO member_share_follows(share_id,user_id) VALUES (?,?) ON CONFLICT DO NOTHING").bind::<Text,_>(&share.id).bind::<Integer,_>(auth.user_id).execute(conn)?;
 if added>0{record(conn,&share,auth.user_id,"document_follow_requested")?;}Ok(())})?;
    Ok(HttpResponse::Ok().json(json!({"following_requested":true})))
}
async fn default_photo() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("image/jpeg")
        .insert_header(("Cache-Control", "public, max-age=86400"))
        .body(include_bytes!("../../assets/share-default.jpg").as_slice())
}
pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register(
            "share_default_photo",
            Method::GET,
            path.as_str(),
            "default-photo.jpg",
            default_photo,
            MemberRole::Public,
        ))
        .service(register(
            "share_create",
            Method::POST,
            path.as_str(),
            "create",
            create,
            MemberRole::Member,
        ))
        .service(register(
            "share_current",
            Method::GET,
            path.as_str(),
            "document/{id}",
            current,
            MemberRole::Member,
        ))
        .service(register(
            "share_view",
            Method::GET,
            path.as_str(),
            "{id}",
            view,
            MemberRole::Public,
        ))
        .service(register(
            "share_preview",
            Method::GET,
            path.as_str(),
            "{id}/preview",
            preview,
            MemberRole::Public,
        ))
        .service(register(
            "share_revoke",
            Method::POST,
            path.as_str(),
            "{id}/revoke",
            revoke,
            MemberRole::Member,
        ))
        .service(register(
            "share_respond",
            Method::POST,
            path.as_str(),
            "{id}/responses",
            respond,
            MemberRole::Public,
        ))
        .service(register(
            "share_follow",
            Method::POST,
            path.as_str(),
            "{id}/follow",
            follow,
            MemberRole::Public,
        ))
}
