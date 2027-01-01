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

use crate::routes::{register, register_method, RoutePath};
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
        DocType::Exploration | DocType::Action | DocType::Reflection | DocType::Story | DocType::Submission |
        DocType::EnterWorkspace | DocType::EnterTaskNote | DocType::Idea | DocType::Spark | DocType::Focus | DocType::Brainstorm | DocType::Act)
}

fn check_draft(draft: &Draft, auth: &AuthContext, host_id: i32, editing: bool) -> Result<(), AppError> {
    contributor(auth, host_id)?;
    if draft.host_id != host_id || draft.status == "deleted" || draft.doc_type == DocType::Config {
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

fn report_story(draft: &Draft) -> bool {
    draft.doc_type == DocType::Experiment
        && matches!(draft.status.as_str(), "submitted" | "approved" | "deployed" | "changes_requested" | "rejected")
        && crate::models::event_story::key(&draft.meta).is_some()
}

const JOURNEY_FIELDS: &[&str] = &[
    "journey_version", "experiment_id", "experiment_status", "code_name",
    "story_exploration", "story_happened", "story_takeaway", "story_markdown", "location", "latitude", "longitude", "location_precision", "private_story_location",
    "question", "links",
];

fn is_journey(meta: &Option<JsonField>) -> bool {
    meta.as_ref().and_then(|m| m.0.get("journey_version")).is_some()
}

fn is_enter_map_story(key: Option<&Value>) -> bool {
    key.and_then(Value::as_str)
        .is_some_and(|id| id.starts_with("raft-story-enter-"))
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
    if is_enter_map_story(meta.get("experiment_id")) {
        meta.insert("question".into(), json!(payload.title));
        payload.body_md = plain(meta.get("story_markdown").and_then(Value::as_str).unwrap_or(""));
        payload.description = None;
        return Ok(());
    }
    meta.remove("story_markdown");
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
    if kind == DocType::Config || !FRONTEND_SCHEMA.types.contains_key(&kind) {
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

// Only the owner of a Skagit story may opt into or out of anonymity.
// Never accept a free-form byline through this option.
fn spot_anonymity(payload: &NewDraft, actor: i32) -> Option<bool> {
    let meta = &payload.meta.as_ref()?.0;
    let key = meta.get("experiment_id")?.as_str()?;
    if payload.submitted_by != Some(actor) || payload.doc_type != "experiment"
        || !is_journey(&payload.meta) || !key.starts_with("raft-story-enter-")
        || !["-storming-the-sound", "-storming-the-sound-attention", "-storming-the-sound-experience"]
            .iter().any(|suffix| key.ends_with(suffix)) {
        return None;
    }
    meta.get("spot_anonymous")?.as_bool()
}

// The display byline is separate from submitted_by (ownership). Only a site
// administrator may override it; metadata must not shadow it during export.
fn set_author(payload: &mut NewDraft, auth: &AuthContext, host_id: i32,
    existing: Option<&str>, default_name: &str) {
    let admin = require_role_for_host(auth, host_id, &[MemberRole::Admin]).is_ok();
    let author = if let Some(anonymous) = spot_anonymity(payload, auth.user_id) {
        if anonymous { "Anonymous" } else { default_name }.to_owned()
    } else if admin {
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
    // Resolve only submitters in this site's report. Never put account names
    // in publication metadata or public bylines.
    let report_usernames = if user_filter.is_none() {
        use crate::schema::users;
        use diesel::prelude::*;
        let ids = drafts.iter().filter(|d| report_story(d)).map(|d| d.submitted_by)
            .collect::<std::collections::HashSet<_>>();
        users::table.filter(users::id.eq_any(ids)).select((users::id, users::username))
            .load::<(i32,String)>(&mut conn)
            .map_err(|_| AuthError::Internal("Unable to load story submitters".into()))?
            .into_iter().collect::<std::collections::HashMap<_,_>>()
    } else { Default::default() };
    let drafts = drafts.into_iter().map(|d| {
        let username = report_usernames.get(&d.submitted_by).filter(|_| report_story(&d));
        let revision=revisions.get(&d.id).ok_or_else(||AuthError::Internal("Missing document identity".into()))?;
        let mut body = revision_payload(d,revision,admin_context.user_id).map_err(|_|AuthError::Internal("Unable to serialize document".into()))?;
        if let Some(name) = username { body["submitter_username"] = json!(name); }
        Ok(body)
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
        let name = if existing.is_none() || spot_anonymity(&updated, auth_context.user_id) == Some(false) { author_name(conn, draft.submitted_by)? } else { String::new() };
        set_author(&mut updated, &auth_context, host.0.id, existing, &name);
        if updated.doc_type != draft.doc_type.value() {
            return Err(AppError::BadRequest("Content type cannot be changed".into()));
        }
        preserve_notebook(&mut updated, &draft, auth_context.user_id);
        let inherited_tags = (updated.tags.is_none() && updated.meta.as_ref().and_then(|meta| meta.0.get("tags")).is_none())
            .then(|| draft.explicit_tags());
        prepare_journey(&mut updated, Some(&draft))?;
        if draft.doc_type == DocType::Experiment {
            crate::models::event_story::validate(conn, &mut updated.meta, Some(&draft), None, draft.host_id, draft.submitted_by, auth_context.user_id)?;
        }
        updated.store_tags(inherited_tags);
        let saved = draft_revisions::append(conn, draft.id, &updated, auth_context.user_id, "edit")?;
        crate::models::draft_work::record_act_completion(conn, Some(&draft), &saved)?;
        Ok(saved)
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
    let feedback_counts = super::member_shares::experiment_feedback_counts(&mut conn, host.0.id, auth.user_id)?;
    #[derive(serde::Serialize)]
    struct Response {
        #[serde(flatten)]
        graph: crate::models::draft_graph::Graph,
        feedback_counts: std::collections::BTreeMap<String, i64>,
    }
    Ok(HttpResponse::Ok().insert_header(("Cache-Control","private, no-store")).json(Response { graph, feedback_counts }))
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
fn validate_story_location_request(request: &Value) -> Result<(), AppError> {
    let field = |key: &str| request[key].as_str().unwrap_or("").trim();
    let named_location = match field("kind") {
        "address" => !field("address").is_empty(),
        "intersection" => !field("street").is_empty() && !field("crossStreet").is_empty()
            && !field("street").eq_ignore_ascii_case(field("crossStreet")),
        _ => false,
    };
    if named_location && !field("city").is_empty() && !field("state").is_empty()
        && matches!(field("precision"), "area" | "nearby" | "exact")
    {
        Ok(())
    } else {
        Err(AppError::BadRequest("Enter a street address or cross streets and choose a public map precision".into()))
    }
}

fn validate_submission(draft: &Draft) -> Result<(), AppError> {
    if matches!(draft.doc_type, DocType::EnterWorkspace | DocType::EnterTaskNote) {
        return Err(AppError::BadRequest("Enter workspaces and task notes are private drafts".into()));
    }
    if draft.doc_type == DocType::Recipe && draft.tag_names().is_empty() {
        return Err(AppError::BadRequest("Tags are required before submission".into()));
    }
    if draft.doc_type == DocType::Experiment && is_journey(&draft.meta) {
        let meta = &draft.meta.as_ref().unwrap().0;
        if draft.title.trim().is_empty() {
            return Err(AppError::BadRequest("A story title is required before submission".into()));
        }
        let enter_story = is_enter_map_story(meta.get("experiment_id"));
        let location_request = if enter_story { meta.get("private_story_location") } else { None };
        let required: &[&str] = if location_request.is_some() {
            &["story_markdown"]
        } else if enter_story {
            &["story_markdown", "location"]
        } else {
            &["story_exploration", "story_happened", "story_takeaway", "location"]
        };
        for &key in required {
            if meta[key].as_str().unwrap_or("").trim().is_empty() {
                return Err(AppError::BadRequest(format!("{} is required before submission", key)));
            }
        }
        if let Some(request) = location_request {
            validate_story_location_request(request)?;
        }
        if location_request.is_none() || !meta["latitude"].is_null() || !meta["longitude"].is_null() {
            for (key, limit) in [("latitude", 90.0), ("longitude", 180.0)] {
                if !meta[key].as_f64().is_some_and(|v| v.is_finite() && v.abs() <= limit) {
                    return Err(AppError::BadRequest("Choose a public map location before submission".into()));
                }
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
        let mut meta = draft.meta.clone();
        if draft.doc_type == DocType::Experiment {
            crate::models::event_story::validate(conn, &mut meta, Some(&draft), None, draft.host_id, draft.submitted_by, auth.user_id)?;
        }
        Ok(draft_revisions::change(conn, *id, Some(auth.user_id), "submit", |payload| {
            payload.meta = meta;
            payload.status = Some("submitted".into());
            payload.submitted_at = Some(chrono::Utc::now().naive_utc());
        })?)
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

#[derive(Deserialize)]
struct ReviewedStoryLocation {
    label: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Default, Deserialize)]
struct ApprovalInput {
    story_location: Option<ReviewedStoryLocation>,
}

fn pending_story_location(draft: &Draft) -> Option<&Value> {
    if !draft_has_story_location_request(draft) { return None; }
    draft.meta.as_ref()?.0.get("private_story_location")
}

fn approve_reviewed_draft(
    conn: &mut diesel::SqliteConnection, draft: &Draft, reviewer: i32,
    location: Option<&ReviewedStoryLocation>,
) -> Result<Draft, AppError> {
    let Some(request) = pending_story_location(draft) else {
        if location.is_some() {
            return Err(AppError::BadRequest("This story has no location request".into()));
        }
        return Ok(approve_draft(conn, draft.id, reviewer)?);
    };
    let location = location.ok_or_else(|| AppError::BadRequest("Review this story’s public map location before approval".into()))?;
    validate_story_location_request(request)?;
    let approximate = request["precision"] == "area";
    let area_label = || format!("{}, {}", request["city"].as_str().unwrap_or("").trim(), request["state"].as_str().unwrap_or("").trim());
    let public_label = if approximate { area_label() } else { location.label.trim().to_owned() };
    let label = public_label.as_str();
    if label.is_empty() || label.chars().count() > 240
        || !location.latitude.is_finite() || location.latitude.abs() > 90.0
        || !location.longitude.is_finite() || location.longitude.abs() > 180.0
    {
        return Err(AppError::BadRequest("Enter a valid public label and coordinates".into()));
    }
    if request["precision"] == "nearby" && request["kind"] == "address"
        && request["address"].as_str().is_some_and(|address| label.to_lowercase().contains(&address.to_lowercase()))
    {
        return Err(AppError::BadRequest("Use the public intersection name for Nearby precision".into()));
    }
    Ok(draft_revisions::change(conn, draft.id, Some(reviewer), "approve", |payload| {
        let meta = &mut payload.meta.as_mut().expect("location request has metadata").0;
        meta["location"] = json!(label);
        let public_coordinate = |value: f64| if approximate { (value * 100.0).round() / 100.0 } else { value };
        meta["latitude"] = json!(public_coordinate(location.latitude));
        meta["longitude"] = json!(public_coordinate(location.longitude));
        meta["location_precision"] = request["precision"].clone();
        payload.status = Some("approved".into());
        payload.reviewed_by = Some(reviewer);
        payload.reviewed_at = Some(chrono::Utc::now().naive_utc());
    })?)
}

fn reject_story(conn: &mut diesel::SqliteConnection, draft: &Draft, reviewer: i32) -> Result<Draft, AppError> {
    if draft.status != "submitted" || draft.doc_type != DocType::Experiment || !is_journey(&draft.meta) {
        return Err(AppError::BadRequest("Only submitted stories can be rejected".into()));
    }
    Ok(draft_revisions::change(conn, draft.id, Some(reviewer), "reject", |payload| {
        payload.status = Some("rejected".into());
        payload.reviewed_by = Some(reviewer);
        payload.reviewed_at = Some(chrono::Utc::now().naive_utc());
    })?)
}

pub async fn reject_story_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext) -> Result<HttpResponse, AppError> {
    review_access(&auth, host.0.id)?;
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = checked_draft(conn, *id, &auth, host.0.id, false)?;
        reject_story(conn, &draft, auth.user_id)
    })?;
    revision_response(&mut conn, saved, auth.user_id)
}

pub async fn approve_draft_api(data: web::Data<AppState>, id: web::Path<i32>, auth: AuthContext, host: HostContext, body: web::Bytes) -> Result<HttpResponse, AppError> {
    review_access(&auth, host.0.id)?;
    let input = if body.is_empty() { ApprovalInput::default() } else {
        serde_json::from_slice::<ApprovalInput>(&body)
            .map_err(|_| AppError::BadRequest("Invalid approval fields".into()))?
    };
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = checked_draft(conn, *id, &auth, host.0.id, false)?;
        if draft.status != "submitted" { return Err(AppError::BadRequest("Content must be submitted first".into())); }
        approve_reviewed_draft(conn, &draft, auth.user_id, input.story_location.as_ref())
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
    let notification = saved.meta.as_ref().filter(|meta| is_enter_map_story(meta.0.get("experiment_id")))
        .map(|_| (saved.submitted_by, saved.title.clone()));
    let response = revision_response(&mut conn, saved, auth.user_id)?;
    drop(conn);
    if let Some((owner, title)) = notification {
        let site_name = host.0.display_name.clone();
        actix_web::rt::spawn(async move {
            let result = web::block(move || send_story_publication_email(&data, owner, &title, &site_name)).await;
            match result {
                Ok(Ok(())) => {},
                Ok(Err(error)) => log::warn!("Could not send story publication email: {error}"),
                Err(error) => log::warn!("Story publication email task failed: {error}"),
            }
        });
    }
    Ok(response)
}

fn send_story_publication_email(
    data: &AppState, owner: i32, title: &str, site_name: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use lettre::{Message, SmtpTransport, Transport};
    let user = {
        let mut conn = data.db_pool.get()?;
        crate::models::users::get_user(&mut conn, owner)?
    };
    let from = super::contact_messages::sender(&data.settings, site_name)
        .map_err(|error| error.to_string())?;
    let email = Message::builder().from(from).to(user.email.parse()?)
        .subject("Your Regenerate Skagit story has been published")
        .body(format!("Your story, {title}, is now on the Regenerate Skagit map.\n\nhttps://regenerateskagit.org/experiments/map/"))?;
    let smtp = &data.settings.smtp;
    SmtpTransport::relay(&smtp.server)?.port(smtp.port)
        .timeout(Some(std::time::Duration::from_secs(30)))
        .credentials((smtp.username.clone(), smtp.password.clone()).into())
        .build().send(&email)?;
    Ok(())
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
            if pending_story_location(&draft).is_some() {
                return Err(AppError::BadRequest("Review each story’s public map location individually before approval".into()));
            }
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

#[derive(Deserialize)]
struct TransferAction {
    source: uuid::Uuid,
    destination: uuid::Uuid,
    item_id: String,
    expected_brainstorm: uuid::Uuid,
    copy_id: Option<uuid::Uuid>,
}

fn owned_workflow(
    conn: &mut diesel::SqliteConnection,
    id: uuid::Uuid,
    host: i32,
    user: i32,
) -> Result<Draft, AppError> {
    let draft = super::experiment_viewer::experiment(conn, &id.to_string(), host)?;
    if draft.submitted_by != user
        || draft
            .meta
            .as_ref()
            .and_then(|meta| meta.0["workflow_version"].as_i64())
            != Some(2)
    {
        return Err(AppError::NotFound("Editable experiment not found".into()));
    }
    Ok(draft)
}

fn draft_payload(draft: &Draft) -> Result<NewDraft, AppError> {
    serde_json::from_value(
        serde_json::to_value(draft).map_err(|error| AppError::Internal(error.to_string()))?,
    )
    .map_err(|error| AppError::Internal(error.to_string()))
}

fn brainstorm_body(meta: &Value) -> String {
    let list = meta["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["removed"] != true)
        .filter_map(|item| item["title"].as_str())
        .map(|title| format!("- {title}"))
        .collect::<Vec<_>>()
        .join("\n");
    let notes = meta["notes"].as_str().unwrap_or("").trim();
    [list.as_str(), notes]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

async fn transfer_action(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    input: web::Json<TransferAction>,
) -> Result<HttpResponse, AppError> {
    contributor(&auth, host.0.id)?;
    if input.source == input.destination {
        return Err(AppError::BadRequest("Choose a different experiment".into()));
    }
    let mut conn = data.db_conn()?;
    conn.immediate_transaction::<_, AppError, _>(|conn| {
        owned_workflow(conn, input.source, host.0.id, auth.user_id)?;
        let destination = owned_workflow(conn, input.destination, host.0.id, auth.user_id)?;
        let source_id = input.source.to_string();
        let destination_id = input.destination.to_string();
        let drafts = get_drafts_for_user(conn, auth.user_id, host.0.id)?;
        let source = drafts.iter().find(|draft| draft.doc_type == DocType::Brainstorm && super::experiment_viewer::belongs(draft, &source_id))
            .ok_or_else(|| AppError::NotFound("Brainstorm not found".into()))?;
        check_revision(conn, source, source.id, Some(&format!("\"{}\"", input.expected_brainstorm)))?;
        let mut source_payload = draft_payload(source)?;
        let source_meta = &mut source_payload.meta.as_mut().unwrap().0;
        let items = source_meta["items"].as_array_mut()
            .ok_or_else(|| AppError::BadRequest("This brainstorm has no action list".into()))?;
        let index = items.iter().position(|item| item["id"].as_str() == Some(&input.item_id) && item["removed"] != true)
            .ok_or_else(|| AppError::NotFound("Action not found".into()))?;
        let mut item = items[index].clone();
        if let Some(copy_id) = input.copy_id {
            item["id"] = json!(copy_id);
        } else {
            if source_meta.get("notes").is_none() {
                source_meta["notes"] = json!(source.body_md);
            }
            source_meta["items"].as_array_mut().unwrap().remove(index);
            source_payload.body_md = brainstorm_body(source_meta);
            draft_revisions::append(conn, source.id, &source_payload, auth.user_id, "edit")?;
        }

        let target = drafts.iter().find(|draft| draft.doc_type == DocType::Brainstorm && super::experiment_viewer::belongs(draft, &destination_id));
        let mut target_payload = if let Some(target) = target {
            draft_payload(target)?
        } else {
            NewDraft {
                doc_type: "brainstorm".into(), title: "Brainstorm".into(), body_md: String::new(),
                description: None, tags: None, author: destination.author, status: Some("draft".into()),
                submitted_by: Some(auth.user_id), submitted_at: None, reviewed_by: None,
                reviewed_at: None, review_notes: None, details: None, host_id: host.0.id,
                meta: Some(JsonField(json!({"links":[{"relation":"part_of","targets":[{"document_id":input.destination}]}]}))),
            }
        };
        let target_meta = &mut target_payload.meta.as_mut().unwrap().0;
        if target_meta.get("notes").is_none() {
            target_meta["notes"] = json!(target_payload.body_md);
        }
        if target_meta.get("items").is_none() {
            target_meta["items"] = json!([]);
        }
        let target_items = target_meta["items"].as_array_mut()
            .ok_or_else(|| AppError::BadRequest("The destination brainstorm action list is invalid".into()))?;
        if target_items.iter().any(|existing| existing["id"] == item["id"]) {
            if input.copy_id.is_some() {
                return Ok(());
            }
            return Err(AppError::Conflict("This action already exists in the destination".into()));
        }

        if let Some(act) = drafts.iter().find(|draft| draft.doc_type == DocType::Act && super::experiment_viewer::belongs(draft, &source_id)
            && draft.meta.as_ref().is_some_and(|meta| meta.0["brainstorm_item_id"].as_str() == Some(&input.item_id))) {
            if input.copy_id.is_some() {
                if item.get("description").is_none() {
                    item["description"] = json!(act.description.as_deref().or_else(|| act.meta.as_ref()?.0["plan"]["task"].as_str()).unwrap_or(""));
                }
                if item.get("expected_minutes").is_none() {
                    if let Some(minutes) = act.meta.as_ref().and_then(|meta| meta.0["plan"]["duration"].as_str()).and_then(|duration| duration.parse::<u32>().ok()) {
                        item["expected_minutes"] = json!(minutes);
                    }
                }
                if item.get("tags").is_none() {
                    item["tags"] = json!(act.tag_names());
                }
            } else {
                let mut payload = draft_payload(act)?;
                for link in payload.meta.as_mut().unwrap().0["links"].as_array_mut().unwrap() {
                    if link["relation"] != "part_of" { continue; }
                    for target in link["targets"].as_array_mut().into_iter().flatten() {
                        if target["document_id"].as_str() == Some(&source_id) {
                            *target = json!({"document_id": input.destination, "title": destination.title});
                        }
                    }
                }
                draft_revisions::append(conn, act.id, &payload, auth.user_id, "edit")?;
            }
        }
        target_items.push(item);
        target_payload.body_md = brainstorm_body(target_meta);
        if let Some(target) = target {
            draft_revisions::append(conn, target.id, &target_payload, auth.user_id, "edit")?;
        } else {
            // Same identity the experiment editor uses to create this stage.
            let key = format!("experiment-workflow:{destination_id}:brainstorm");
            let id = stable_workflow_id(&key);
            crate::services::draft_service::DraftService::create_draft_with_id(conn, &target_payload, Some(id))?;
        }
        Ok(())
    })?;
    Ok(HttpResponse::NoContent().finish())
}

fn stable_workflow_id(key: &str) -> uuid::Uuid {
    use sha2::{Digest, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(key.as_bytes())[..16].try_into().unwrap();
    bytes[6] = (bytes[6] & 15) | 80;
    bytes[8] = (bytes[8] & 63) | 128;
    uuid::Uuid::from_bytes(bytes)
}

#[derive(Deserialize)]
struct RawDraftQuery {
    before: Option<i32>,
}

async fn raw_draft_list(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    query: web::Query<RawDraftQuery>,
) -> Result<HttpResponse, AppError> {
    use crate::schema::drafts::dsl;
    use diesel::prelude::*;

    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    let mut conn = data.db_conn()?;
    let mut rows = dsl::drafts
        .filter(dsl::host_id.eq(host.0.id))
        .filter(dsl::status.ne("deleted"))
        .filter(dsl::doc_type.ne(DocType::Config.value()))
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "drafts.id IN (SELECT current_draft_id FROM draft_documents)",
        ))
        .into_boxed();
    if let Some(before) = query.before {
        rows = rows.filter(dsl::id.lt(before));
    }
    let mut rows = rows
        .order(dsl::id.desc())
        .limit(51)
        .select((dsl::id, dsl::title, dsl::doc_type, dsl::status))
        .load::<(i32, String, DocType, String)>(&mut conn)?;
    let next = if rows.len() > 50 {
        rows.pop();
        rows.last().map(|row| row.0)
    } else {
        None
    };
    let drafts: Vec<_> = rows.into_iter().map(|(id,title,doc_type,status)| json!({ "id":id,"title":title,"doc_type":doc_type,"status":status })).collect();
    Ok(HttpResponse::Ok().json(json!({"drafts":drafts,"before":next})))
}

fn raw_draft(conn: &mut diesel::SqliteConnection, id: i32, host: i32) -> Result<Draft, AppError> {
    let draft = get_draft(conn, id)?;
    if draft.host_id != host || draft.status == "deleted" || draft.doc_type == DocType::Config {
        return Err(AppError::NotFound("Draft not found".into()));
    }
    Ok(draft)
}

fn raw_draft_response(
    conn: &mut diesel::SqliteConnection,
    draft: &Draft,
) -> Result<HttpResponse, AppError> {
    Ok(HttpResponse::Ok().json(json!({
        "id":draft.id, "title":draft.title, "meta":draft.meta, "body_md":draft.body_md,
        "revision_id":draft_revisions::metadata(conn, draft.id)?.revision_id
    })))
}

async fn raw_draft_get(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<i32>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    let mut conn = data.db_conn()?;
    let draft = raw_draft(&mut conn, *id, host.0.id)?;
    raw_draft_response(&mut conn, &draft)
}

#[derive(Deserialize)]
struct RawDraftEdit {
    meta: Value,
    body_md: String,
    revision_id: uuid::Uuid,
}

async fn raw_draft_save(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<i32>,
    input: web::Json<RawDraftEdit>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    if !input.meta.is_object() && !input.meta.is_null() {
        return Err(AppError::BadRequest(
            "Frontmatter must be a JSON object or null".into(),
        ));
    }
    let meta = (!input.meta.is_null()).then(|| JsonField(input.meta.clone()));
    crate::models::draft_graph::validate_links(meta.as_ref()).map_err(AppError::BadRequest)?;
    let mut conn = data.db_conn()?;
    let saved = conn.immediate_transaction::<_, AppError, _>(|conn| {
        let draft = raw_draft(conn, *id, host.0.id)?;
        check_revision(
            conn,
            &draft,
            *id,
            Some(&format!("\"{}\"", input.revision_id)),
        )?;
        let mut payload = draft_payload(&draft)?;
        payload.meta = meta;
        payload.body_md = input.body_md.clone();
        Ok(draft_revisions::append_raw(
            conn,
            draft.id,
            payload,
            auth.user_id,
        )?)
    })?;
    raw_draft_response(&mut conn, &saved)
}

pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register("action_transfer", Method::POST, path.as_str(), "actions/transfer", transfer_action, MemberRole::Member))
        .service(register("content_document", Method::GET, path.as_str(), "document/{document_id}", get_document_api, MemberRole::Member))
        .service(web::resource("get/{id}/work")
            .route(register_method("content_record_work", Method::POST, path.as_str(), "get/{id}/work", record_work_api, MemberRole::Member))
            .route(register_method("content_work", Method::GET, path.as_str(), "get/{id}/work", get_work_api, MemberRole::Member)))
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
        .service(register("content_reject", Method::POST, path.as_str(), "{id}/reject", reject_story_api, MemberRole::Reviewer))
        .service(register("content_approve", Method::POST, path.as_str(), "{id}/approve", approve_draft_api, MemberRole::Reviewer))
}

pub fn admin_scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register("draft_raw_list", Method::GET, path.as_str(), "raw", raw_draft_list, MemberRole::Admin))
        .service(register("draft_raw_get", Method::GET, path.as_str(), "raw/{id}", raw_draft_get, MemberRole::Admin))
        .service(register("draft_raw_save", Method::POST, path.as_str(), "raw/{id}", raw_draft_save, MemberRole::Admin))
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

    #[actix_web::test]
    async fn work_endpoint_routes_get_and_post() {
        use actix_web::{App, http::{Method as HttpMethod, StatusCode}, test};

        let app = test::init_service(App::new().service(scope(&RoutePath::new(&["api", "drafts"])))).await;
        for method in [HttpMethod::GET, HttpMethod::POST] {
            let request = test::TestRequest::default()
                .method(method)
                .uri("/get/498/work")
                .set_json(json!({}))
                .to_request();
            let result = test::call_service(&app, request).await;
            // This app omits authentication and database state. Only routing is under test.
            assert_ne!(result.status(), StatusCode::METHOD_NOT_ALLOWED);
            assert_ne!(result.status(), StatusCode::NOT_FOUND);
        }
        let request = test::TestRequest::put().uri("/get/498/work").to_request();
        assert_eq!(test::call_service(&app, request).await.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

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
    #[actix_web::test]
    async fn action_transfer_and_raw_edits_preserve_revisions_and_permissions() {
        use crate::middleware::host::HostInfo;
        use crate::services::draft_service::DraftService;
        use diesel::r2d2::{ConnectionManager, Pool};
        use uuid::Uuid;

        let file = tempfile::NamedTempFile::new().unwrap();
        let pool = Pool::builder()
            .build(ConnectionManager::<diesel::SqliteConnection>::new(file.path().to_str().unwrap()))
            .unwrap();
        let mut conn = pool.get().unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-01-04-170231_drafts/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-05-000001_draft_revisions/up.sql"
        ))
        .unwrap();
        crate::test_support::db::install_draft_graph(&mut conn);
        let source = Uuid::new_v4();
        let destination = Uuid::new_v4();
        let brainstorm = Uuid::new_v4();
        let act = Uuid::new_v4();
        let link = json!([{"relation":"part_of","targets":[{"document_id":source}]}]);
        let mut create = |id, kind, meta| {
            let payload = serde_json::from_value(json!({
                "doc_type":kind,"title":"Test draft","body_md":"Original notes",
                "host_id":1,"submitted_by":7,"status":"draft","meta":meta
            }))
            .unwrap();
            DraftService::create_draft_with_id(&mut conn, &payload, Some(id)).unwrap()
        };
        for id in [source, destination] {
            create(id, "experiment", json!({"workflow_version":2}));
        }
        let source_row = create(
            brainstorm,
            "brainstorm",
            json!({"links":link,"items":[{"id":"action","title":"Watch birds"}],"notes":"Keep these notes"}),
        );
        let act_row = create(
            act,
            "act",
            json!({"links":link,"brainstorm_item_id":"action","plan":{"duration":"15","done":true,"reflection":"Saw a heron"}}),
        );
        let revision = Uuid::parse_str(
            &draft_revisions::metadata(&mut conn, source_row.id)
                .unwrap()
                .revision_id,
        )
        .unwrap();
        drop(conn);

        let data = web::Data::new(AppState {
            db_pool: pool,
            hb: Arc::new(handlebars::Handlebars::new()),
            settings: Default::default(),
            rate_limiter: Default::default(),
        });
        let host = HostContext(std::rc::Rc::new(HostInfo {
            id: 1,
            slug: "test".into(),
            host_name: "example.org".into(),
            display_name: "Test".into(),
            base_url: "https://example.org".into(),
        }));
        let member = || auth(7, 1, MemberRole::Member);
        let admin = || auth(8, 1, MemberRole::Admin);
        let transfer = |copy_id| {
            web::Json(TransferAction {
                source,
                destination,
                item_id: "action".into(),
                expected_brainstorm: revision,
                copy_id,
            })
        };
        let copy_id = Uuid::new_v4();
        for _ in 0..2 {
            assert_eq!(
                transfer_action(
                    data.clone(),
                    host.clone(),
                    member(),
                    transfer(Some(copy_id))
                )
                .await
                .unwrap()
                .status(),
                204
            );
        }
        assert_eq!(
            transfer_action(data.clone(), host.clone(), member(), transfer(None))
                .await
                .unwrap()
                .status(),
            204
        );
        assert!(
            transfer_action(data.clone(), host.clone(), member(), transfer(None))
                .await
                .is_err()
        );
        let mut conn = data.db_conn().unwrap();
        let moved = get_draft(&mut conn, act_row.id).unwrap();
        assert!(super::super::experiment_viewer::belongs(
            &moved,
            &destination.to_string()
        ));
        assert_eq!(moved.meta.unwrap().0["plan"]["reflection"], "Saw a heron");
        assert_eq!(
            get_draft(&mut conn, source_row.id).unwrap().body_md,
            "Keep these notes"
        );
        let target_id = stable_workflow_id(&format!("experiment-workflow:{destination}:brainstorm"));
        let target_row = draft_revisions::document_head(&mut conn, &target_id.to_string()).unwrap();
        let target = get_draft(&mut conn, target_row).unwrap();
        let meta = target.meta.unwrap().0;
        let items = meta["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], copy_id.to_string());
        assert_eq!(items[0]["expected_minutes"], 15);
        assert_eq!(items[1]["id"], "action");
        let target_revision = Uuid::parse_str(
            &draft_revisions::metadata(&mut conn, target_row)
                .unwrap()
                .revision_id,
        )
        .unwrap();
        drop(conn);

        let edit = || {
            web::Json(RawDraftEdit {
                meta: json!({"tags":["native"],"custom":"raw"}),
                body_md: "Edited body".into(),
                revision_id: target_revision,
            })
        };
        assert!(
            raw_draft_get(
                data.clone(),
                host.clone(),
                member(),
                web::Path::from(target_row)
            )
            .await
            .is_err()
        );
        let saved = raw_draft_save(
            data.clone(),
            host.clone(),
            admin(),
            web::Path::from(target_row),
            edit(),
        )
        .await
        .unwrap();
        let saved: Value =
            serde_json::from_slice(&actix_web::body::to_bytes(saved.into_body()).await.unwrap())
                .unwrap();
        assert_eq!(saved["meta"], edit().meta);
        assert_eq!(saved["body_md"], "Edited body");
        assert!(
            raw_draft_save(data, host, admin(), web::Path::from(target_row), edit())
                .await
                .is_err()
        );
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
        let mut draft = get_draft(&mut conn, 1).unwrap();
        for kind in [DocType::EnterWorkspace, DocType::EnterTaskNote, DocType::BrainDump, DocType::Spark, DocType::Focus, DocType::Brainstorm, DocType::Act] {
            draft.doc_type = kind;
            assert!(check_draft(&draft, &owner, 1, false).is_ok());
            assert!(check_draft(&draft, &reviewer, 1, false).is_err());
        }
    }

    #[test]
    fn enter_workspaces_cannot_be_submitted() {
        let mut conn = database();
        let mut draft = get_draft(&mut conn, 1).unwrap();
        draft.doc_type = DocType::EnterTaskNote;
        assert!(validate_submission(&draft).is_err());
        draft.doc_type = DocType::EnterWorkspace;
        assert!(matches!(validate_submission(&draft), Err(AppError::BadRequest(_))));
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
    fn spot_byline_uses_only_anonymous_or_owner_profile() {
        let mut payload: NewDraft = serde_json::from_value(json!({
            "doc_type":"experiment","title":"Park","body_md":"","submitted_by":7,
            "meta":{"journey_version":1,"experiment_id":"raft-story-enter-test-storming-the-sound","spot_anonymous":true}
        })).unwrap();
        let member = auth(7, 1, MemberRole::Member);
        for suffix in ["", "-attention", "-experience"] {
            let meta = &mut payload.meta.as_mut().unwrap().0;
            meta["experiment_id"] = json!(format!("raft-story-enter-test-storming-the-sound{suffix}"));
            meta["spot_anonymous"] = json!(true);
            set_author(&mut payload, &member, 1, None, "Jamie");
            assert_eq!(payload.author.as_deref(), Some("Anonymous"));
            payload.meta.as_mut().unwrap().0["spot_anonymous"] = json!(false);
            set_author(&mut payload, &auth(8,1,MemberRole::Reviewer), 1, Some("Anonymous"), "Other");
            assert_eq!(payload.author.as_deref(), Some("Anonymous"));
            set_author(&mut payload, &member, 1, Some("Anonymous"), "Jamie");
            assert_eq!(payload.author.as_deref(), Some("Jamie"));
        }
        payload.meta.as_mut().unwrap().0["experiment_id"] = json!("raft-story-enter-test-unrelated");
        assert_eq!(spot_anonymity(&payload, 7), None);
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
    fn reject_only_submitted_stories_and_keep_the_author_copy() {
        let mut conn = database();
        let mut new = payload();
        prepare_journey(&mut new, None).unwrap();
        let draft = DraftService::create_draft(&mut conn, &new).unwrap();
        assert!(reject_story(&mut conn, &draft, 8).is_err());
        let submitted = submit_draft(&mut conn, draft.id).unwrap();
        let mut unrelated = submitted.clone();
        unrelated.meta = None;
        assert!(reject_story(&mut conn, &unrelated, 8).is_err());
        let rejected = reject_story(&mut conn, &submitted, 8).unwrap();
        assert_eq!(rejected.status, "rejected");
        assert_eq!(rejected.reviewed_by, Some(8));
        assert!(rejected.reviewed_at.is_some());
        assert_eq!(rejected.body_md, submitted.body_md);
        assert_eq!(rejected.details, submitted.details);
        assert!(reject_story(&mut conn, &rejected, 8).is_err());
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
    fn enter_story_submits_freeform_markdown_without_legacy_sections() {
        let mut conn = database();
        let mut new = payload();
        new.details = None;
        let markdown = "A **story** with a photo.\n\n![Garden](https://example.com/photo.jpg)";
        let meta = new.meta.as_mut().unwrap().0.as_object_mut().unwrap();
        meta.insert("experiment_id".into(), json!("raft-story-enter-workspace-commit"));
        meta.insert("story_markdown".into(), json!(markdown));
        for key in ["story_exploration", "story_happened", "story_takeaway"] {
            meta.remove(key);
        }
        prepare_journey(&mut new, None).unwrap();
        let mut draft = DraftService::create_draft(&mut conn, &new).unwrap();
        assert!(validate_submission(&draft).is_ok());
        let title = std::mem::replace(&mut draft.title, "   ".into());
        assert!(validate_submission(&draft).is_err());
        draft.title = title;
        assert_eq!(draft.meta.as_ref().unwrap().0["story_markdown"], markdown);
        assert!(generate_frontmatter(&draft).contains("story_markdown:"));
        draft.meta.as_mut().unwrap().0["story_markdown"] = json!(" ");
        assert!(validate_submission(&draft).is_err());
    }

    #[test]
    fn enter_story_submission_can_defer_private_location_resolution() {
        let mut conn = database();
        for request in [
            json!({"kind":"address", "address":"123 Private Lane", "city":"Mount Vernon", "state":"WA", "precision":"nearby"}),
            json!({"kind":"address", "address":"123 Private Lane", "city":"Mount Vernon", "state":"WA", "precision":"area"}),
            json!({"kind":"intersection", "street":"Private Lane", "crossStreet":"Other Road", "city":"Mount Vernon", "state":"WA", "precision":"exact"}),
        ] {
            let mut new = payload();
            let meta = new.meta.as_mut().unwrap().0.as_object_mut().unwrap();
            meta.insert("experiment_id".into(), json!("raft-story-enter-pending-location"));
            meta.insert("story_markdown".into(), json!("A story awaiting map review"));
            meta.insert("private_story_location".into(), request.clone());
            for key in ["story_exploration", "story_happened", "story_takeaway", "location", "latitude", "longitude"] {
                meta.remove(key);
            }
            prepare_journey(&mut new, None).unwrap();
            let mut draft = DraftService::create_draft(&mut conn, &new).unwrap();
            assert!(validate_submission(&draft).is_ok());
            let submitted = submit_draft(&mut conn, draft.id).unwrap();
            assert_eq!(submitted.status, "submitted");
            assert_eq!(submitted.meta.as_ref().unwrap().0["private_story_location"], request);
            let public = generate_frontmatter(&submitted);
            assert!(!public.contains("private_story_location"));
            assert!(!public.contains("Private Lane"));
            assert!(!public.contains("latitude:"));
            assert!(approve_reviewed_draft(&mut conn, &submitted, 8, None).is_err());
            assert!(approve_draft(&mut conn, submitted.id, 8).is_err());
            let invalid = ReviewedStoryLocation { label: "Baker Ave & Main St".into(), latitude: 91.0, longitude: -122.33 };
            assert!(approve_reviewed_draft(&mut conn, &submitted, 8, Some(&invalid)).is_err());
            let reviewed = ReviewedStoryLocation { latitude: 48.421234, longitude: -122.336789, ..invalid };
            let approved = approve_reviewed_draft(&mut conn, &submitted, 8, Some(&reviewed)).unwrap();
            assert_eq!(approved.status, "approved");
            let public = generate_frontmatter(&approved);
            if request["precision"] == "area" {
                assert!(public.contains("location: Mount Vernon, WA"));
                assert!(public.contains("location_precision: area"));
                assert_eq!(approved.meta.as_ref().unwrap().0["latitude"], json!(48.42));
                assert_eq!(approved.meta.as_ref().unwrap().0["longitude"], json!(-122.34));
                assert!(!public.contains("48.421234"));
                assert!(!public.contains("-122.336789"));
            } else {
                assert!(public.contains("location: Baker Ave & Main St"));
                assert!(public.contains("latitude: 48.421234"));
                assert!(public.contains("longitude: -122.336789"));
            }
            assert!(!public.contains("Private Lane"));
            let meta = &mut draft.meta.as_mut().unwrap().0;
            meta["private_story_location"]["precision"] = json!("unknown");
            assert!(validate_submission(&draft).is_err());
        }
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
