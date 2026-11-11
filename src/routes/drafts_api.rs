use crate::app_state::AppState;
use crate::domains::draft_domain::{self, DraftDomain};
use crate::domains::ledger_domain::LedgerDomain;
use crate::errors::app_error::AppError;
use crate::errors::auth_error::AuthError;
use crate::middleware::host::{HostContext};
use crate::models::drafts::*;
use crate::types::{DocType, DraftStatus, FrontendSchema, JsonField, MemberRole, load_frontend_schema};
use crate::validator::{AuthContext, require_role_for_host};
use actix_web::{HttpRequest, HttpResponse, Scope, web};
use crate::models::draft_revisions;
use diesel::Connection;

use crate::routes::{register, RoutePath};
use crate::types::method::Method;

use serde::Deserialize;

use once_cell::sync::Lazy;
use std::sync::Arc;

static FRONTEND_SCHEMA: Lazy<Arc<FrontendSchema>> = Lazy::new(|| {
    let schema = load_frontend_schema("./doc_schema.json");
    match schema {
        Ok(good) => Arc::new(crate::types::with_workspace_defaults(good)),
        Err(e) => {
            log::error!("Schema load failed: {:?}", e);
            Arc::new(crate::types::with_workspace_defaults(FrontendSchema::default()))
        }
    }
});

fn contributor(auth: &AuthContext, host_id: i32) -> Result<(), AuthError> {
    require_role_for_host(auth, host_id, &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin])
}

fn review_access(auth: &AuthContext, host_id: i32) -> Result<(), AuthError> {
    require_role_for_host(auth, host_id, &[MemberRole::Reviewer, MemberRole::Admin])
}

// New journey documents default to owner-only until explicit scope sharing lands.
fn private_journey_type(kind: DocType) -> bool {
    matches!(kind, DocType::Interest | DocType::BrainDump | DocType::Invitation |
        DocType::Participation | DocType::MeetingPlan | DocType::ExperimentStart |
        DocType::Exploration | DocType::Action | DocType::Reflection | DocType::Story | DocType::Submission)
}

fn check_draft(draft: &Draft, auth: &AuthContext, host_id: i32, editing: bool) -> Result<(), AppError> {
    contributor(auth, host_id)?;
    if draft.host_id != host_id || draft.status == "deleted" {
        return Err(AppError::NotFound("Content not found".into()));
    }
    if private_journey_type(draft.doc_type) && draft.submitted_by != auth.user_id {
        return Err(AppError::NotFound("Content not found".into()));
    }
    let privileged = review_access(auth, host_id).is_ok();
    if draft.submitted_by != auth.user_id && !privileged {
        return Err(AuthError::Forbidden("This content belongs to another contributor").into());
    }
    if editing && !privileged && !matches!(draft.status.as_str(), "draft" | "changes_requested") {
        return Err(AuthError::Forbidden("Only drafts and changes requested can be edited").into());
    }
    Ok(())
}

fn checked_draft(conn: &mut diesel::SqliteConnection, id: i32, auth: &AuthContext, host_id: i32, editing: bool) -> Result<Draft, AppError> {
    let draft = get_draft(conn, id)?;
    check_draft(&draft, auth, host_id, editing)?;
    Ok(draft)
}

// Private experiment workspaces live in details, never in publishable metadata.
fn visible_draft(mut draft: Draft, user_id: i32) -> Draft {
    if draft.doc_type == DocType::Experiment && draft.submitted_by != user_id {
        draft.details = None;
    }
    draft
}

const JOURNEY_FIELDS: &[&str] = &[
    "journey_version", "experiment_id", "experiment_status", "code_name",
    "story_exploration", "story_happened", "story_takeaway", "location", "latitude", "longitude",
    "question", "links",
];

fn is_journey(meta: &Option<JsonField>) -> bool {
    meta.as_ref().and_then(|m| m.0.get("journey_version")).is_some()
}

fn preserve_notebook(payload: &mut NewDraft, draft: &Draft, user_id: i32) {
    if draft.doc_type == DocType::Experiment && draft.submitted_by != user_id {
        payload.details = draft.details.clone();
    }
}

fn prepare_journey(payload: &mut NewDraft, existing: Option<&Draft>) -> Result<(), AppError> {
    if payload.doc_type != "experiment" { return Ok(()); }
    // Reviewers may edit the public story, but cannot replace the owner's notebook.
    if let Some(draft) = existing {
        if is_journey(&draft.meta) && !is_journey(&payload.meta) {
            return Err(AppError::BadRequest("Use the experiment journey editor for this story".into()));
        }
    }
    if !is_journey(&payload.meta) { return Ok(()); }
    let meta = payload.meta.as_mut().and_then(|m| m.0.as_object_mut())
        .ok_or_else(|| AppError::BadRequest("Invalid experiment metadata".into()))?;
    meta.retain(|key, _| JOURNEY_FIELDS.contains(&key.as_str()));
    meta.insert("journey_version".into(), json!(1));
    let exploration = meta.get("story_exploration").and_then(Value::as_str).unwrap_or("").to_owned();
    meta.insert("question".into(), json!(exploration));
    // Story fields are plain text in both preview and publication.
    fn plain(text: &str) -> String {
        text.chars().flat_map(|c| match c {
            '&' => "&amp;".chars().collect::<Vec<_>>(),
            '<' => "&lt;".chars().collect(), '>' => "&gt;".chars().collect(),
            '{' => "&#123;".chars().collect(), '}' => "&#125;".chars().collect(),
            '\\' | '*' | '_' | '[' | ']' | '#' | '`' | '!' | '-' | '+' | '.' => vec!['\\', c],
            _ => vec![c],
        }).collect()
    }
    payload.body_md = [("What I set out to explore", "story_exploration"),
        ("What happened", "story_happened"), ("What I’m taking away", "story_takeaway")]
        .iter().map(|(heading, key)| format!("## {}\n\n{}", heading,
            plain(meta.get(*key).and_then(Value::as_str).unwrap_or(""))))
        .collect::<Vec<_>>().join("\n\n");
    payload.description = Some(exploration);
    Ok(())
}

// Workflow and ownership fields are always server controlled.
fn clean_payload(new: &mut NewDraft, owner: i32, host_id: i32, status: &str) -> Result<(), AppError> {
    let kind: DocType = serde_json::from_value(serde_json::json!(new.doc_type))
        .map_err(|_| AppError::BadRequest("Unknown content type".into()))?;
    if !FRONTEND_SCHEMA.types.contains_key(&kind) {
        return Err(AppError::BadRequest("Content type is not configured".into()));
    }
    crate::models::draft_graph::validate_links(new.meta.as_ref()).map_err(AppError::BadRequest)?;
    new.submitted_by = Some(owner);
    new.host_id = host_id;
    new.status = Some(status.into());
    new.submitted_at = None;
    new.reviewed_by = None;
    new.reviewed_at = None;
    new.review_notes = None;
    Ok(())
}

// The display byline is separate from submitted_by (ownership). Only a site
// administrator may override it; metadata must not shadow it during export.
fn set_author(payload: &mut NewDraft, auth: &AuthContext, host_id: i32,
    existing: Option<&str>, default_name: &str) {
    let admin = require_role_for_host(auth, host_id, &[MemberRole::Admin]).is_ok();
    let author = if admin {
        payload.author.as_deref().filter(|s| !s.trim().is_empty())
            .or(existing).unwrap_or(default_name).to_owned()
    } else {
        existing.unwrap_or(default_name).to_owned()
    };
    payload.author = Some(author);
    if let Some(JsonField(serde_json::Value::Object(meta))) = payload.meta.as_mut() {
        meta.remove("author");
    }
}

fn author_name(conn: &mut diesel::SqliteConnection, user_id: i32) -> Result<String, AppError> {
    let user = crate::models::users::get_user(conn, user_id)?;
    Ok(user.user_details.0.get("display_name").and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty()).unwrap_or(&user.username).to_owned())
}

async fn get_doc_schema(auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    contributor(&auth, host.0.id)?;
    Ok(HttpResponse::Ok().json(&*FRONTEND_SCHEMA))
}

#[derive(Deserialize)]
pub struct CreateDraft {
    #[serde(flatten)]
    pub draft: NewDraft,
    pub document_id: Option<uuid::Uuid>,
}

pub async fn create_draft_api(
    new: web::Json<CreateDraft>, auth_context: AuthContext, host: HostContext,
    domain: web::Data<DraftDomain>, data: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
    contributor(&auth_context, host.0.id)?;
    let request = new.into_inner();
    let document_id = request.document_id;
    let mut new = request.draft;
    clean_payload(&mut new, auth_context.user_id, host.0.id, "draft")?;
    let name = {
        let mut conn = data.db_conn()?;
        author_name(&mut conn, auth_context.user_id)?
    };
    set_author(&mut new, &auth_context, host.0.id, None, &name);
    prepare_journey(&mut new, None)?;
    let saved = domain.create_draft_with_id(&new, document_id)?;
    let mut conn = data.db_conn()?;
    revision_response(&mut conn, saved, auth_context.user_id)
}

use serde::Deserializer;
use serde::de::IntoDeserializer;

fn empty_string_as_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    match opt {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => Ok(Some(T::deserialize(s.into_deserializer())?)),
    }
}

#[derive(Deserialize, Debug)]
#[allow(non_snake_case)]
pub struct DraftQuery {
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub status: Option<DraftStatus>,
    pub docType: Option<String>,
    pub author: Option<String>,
    pub tag: Option<String>,
    pub dateFrom: Option<String>,
    pub dateTo: Option<String>,
    #[serde(default)]
    pub host_id: i32,
    #[serde(default)]
    pub mine: bool,
}

use serde::Serialize;

#[derive(Serialize)]
pub struct DraftsMeta {
    pub total: usize,
    pub tags: Vec<String>,
    pub doc_types: Vec<&'static str>,
    pub statuses: Vec<String>,
}

#[derive(Serialize)]
pub struct DraftsResponse<T> {
    pub meta: DraftsMeta,
    pub drafts: Vec<T>,
}

//#[get("")]
pub async fn get_drafts_api(
    data: web::Data<AppState>,
    admin_context: AuthContext,
    host: HostContext,
    //req: HttpRequest,
    query: web::Query<DraftQuery>,
) -> Result<HttpResponse, AuthError> {
    log::debug!("Draft Query: {:?}", query);

    let mut conn = data.db_pool.get().unwrap();
    let host_id = host.0.id;
    contributor(&admin_context, host_id)?;
    let mut query = query.0;
    query.host_id = host_id;

    log::debug!("Draft Query: {:?}", query);

    // Check if the user has Admin or Reviewer role for this host
    let is_privileged = admin_context.memberships.iter().any(|m| {
        m.host_id == host_id && matches!(m.role, MemberRole::Admin | MemberRole::Reviewer)
    });

    // Only filter by user if not privileged
    let user_filter = if is_privileged && !query.mine {
        None
    } else {
        Some(admin_context.user_id)
    };

    let tag = query.tag.as_deref().map(normalize_tag).filter(|tag| !tag.is_empty());
    let mut filter = DraftFilter::from(query);
    filter.submitted_by = user_filter;

    let drafts = get_drafts_filtered(&mut conn, filter)
        .map_err(|_| AuthError::Forbidden("Failed to retrieve drafts"))?;

    let drafts = drafts.into_iter().filter(|d| !private_journey_type(d.doc_type) || d.submitted_by == admin_context.user_id).collect::<Vec<_>>();
    let tags = drafts.iter().flat_map(Draft::tag_names).collect::<std::collections::BTreeSet<_>>();
    let drafts = drafts.into_iter().filter(|draft| tag.as_ref().is_none_or(|tag| draft.tag_names().contains(tag))).collect::<Vec<_>>();
    let meta = DraftsMeta {
        tags: tags.into_iter().collect(),
        total: drafts.len(),
        doc_types: DocType::list(),
        statuses: drafts
            .iter()
            .map(|d| d.status.to_string())
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect(),
    };

    let revisions = draft_revisions::current_metadata_for_host(&mut conn,host_id)
        .map_err(|_|AuthError::Internal("Unable to load document identities".into()))?
        .into_iter().map(|r|(r.draft_id,r)).collect::<std::collections::HashMap<_,_>>();
    let drafts = drafts.into_iter().map(|d| {
        let revision=revisions.get(&d.id).ok_or_else(||AuthError::Internal("Missing document identity".into()))?;
        revision_payload(d,revision,admin_context.user_id).map_err(|_|AuthError::Internal("Unable to serialize document".into()))
    }).collect::<Result<Vec<_>,AuthError>>()?;
    let response = DraftsResponse { meta, drafts };

    Ok(HttpResponse::Ok().json(response))
}

// Get single draft
//#[get("/{id}")]
pub async fn get_draft_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let draft = checked_draft(&mut conn, *id, &auth, host.0.id, false)?;
    revision_response(&mut conn, draft, auth.user_id)
}

pub async fn update_draft_api(data: web::Data<AppState>, id: web::Path<i32>, auth_context: AuthContext,
    updated: web::Json<NewDraft>, host: HostContext, request: HttpRequest) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let mut updated = updated.into_inner();
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = checked_draft(conn, *id, &auth_context, host.0.id, true)?;
        // Historical numeric IDs cannot overwrite a newer revision. Modern clients
        // also send If-Match with the revision UUID returned by GET.
        check_revision(conn, &draft, *id, request.headers().get("If-Match").map(|h| h.to_str()).transpose()
            .map_err(|_| AppError::BadRequest("Invalid If-Match header".into()))?)?;
        clean_payload(&mut updated, draft.submitted_by, host.0.id, &draft.status)?;
        updated.submitted_at = draft.submitted_at;
        updated.reviewed_by = draft.reviewed_by;
        updated.reviewed_at = draft.reviewed_at;
        updated.review_notes = draft.review_notes.clone();
        if matches!(draft.status.as_str(), "submitted" | "approved" | "deployed" | "rejected") {
            updated.status=Some("draft".into());
            updated.submitted_at=None; updated.reviewed_by=None;
            updated.reviewed_at=None; updated.review_notes=None;
        }
        let existing = draft.author.as_deref().filter(|s| !s.trim().is_empty());
        let name = if existing.is_none() { author_name(conn, draft.submitted_by)? } else { String::new() };
        set_author(&mut updated, &auth_context, host.0.id, existing, &name);
        if updated.doc_type != draft.doc_type.value() {
            return Err(AppError::BadRequest("Content type cannot be changed".into()));
        }
        preserve_notebook(&mut updated, &draft, auth_context.user_id);
        let inherited_tags = (updated.tags.is_none() && updated.meta.as_ref().and_then(|meta| meta.0.get("tags")).is_none())
            .then(|| draft.explicit_tags());
        prepare_journey(&mut updated, Some(&draft))?;
        updated.store_tags(inherited_tags);
        Ok(draft_revisions::append(conn, draft.id, &updated, auth_context.user_id, "edit")?)
    })?;
    revision_response(&mut conn, saved, auth_context.user_id)
}

// History is owner-only, including when a reviewer can read the current story.
fn history_owner(draft: &Draft, auth: &AuthContext) -> Result<(), AppError> {
    if draft.submitted_by != auth.user_id {
        return Err(AuthError::Forbidden("Draft history belongs to its creator").into());
    }
    Ok(())
}

fn check_revision(conn: &mut diesel::SqliteConnection, draft: &Draft, requested_id: i32, expected: Option<&str>) -> Result<(), AppError> {
    let revision = draft_revisions::metadata(conn, draft.id)?;
    if requested_id != draft.id || expected.map_or(false, |s| s != format!("\"{}\"", revision.revision_id)) {
        return Err(AppError::Conflict(format!("Draft changed; current revision is {}", revision.revision_id)));
    }
    Ok(())
}

fn revision_payload(draft: Draft, revision: &draft_revisions::Revision, user: i32) -> Result<Value,AppError> {
    let tag_names = draft.tag_names();
    let explicit_tags = draft.explicit_tags();
    let mut body=serde_json::to_value(visible_draft(draft,user)).map_err(|e|AppError::Internal(e.to_string()))?;
    if let Some(meta) = body["meta"].as_object_mut() { meta.remove("private_explicit_tags"); }
    // Keep the writable tags field explicit for clients that round-trip it.
    body["tags"] = Value::String(json!(explicit_tags).to_string());
    body["tag_names"] = json!(tag_names);
    body["explicit_tags"] = json!(explicit_tags);
    body["revision"]=serde_json::to_value(revision).map_err(|e|AppError::Internal(e.to_string()))?;
    Ok(body)
}

pub async fn get_document_api(data:web::Data<AppState>,document:web::Path<uuid::Uuid>,auth:AuthContext,host:HostContext) -> Result<HttpResponse,AppError> {
    contributor(&auth,host.0.id)?;
    let mut conn=data.db_conn()?;
    let id=draft_revisions::document_head(&mut conn,&document.to_string())?;
    let draft=checked_draft(&mut conn,id,&auth,host.0.id,false)?;
    revision_response(&mut conn,draft,auth.user_id)
}

fn revision_response(conn: &mut diesel::SqliteConnection, draft: Draft, user: i32) -> Result<HttpResponse, AppError> {
    let revision = draft_revisions::metadata(conn, draft.id)?;
    let body=revision_payload(draft,&revision,user)?;
    Ok(HttpResponse::Ok().insert_header(("ETag",format!("\"{}\"",revision.revision_id))).json(body))
}

pub async fn get_history_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let draft = checked_draft(&mut conn,*id,&auth,host.0.id,false)?;
    history_owner(&draft,&auth)?;
    Ok(HttpResponse::Ok().json(draft_revisions::history(&mut conn,draft.id)?))
}

pub async fn get_revision_api(data: web::Data<AppState>, path: web::Path<(i32,String)>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    use diesel::prelude::*;
    let mut conn = data.db_conn()?;
    let draft = checked_draft(&mut conn,path.0,&auth,host.0.id,false)?;
    history_owner(&draft,&auth)?;
    let target = draft_revisions::history(&mut conn,draft.id)?.into_iter().find(|r|r.revision_id==path.1)
        .ok_or_else(||AppError::NotFound("Revision not found".into()))?;
    let saved = crate::schema::drafts::table.find(target.draft_id).first(&mut conn)?;
    revision_response(&mut conn,saved,auth.user_id)
}

#[derive(Deserialize)]
pub struct RestoreRevision {
    pub revision_id: String,
    pub expected_revision_id: String,
}

pub async fn restore_revision_api(data: web::Data<AppState>, id: web::Path<i32>, payload: web::Json<RestoreRevision>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_,AppError,_>(|conn| {
        let current = checked_draft(conn,*id,&auth,host.0.id,true)?;
        history_owner(&current,&auth)?;
        if !matches!(current.status.as_str(),"draft" | "changes_requested") {
            return Err(AppError::BadRequest("Only editable drafts can be restored".into()));
        }
        check_revision(conn,&current,current.id,Some(&format!("\"{}\"",payload.expected_revision_id)))?;
        Ok(draft_revisions::restore(conn,current.id,&payload.revision_id,auth.user_id)?)
    })?;
    revision_response(&mut conn,saved,auth.user_id)
}

pub async fn get_graph_api(data: web::Data<AppState>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    contributor(&auth,host.0.id)?;
    let mut conn=data.db_conn()?;
    let mut graph=crate::models::draft_graph::owner_graph(&mut conn,auth.user_id,host.0.id)?;
    crate::routes::invitations::attach_original_links(&mut conn,auth.user_id,host.0.id,&mut graph.references)?;
    Ok(HttpResponse::Ok().insert_header(("Cache-Control","private, no-store")).json(graph))
}

pub async fn record_work_api(data:web::Data<AppState>,id:web::Path<i32>,input:web::Json<crate::models::draft_work::RecordWork>,auth:AuthContext,host:HostContext) -> Result<HttpResponse,AppError> {
    contributor(&auth,host.0.id)?;
    let mut conn=data.db_conn()?;
    Ok(HttpResponse::Ok().json(crate::models::draft_work::record(&mut conn,*id,auth.user_id,host.0.id,&input)?))
}
pub async fn get_work_api(data:web::Data<AppState>,id:web::Path<i32>,auth:AuthContext,host:HostContext) -> Result<HttpResponse,AppError> {
    contributor(&auth,host.0.id)?;
    let mut conn=data.db_conn()?;
    Ok(HttpResponse::Ok().json(crate::models::draft_work::list(&mut conn,*id,auth.user_id,host.0.id)?))
}
pub async fn get_work_md_api(data:web::Data<AppState>,id:web::Path<i32>,auth:AuthContext,host:HostContext) -> Result<HttpResponse,AppError> {
    contributor(&auth,host.0.id)?;
    let mut conn=data.db_conn()?;
    Ok(HttpResponse::Ok().content_type("text/markdown").body(crate::models::draft_work::markdown(&mut conn,*id,auth.user_id,host.0.id)?))
}

// Bulk soft deletion used by the admin content page.
pub async fn delete_draft_api(
    data: web::Data<AppState>,
    ids: web::Json<BulkIds>,
    auth_context: AuthContext,
    host: HostContext,
) -> Result<HttpResponse, AuthError> {
    require_role_for_host(&auth_context, host.0.id, &[MemberRole::Admin])?;
    let mut conn = data.db_pool.get().map_err(|e| AuthError::Internal(e.to_string()))?;
    let deleted = delete_drafts_by(&mut conn, &ids.ids, host.0.id, Some(auth_context.user_id))
        .map_err(|e| AuthError::Internal(e.to_string()))?;
    Ok(HttpResponse::Ok().json(json!({ "deleted": deleted })))
}

// Preserve the existing single-draft endpoint with the same soft-delete behavior.
pub async fn delete_single_draft_api(
    data: web::Data<AppState>,
    id: web::Path<i32>,
    auth_context: AuthContext,
    host: HostContext,
) -> Result<HttpResponse, AuthError> {
    require_role_for_host(&auth_context, host.0.id, &[MemberRole::Admin])?;
    let mut conn = data.db_pool.get().map_err(|e| AuthError::Internal(e.to_string()))?;
    match delete_drafts_by(&mut conn, &[id.into_inner()], host.0.id, Some(auth_context.user_id))
        .map_err(|e| AuthError::Internal(e.to_string()))? {
        0 => Ok(HttpResponse::NotFound().finish()),
        _ => Ok(HttpResponse::Ok().finish()),
    }
}

// Submit draft
//#[post("/{id}/submit")]
fn validate_submission(draft: &Draft) -> Result<(), AppError> {
    if draft.doc_type == DocType::Recipe && draft.tag_names().is_empty() {
        return Err(AppError::BadRequest("Tags are required before submission".into()));
    }
    if draft.doc_type == DocType::Experiment && is_journey(&draft.meta) {
        let meta = &draft.meta.as_ref().unwrap().0;
        for key in ["story_exploration", "story_happened", "story_takeaway", "location"] {
            if meta[key].as_str().unwrap_or("").trim().is_empty() {
                return Err(AppError::BadRequest(format!("{} is required before submission", key)));
            }
        }
        for (key, limit) in [("latitude", 90.0), ("longitude", 180.0)] {
            if !meta[key].as_f64().map_or(false, |v| v.is_finite() && v.abs() <= limit) {
                return Err(AppError::BadRequest("Choose a public map location before submission".into()));
            }
        }
    }
    let schema = FRONTEND_SCHEMA.types.get(&draft.doc_type)
        .ok_or_else(|| AppError::BadRequest("Content type is not configured".into()))?;
    let columns = serde_json::to_value(draft).map_err(|e| AppError::Internal(e.to_string()))?;
    for field in schema.fields.iter().filter(|f| f.required == Some(true)) {
        let mut container = if field.storage.as_deref() == Some("meta") { &columns["meta"] } else { &columns };
        if let Some(path) = &field.path {
            for key in path.split('.').filter(|p| !p.is_empty()) { container = &container[key]; }
        }
        let value = &container[&field.key];
        if value.is_null() || value.as_str().map_or(false, |s| s.trim().is_empty()) || value.as_array().map_or(false, |a| a.is_empty()) {
            return Err(AppError::BadRequest(format!("{} is required before submission", field.label)));
        }
    }
    Ok(())
}

pub async fn submit_draft_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = checked_draft(conn, *id, &auth, host.0.id, true)?;
        if !matches!(draft.status.as_str(), "draft" | "changes_requested") {
            return Err(AppError::BadRequest("Content is already submitted or approved".into()));
        }
        validate_submission(&draft)?;
        Ok(submit_draft_by(conn, *id, Some(auth.user_id))?)
    })?;
    revision_response(&mut conn, saved, auth.user_id)
}

pub async fn request_changes_api(data: web::Data<AppState>, id: web::Path<i32>, info: web::Json<(i32, String)>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    review_access(&auth, host.0.id)?;
    let mut conn = data.db_conn()?;
    checked_draft(&mut conn, *id, &auth, host.0.id, false)?;
    Ok(HttpResponse::Ok().json(visible_draft(request_changes(&mut conn, *id, auth.user_id, &info.1)?, auth.user_id)))
}

// curl 'https://dev.revillagesociety.org/api/drafts/4/approve' \
//   -X 'POST' \
//   -H 'accept: */*' \
//   -H 'accept-language: en-US,en;q=0.9' \
//   -H 'content-length: 0' \
//   -b 'revillage_session=tXa%2FcDO9U5fGpWh1vAdcUO0mWbDbHWWC5oUCQ%2F71KGg9Xi0K8hRi2wbW3PE%3D' \
//   -H 'origin: https://dev.revillagesociety.org' \
//   -H 'priority: u=1, i' \
//   -H 'referer: https://dev.revillagesociety.org/recipes/admin/' \
//   -H 'sec-ch-ua: "Google Chrome";v="143", "Chromium";v="143", "Not A(Brand";v="24"' \
//   -H 'sec-ch-ua-mobile: ?0' \
//   -H 'sec-ch-ua-platform: "macOS"' \
//   -H 'sec-fetch-dest: empty' \
//   -H 'sec-fetch-mode: cors' \
//   -H 'sec-fetch-site: same-origin' \
//   -H 'user-agent: Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36'

// Approve draft
//#[post("/{id}/approve")]
pub async fn approve_draft_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    review_access(&auth, host.0.id)?;
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = checked_draft(conn, *id, &auth, host.0.id, false)?;
        if draft.status != "submitted" { return Err(AppError::BadRequest("Content must be submitted first".into())); }
        Ok(approve_draft(conn, *id, auth.user_id)?)
    })?;
    revision_response(&mut conn, saved, auth.user_id)
}

// Approve draft
//#[post("/{id}/deploy")]
pub async fn deploy_draft_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    review_access(&auth, host.0.id)?;
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = checked_draft(conn, *id, &auth, host.0.id, false)?;
        if draft.status != "approved" { return Err(AppError::BadRequest("Content must be approved first".into())); }
        Ok(deploy_draft(conn, *id, auth.user_id)?)
    })?;
    revision_response(&mut conn, saved, auth.user_id)
}

fn opt_str(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("")
}

fn _get_value_from_map(key: &str, map: &serde_json::Map<String, Value>) -> String {
    if let Some(v) = map.get(key) {
        format!("{}: {}", key, v)
    } else {
        String::from(r#"key_error: "{} not found"", {}"#)
    }
}

fn format_frontmatter_value(key: &str, v: &serde_json::Value, _field_type: &str) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(format!(r#"{key}: "{}""#, s)),
        serde_json::Value::Number(n) => Some(format!(r#"{key}: {}"#, n)),
        serde_json::Value::Bool(b) => Some(format!(r#"{key}: {}"#, b)),
        serde_json::Value::Array(arr) => {
            let items = arr
                .iter()
                .filter_map(|x| x.as_str())
                .map(|s| format!(r#""{}""#, s))
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("{key}: [{items}]"))
        }
        _ => None,
    }
}

fn format_frontmatter_scalar(key: &str, v: &str) -> String {
    format!(r#"{key}: "{}""#, v)
}

use serde_json::{Value, json};
use serde_yaml;
use std::collections::BTreeMap;

fn generate_frontmatter(draft: &Draft) -> String {
    // Start with a BTreeMap to preserve order of top-level fields
    let mut root: BTreeMap<String, Value> = BTreeMap::new();
    let author = draft.author.clone().unwrap_or_default();

    // Top-level fields (columns)
    root.insert("title".to_string(), Value::String(draft.title.clone()));
    root.insert("author".to_string(), Value::String(author));
    root.insert(
        "doc_type".to_string(),
        Value::String(draft.doc_type.value().to_string()),
    );

    // Optional description
    if let Some(desc) = &draft.description {
        root.insert("description".to_string(), Value::String(desc.clone()));
    }

    root.insert("tags".into(), json!(draft.tag_names()));

    // Merge nested meta
    if let Some(meta) = &draft.meta {
        if let Value::Object(map) = &meta.0 {
            for (k, v) in map {
                if ["document_id", "revision_id", "previous_revision_id", "schema_version"].contains(&k.as_str()) { continue; }
                if k == "tags" || k == "details" || k.starts_with("private_") || k == "brain_dump" { continue; }
                if is_journey(&draft.meta) && !JOURNEY_FIELDS.contains(&k.as_str()) { continue; }

                root.insert(k.to_string(), v.clone());
            }
        }
    }

    // Serialize whole structure to YAML
    let yaml_body = serde_yaml::to_string(&root).expect("Failed to serialize YAML");

    // Wrap in frontmatter ---
    format!("---\n{}---\n\n", yaml_body)
}

//use serde_json::Value;

fn _generate_frontmatter_old(draft: &Draft) -> String {
    // Parse meta JSON if present
    let meta: Value = draft
        .meta
        .as_ref()
        .map(|m| m.0.clone())
        .unwrap_or(Value::Null);
    log::debug!("Meta: {:?}", meta);
    // Determine frontmatter layout and fields based on doc_type
    //let layout = draft.doc_type.value();

    // Base fields: title, description, author
    let mut fm_lines = vec![
        //format!(r#"title: "{}""#, draft.title),
        //format!(r#"description: "{}""#, opt_str(&draft.description)),
        //format!(r#"author: "{}""#, opt_str(&draft.author)),
    ];

    // Tags
    let tags_yaml = match &draft.tags {
        Some(tags_str) => {
            // Try to parse JSON array first
            if let Ok(arr) = serde_json::from_str::<Vec<String>>(tags_str) {
                arr.iter()
                    .map(|s| format!(r#""{}""#, s))
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                // Fallback: split by comma
                tags_str
                    .split(',')
                    .map(|s| format!(r#""{}""#, s.trim()))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        None => "".to_string(),
    };
    fm_lines.push(format!("tags: [{}]", tags_yaml));

    if let Some(doc_schema) = FRONTEND_SCHEMA.types.get(&draft.doc_type) {
        for field in &doc_schema.fields {
            // Skip non-displayed fields
            if field.display == Some(false) {
                continue;
            }

            // Skip markdown body field
            if field.field_type == "markdown" || field.key == "body_md" {
                continue;
            }

            match field.storage.as_deref() {
                Some("meta") => {
                    if let Value::Object(map) = &meta {
                        if let Some(v) = map.get(&field.key) {
                            if let Some(line) =
                                format_frontmatter_value(&field.key, v, &field.field_type)
                            {
                                fm_lines.push(line);
                            }
                        }
                    }
                }
                // Column or default storage: pull from draft
                _ => {
                    if let Some(v) = draft.get_field_value(&field.key) {
                        fm_lines.push(format_frontmatter_scalar(&field.key, &v));
                    }
                }
            }
        }
    } else {
        fm_lines.push(format!(r#"doc_type: "{:?} (no schema)""#, draft.doc_type));
    }

    // Layout
    //fm_lines.push(format!(r#"layout: "{}""#, layout));

    // Join lines into YAML frontmatter
    let frontmatter = format!("---\n{}\n---\n\n", fm_lines.join("\n"));
    frontmatter
}

//#[get("/{id}/md")]
pub async fn get_draft_md_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let draft = checked_draft(&mut conn, *id, &auth, host.0.id, false)?;
    let revision = draft_revisions::metadata(&mut conn,draft.id)?;
    let frontmatter = generate_frontmatter(&draft);
    let identity = format!("document_id: {}\nrevision_id: {}\nprevious_revision_id: {}\nschema_version: {}\n", revision.document_id,revision.revision_id, revision.previous_revision_id.as_deref().unwrap_or("null"),revision.schema_version);
    let frontmatter = frontmatter.replacen("---\n", &format!("---\n{identity}"),1);
    Ok(HttpResponse::Ok().content_type("text/markdown").body(format!("{}{}",frontmatter,draft.body_md)))
}
#[derive(Deserialize, Debug)]
pub struct BulkIds {
    pub ids: Vec<i32>,
}

//#[post("/bulk/approve")]
pub async fn bulk_approve(data: web::Data<AppState>, auth: AuthContext, ids: web::Json<BulkIds>, host: HostContext) -> Result<HttpResponse, AppError> {
    review_access(&auth, host.0.id)?;
    let mut conn = data.db_conn()?;
    conn.immediate_transaction::<_, AppError, _>(|conn| {
        for id in &ids.ids {
            let draft = checked_draft(conn, *id, &auth, host.0.id, false)?;
            if draft.status != "submitted" { return Err(AppError::BadRequest("Only submitted content can be approved".into())); }
        }
        approve_drafts(conn, &ids.ids, auth.user_id)?;
        Ok(())
    })?;
    Ok(HttpResponse::Ok().finish())
}


// Contributor routes bypass the legacy admin-only URL scope. Legacy URLs remain available.
async fn experiment_workspace_ready(auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    contributor(&auth, host.0.id)?;
    Ok(HttpResponse::Ok().json(json!({"version": 1})))
}

pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register("content_document", Method::GET, path.as_str(), "document/{document_id}", get_document_api, MemberRole::Member))
        .service(register("content_record_work", Method::POST, path.as_str(), "get/{id}/work", record_work_api, MemberRole::Member))
        .service(register("content_work", Method::GET, path.as_str(), "get/{id}/work", get_work_api, MemberRole::Member))
        .service(register("content_work_markdown", Method::GET, path.as_str(), "get/{id}/work.md", get_work_md_api, MemberRole::Member))
        .service(register("content_graph", Method::GET, path.as_str(), "graph", get_graph_api, MemberRole::Member))
        .service(register("content_restore", Method::POST, path.as_str(), "get/{id}/restore", restore_revision_api, MemberRole::Member))
        .service(register("content_history", Method::GET, path.as_str(), "get/{id}/history", get_history_api, MemberRole::Member))
        .service(register("content_revision", Method::GET, path.as_str(), "get/{id}/revisions/{revision_id}", get_revision_api, MemberRole::Member))
        .service(register("experiment_workspace_ready", Method::GET, path.as_str(), "experiment-workspace", experiment_workspace_ready, MemberRole::Member))
        .service(register("draft_create_public", Method::POST, path.as_str(), "new", create_draft_api, MemberRole::Member))
        .service(register("content_create", Method::POST, path.as_str(), "create", create_draft_api, MemberRole::Member))
        .service(register("content_list", Method::GET, path.as_str(), "list", get_drafts_api, MemberRole::Member))
        .service(register("content_schema", Method::GET, path.as_str(), "doc_schema", get_doc_schema, MemberRole::Member))
        .service(register("content_get", Method::GET, path.as_str(), "get/{id}", get_draft_api, MemberRole::Member))
        .service(register("content_update", Method::POST, path.as_str(), "update/{id}", update_draft_api, MemberRole::Member))
        .service(register("content_submit", Method::POST, path.as_str(), "{id}/submit", submit_draft_api, MemberRole::Member))
        .service(register("content_approve", Method::POST, path.as_str(), "{id}/approve", approve_draft_api, MemberRole::Reviewer))
}

pub fn admin_scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register(
            "delete_draft_api",
            Method::POST,
            path.as_str(),
            "bulk/delete",
            delete_draft_api,
            MemberRole::Admin,
        ))
        .service(register(
            "draft_bulk_approve",
            Method::POST,
            path.as_str(),
            "bulk/approve",
            bulk_approve,
            MemberRole::Admin,
        )) // Schema
        .service(register(
            "draft_update",
            Method::POST,
            path.as_str(),
            "update/{id}",
            update_draft_api,
            MemberRole::Member,
        ))
        .service(register(
            "draft_doc_schema",
            Method::GET,
            path.as_str(),
            "doc_schema",
            get_doc_schema,
            MemberRole::Member,
        ))
        // Create & List
        .service(register(
            "draft_create",
            Method::POST,
            path.as_str(),
            "new",
            create_draft_api,
            MemberRole::Member,
        ))
        .service(register(
            "draft_list",
            Method::GET,
            path.as_str(),
            "list",
            get_drafts_api,
            MemberRole::Member,
        ))
        // Single Draft CRUD
        .service(register(
            "draft_get",
            Method::GET,
            path.as_str(),
            "get/{id}",
            get_draft_api,
            MemberRole::Member,
        ))
        .service(register(
            "draft_delete",
            Method::DELETE,
            path.as_str(),
            "{id}",
            delete_single_draft_api,
            MemberRole::Admin,
        ))
        // Workflow Actions
        .service(register(
            "draft_submit",
            Method::POST,
            path.as_str(),
            "{id}/submit",
            submit_draft_api,
            MemberRole::Member,
        ))
        .service(register(
            "draft_request_changes",
            Method::POST,
            path.as_str(),
            "{id}/request_changes",
            request_changes_api,
            MemberRole::Reviewer,
        ))
        // Review / Publish
        .service(register(
            "draft_approve",
            Method::POST,
            path.as_str(),
            "{id}/approve",
            approve_draft_api,
            MemberRole::Reviewer,
        ))
        .service(register(
            "draft_deploy",
            Method::POST,
            path.as_str(),
            "{id}/deploy",
            deploy_draft_api,
            MemberRole::Reviewer,
        ))
        // Markdown Export
        .service(register(
            "draft_markdown",
            Method::GET,
            path.as_str(),
            "{id}/md",
            get_draft_md_api,
            MemberRole::Member,
        ))
    // Bulk Approval
}

// .service(get_doc_schema)
// .service(create_draft_api)
// .service(get_drafts_api)
// .service(bulk_approve)
// .service(get_draft_api)
// .service(update_draft_api)
// .service(delete_draft_api)
// .service(submit_draft_api)
// .service(request_changes_api)
// .service(approve_draft_api)
// .service(get_draft_md_api)
// .service(deploy_draft_api)

#[cfg(test)]
mod deletion_tests {
    use super::*;

    #[actix_web::test]
    async fn bulk_delete_capability_matches_content_page_request() {
        let _scope = admin_scope(&RoutePath::new(&["api", "admin", "drafts"]));
        let routes = crate::routes::routes().lock().unwrap();
        let route = routes.iter().find(|r| r.key == "delete_draft_api").unwrap();
        assert_eq!(route.method, "POST");
        assert_eq!(route.segments.last().unwrap(), "bulk/delete");
        assert_eq!(route.roles, vec![MemberRole::Admin]);
        let body: BulkIds = serde_json::from_value(json!({"ids": [1, 2]})).unwrap();
        assert_eq!(body.ids, vec![1, 2]);
    }
}

#[cfg(test)]
mod research_tests {
    use super::*;

    #[test]
    fn experiment_schema_and_result_links_survive_export() {
        let schema = load_frontend_schema("./doc_schema.json").unwrap();
        assert!(DocType::list().contains(&"experiment"));
        let experiment = schema.types.get(&DocType::Experiment).unwrap();
        assert!(experiment.fields.iter().any(|f| f.key == "experiment_id"));
        let result = schema.types.get(&DocType::Results).unwrap();
        assert!(result.fields.iter().any(|f| f.key == "experiment_id"));
        let draft = Draft {
            id: 1, doc_type: DocType::Results, title: "Field observation".into(),
            description: None, tags: None, author: None,
            meta: Some(JsonField(json!({"experiment_id": "soil", "result_id": "soil-one", "summary": "A useful observation"}))),
            body_md: "Notes".into(), status: "approved".into(), submitted_by: 1,
            submitted_at: None, reviewed_by: None, reviewed_at: None,
            review_notes: None, details: None, host_id: 1,
        };
        let markdown = generate_frontmatter(&draft);
        let yaml = markdown.trim().trim_matches('-').trim();
        let exported: serde_yaml::Value = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(exported["experiment_id"].as_str(), Some("soil"));
        assert_eq!(exported["result_id"].as_str(), Some("soil-one"));
        assert_eq!(exported["doc_type"].as_str(), Some("results"));
        assert_eq!(serde_json::from_str::<DocType>("\"experiment\"").unwrap(), DocType::Experiment);
    }
}

#[cfg(test)]
mod content_permissions_tests {
    use super::*;
    use diesel::{Connection, connection::SimpleConnection};
    use crate::validator::MembershipContext;

    fn auth(user_id: i32, host_id: i32, role: MemberRole) -> AuthContext {
        AuthContext { user_id, memberships: vec![MembershipContext {host_id, role}] }
    }
    fn database() -> diesel::SqliteConnection {
        let mut conn = diesel::SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-01-04-170231_drafts/up.sql")).unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-02-28-153103_addHostIdDraft/up.sql")).unwrap();
        conn.batch_execute("INSERT INTO drafts (id, doc_type, title, body_md, submitted_by, host_id) VALUES
            (1, 'post', 'Own draft', 'Body', 7, 1), (2, 'post', 'Private', '', 8, 1), (3, 'post', 'Other site', '', 7, 2);").unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-11-05-000001_draft_revisions/up.sql")).unwrap();
        crate::test_support::db::install_draft_graph(&mut conn);
        conn
    }
    #[test]
    fn permanent_document_lookup_follows_revisions_and_preserves_host_checks() {
        let mut conn=database();let first=get_draft(&mut conn,1).unwrap();
        let identity=draft_revisions::metadata(&mut conn,first.id).unwrap();
        let next=draft_revisions::change(&mut conn,first.id,Some(7),"edit",|p|p.title="New title".into()).unwrap();
        let current=draft_revisions::document_head(&mut conn,&identity.document_id).unwrap();
        assert_eq!(current,next.id);
        assert!(checked_draft(&mut conn,current,&auth(7,1,MemberRole::Member),1,false).is_ok());
        assert!(checked_draft(&mut conn,current,&auth(8,1,MemberRole::Member),1,false).is_err());
        assert!(checked_draft(&mut conn,current,&auth(7,2,MemberRole::Admin),2,false).is_err());
        let metadata=draft_revisions::current_metadata_for_host(&mut conn,1).unwrap();
        assert_eq!(metadata.len(),2);assert!(metadata.iter().any(|r|r.draft_id==next.id));
        assert!(!metadata.iter().any(|r|r.draft_id==first.id));
    }

    #[test]
    fn revision_conflicts_and_history_privacy() {
        let mut conn=database();
        let owner=auth(7,1,MemberRole::Member);
        let reviewer=auth(8,1,MemberRole::Reviewer);
        let first=get_draft(&mut conn,1).unwrap();
        let r=draft_revisions::metadata(&mut conn,first.id).unwrap();
        assert!(check_revision(&mut conn,&first,first.id,Some(&format!("\"{}\"",r.revision_id))).is_ok());
        assert!(matches!(check_revision(&mut conn,&first,first.id,Some("\"stale\"")),Err(AppError::Conflict(_))));
        let next=draft_revisions::change(&mut conn,1,Some(7),"edit",|p|p.title="New".into()).unwrap();
        assert!(matches!(check_revision(&mut conn,&next,first.id,None),Err(AppError::Conflict(_))));
        assert!(history_owner(&next,&owner).is_ok());
        assert!(history_owner(&next,&reviewer).is_err());
        assert!(history_owner(&next,&auth(9,1,MemberRole::Admin)).is_err());
    }

    #[test]
    fn new_journey_types_are_private_until_explicit_sharing_exists() {
        let owner=auth(7,1,MemberRole::Member);
        let reviewer=auth(8,1,MemberRole::Reviewer);
        let mut conn=database();
        let mut draft=get_draft(&mut conn,1).unwrap();draft.doc_type=DocType::BrainDump;
        assert!(check_draft(&draft,&owner,1,false).is_ok());
        assert!(check_draft(&draft,&reviewer,1,false).is_err());
    }

    #[test]
    fn ownership_and_site_are_checked_for_direct_ids_and_export() {
        let mut conn = database();
        let member = auth(7, 1, MemberRole::Member);
        assert!(checked_draft(&mut conn, 1, &member, 1, true).is_ok());
        assert!(checked_draft(&mut conn, 2, &member, 1, false).is_err());
        assert!(checked_draft(&mut conn, 3, &member, 1, false).is_err());
        assert!(checked_draft(&mut conn, 1, &auth(7, 2, MemberRole::Admin), 1, false).is_err());
        assert!(checked_draft(&mut conn, 2, &auth(7, 1, MemberRole::Reviewer), 1, true).is_ok());
        assert!(checked_draft(&mut conn, 3, &auth(7, 1, MemberRole::Admin), 1, false).is_err());
        assert!(review_access(&member, 1).is_err());
    }
    #[test]
    fn contributor_can_read_but_not_edit_submitted_and_approved_work() {
        let mut conn = database();
        let member = auth(7, 1, MemberRole::Member);
        submit_draft(&mut conn, 1).unwrap();
        assert!(checked_draft(&mut conn, 1, &member, 1, false).is_ok());
        assert!(checked_draft(&mut conn, 1, &member, 1, true).is_err());
        approve_draft(&mut conn, 1, 9).unwrap();
        assert!(checked_draft(&mut conn, 1, &member, 1, true).is_err());
        request_changes(&mut conn, 1, 9, "Revise").unwrap();
        assert!(checked_draft(&mut conn, 1, &member, 1, true).is_ok());
        delete_drafts(&mut conn, &[1], 1).unwrap();
        assert!(checked_draft(&mut conn, 1, &member, 1, false).is_err());
    }
    #[test]
    fn submission_requires_configured_fields_but_allows_incomplete_drafts() {
        let mut conn = database();
        let mut draft = get_draft(&mut conn, 1).unwrap();
        assert!(validate_submission(&draft).is_ok()); // Post description/author are optional.
        draft.body_md.clear();
        assert!(validate_submission(&draft).is_err());
        draft.body_md = "Body".into();
        draft.title = "  ".into();
        assert!(validate_submission(&draft).is_err());
        assert!(checked_draft(&mut conn, 2, &auth(8, 1, MemberRole::Member), 1, true).is_ok());
    }

    #[test]
    fn explicit_and_markdown_tags_survive_revisions_independently() {
        let mut conn = database();
        let payload: NewDraft = serde_json::from_value(json!({
            "doc_type": "post", "title": "Tagged post", "host_id": 1, "submitted_by": 7,
            "meta": {"tags": "Food, #Community"},
            "body_md": "# Heading\n\n#FOOD and #seed-saving. `#inline` \\#escaped\n\n~~~\n#code\n~~~"
        })).unwrap();
        let saved = crate::services::draft_service::DraftService::create_draft(&mut conn, &payload).unwrap();
        assert_eq!(saved.explicit_tags(), ["community", "food"]);
        assert_eq!(saved.tag_names(), ["community", "food", "seed-saving"]);
        assert_eq!(saved.tags.as_deref(), Some(r#"["community","food","seed-saving"]"#));

        let edited = draft_revisions::change(&mut conn, saved.id, Some(7), "edit", |draft| {
            draft.body_md = "Revised #garden".into();
        }).unwrap();
        assert_eq!(edited.tag_names(), ["community", "food", "garden"]);
        let original_revision = draft_revisions::metadata(&mut conn, saved.id).unwrap();
        let restored = draft_revisions::restore(&mut conn, edited.id, &original_revision.revision_id, 7).unwrap();
        assert_eq!(restored.tag_names(), saved.tag_names());
    }

    #[test]
    fn only_current_site_admin_can_override_author() {
        for role in [MemberRole::Member, MemberRole::Reviewer] {
            let mut payload: NewDraft = serde_json::from_value(json!({"doc_type":"post", "title":"Title", "body_md":"Body", "author":"Forged", "meta":{"author":"Hidden forgery"}})).unwrap();
            set_author(&mut payload, &auth(7, 1, role), 1, None, "Profile Name");
            assert_eq!(payload.author.as_deref(), Some("Profile Name"));
            assert!(payload.meta.as_ref().unwrap().0.get("author").is_none());
            payload.author = Some("Forged again".into());
            set_author(&mut payload, &auth(7, 1, MemberRole::Reviewer), 1, Some("Original Author"), "Reviewer Name");
            assert_eq!(payload.author.as_deref(), Some("Original Author"));
        }
        let mut payload: NewDraft = serde_json::from_value(json!({"doc_type":"post", "title":"Title", "body_md":"Body", "author":"Chosen Byline"})).unwrap();
        set_author(&mut payload, &auth(7, 2, MemberRole::Admin), 1, Some("Original"), "Name");
        assert_eq!(payload.author.as_deref(), Some("Original"));
        payload.author = Some("Chosen Byline".into());
        set_author(&mut payload, &auth(7, 1, MemberRole::Admin), 1, Some("Original"), "Name");
        assert_eq!(payload.author.as_deref(), Some("Chosen Byline"));
    }

    #[test]
    fn save_cannot_forge_approval_owner_or_host() {
        let mut conn = database();
        let mut payload: NewDraft = serde_json::from_value(json!({"doc_type":"post", "title":"Edited", "body_md":"Body", "status":"approved", "submitted_by":99, "host_id":2, "reviewed_by":99})).unwrap();
        clean_payload(&mut payload, 7, 1, "draft").unwrap();
        let saved = update_draft(&mut conn, 1, &payload).unwrap();
        assert_eq!((saved.host_id, saved.submitted_by, saved.status.as_str(), saved.reviewed_by), (1, 7, "draft", None));
    }
}

#[cfg(test)]
mod journey_tests {
    use super::*;
    use crate::services::draft_service::DraftService;
    use diesel::connection::SimpleConnection;

    fn payload() -> NewDraft {
        serde_json::from_value(json!({
            "doc_type":"experiment", "title":"Farm food", "body_md":"SECRET body should be replaced",
            "details":"{\"brain_dump\":\"SECRET notebook\",\"week_one_notes\":\"SECRET notes\"}",
            "submitted_by":7,"host_id":1,
            "meta":{"journey_version":1,"experiment_id":"farm-food","experiment_status":"completed",
                "story_exploration":"Explore local farms", "story_happened":"I changed my plan <script>",
                "story_takeaway":"Try a buying club {{ template }}", "location":"Mount Vernon", "latitude":48.42,"longitude":-122.33,
                "brain_dump":"SECRET metadata", "private_notes":"SECRET", "unexpected":"SECRET"}
        })).unwrap()
    }
    fn database() -> diesel::SqliteConnection {
        let mut conn = diesel::SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-01-04-170231_drafts/up.sql")).unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-02-28-153103_addHostIdDraft/up.sql")).unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-11-05-000001_draft_revisions/up.sql")).unwrap();
        crate::test_support::db::install_draft_graph(&mut conn);
        conn
    }
    #[test]
    fn notebook_survives_save_but_never_review_or_markdown() {
        let mut conn = database();
        let mut new = payload(); prepare_journey(&mut new, None).unwrap();
        let draft = DraftService::create_draft(&mut conn, &new).unwrap();
        assert!(visible_draft(draft.clone(),7).details.unwrap().contains("SECRET notebook"));
        assert!(visible_draft(draft.clone(),8).details.is_none());
        let reviewer_json = serde_json::to_string(&visible_draft(draft.clone(),8)).unwrap();
        assert!(!reviewer_json.contains("SECRET"));
        let markdown = format!("{}{}", generate_frontmatter(&draft), draft.body_md);
        assert!(!markdown.contains("SECRET"));
        assert!(!draft.body_md.contains("<script>"));
        assert!(markdown.contains("&lt;script&gt;"));
        assert!(!draft.body_md.contains("{{ template }}"));
        let mut reviewer_edit = payload();
        reviewer_edit.details = Some("REPLACEMENT".into());
        preserve_notebook(&mut reviewer_edit, &draft, 8);
        assert_eq!(reviewer_edit.details, draft.details);
        assert!(validate_submission(&draft).is_ok());
        let submitted = submit_draft(&mut conn,draft.id).unwrap();
        assert!(visible_draft(submitted,8).details.is_none());
        let approved = approve_draft(&mut conn,draft.id,8).unwrap();
        assert!(visible_draft(approved,8).details.is_none());
        assert!(get_draft(&mut conn,draft.id).unwrap().details.unwrap().contains("SECRET notebook"));
    }
    #[test]
    fn every_outcome_needs_a_story_and_valid_public_location() {
        let mut conn = database(); let mut new = payload(); prepare_journey(&mut new,None).unwrap();
        let draft = DraftService::create_draft(&mut conn,&new).unwrap();
        for key in ["story_exploration","story_happened","story_takeaway","location"] {
            let mut missing = draft.clone(); missing.meta.as_mut().unwrap().0[key] = json!(" ");
            assert!(validate_submission(&missing).is_err());
        }
        for value in [Value::Null,json!("48"),json!(91)] {
            let mut invalid = draft.clone(); invalid.meta.as_mut().unwrap().0["latitude"] = value;
            assert!(validate_submission(&invalid).is_err());
        }
        new.meta.as_mut().unwrap().0.as_object_mut().unwrap().remove("journey_version");
        assert!(prepare_journey(&mut new,Some(&draft)).is_err());
    }
}
