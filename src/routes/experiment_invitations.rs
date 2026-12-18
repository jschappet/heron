//! Invitation definitions are separate documents; ledger role groups own membership.
use super::{RoutePath, register};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::{
        draft_revisions,
        drafts::{Draft, NewDraft},
        role_groups as roles,
    },
    types::{DocType, MemberRole},
    validator::AuthContext,
};
use actix_web::{HttpResponse, Scope, web};
use diesel::{
    prelude::*,
    sql_types::{Integer, Text},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
fn owned(c: &mut SqliteConnection, id: &str, host: i32, user: i32) -> Result<Draft, AppError> {
    let root = super::experiment_viewer::experiment(c, id, host)?;
    if root.submitted_by != user {
        return Err(AppError::NotFound("Experiment not found".into()));
    }
    Ok(root)
}
#[derive(Deserialize)]
pub(crate) struct Save {
    pub(crate) document_id: Uuid,
    pub(crate) expected_revision: Option<Uuid>,
    pub(crate) purpose: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) description: String,
    pub(crate) image: Option<String>,
}
#[derive(QueryableByName, Serialize)]
struct Member {
    #[diesel(sql_type=Text)]
    entity_id: String,
    #[diesel(sql_type=Text)]
    name: String,
    #[diesel(sql_type=Text)]
    joined_at: String,
}
#[derive(QueryableByName, Serialize)]
struct History {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    resource_type: String,
    #[diesel(sql_type=Text)]
    timestamp: String,
    #[diesel(sql_type=Text)]
    actor: String,
    #[diesel(sql_type=Text)]
    actor_name: String,
    #[diesel(sql_type=Text)]
    details: String,
}
#[derive(QueryableByName, Serialize)]
struct Feedback {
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
#[derive(QueryableByName)]
struct Share {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    description: String,
    #[diesel(sql_type=Text)]
    image: String,
}
fn active_share(
    c: &mut SqliteConnection,
    document: &str,
    host: i32,
) -> Result<Option<Share>, AppError> {
    Ok(diesel::sql_query("SELECT id,description,image FROM member_shares WHERE document_id=? AND host_id=? AND active=1")
 .bind::<Text,_>(document).bind::<Integer,_>(host).get_result(c).optional()?)
}
pub(crate) async fn list(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let mut c = data.db_conn()?;
    owned(&mut c, &id, host.0.id, auth.user_id)?;
    let groups = roles::groups(&mut c, &id, host.0.id)?;
    let mut invitations = Vec::new();
    for group in groups {
        let head = draft_revisions::document_head(&mut c, &group.invitation_id)?;
        let draft = crate::models::drafts::get_draft(&mut c, head)?;
        if draft.status == "deleted" {
            continue;
        }
        let revision = draft_revisions::metadata(&mut c, head)?;
        let share = active_share(&mut c, &group.invitation_id, host.0.id)?;
        let members=diesel::sql_query("SELECT p.id AS entity_id,MIN(COALESCE(json_extract(u.user_details,'$.display_name'),p.name)) AS name,m.created_at AS joined_at FROM entity_relationships m JOIN entities p ON p.id=m.from_entity AND p.host_id=m.host_id LEFT JOIN entity_users eu ON eu.entity_id=p.id AND eu.status='active' LEFT JOIN users u ON u.id=eu.user_id WHERE m.to_entity=? AND m.host_id=? AND m.relationship_type='member_of' GROUP BY p.id,m.created_at ORDER BY m.created_at,p.id")
  .bind::<Text,_>(&group.id).bind::<Integer,_>(host.0.id).load::<Member>(&mut c)?;
        let history=diesel::sql_query("SELECT f.id,f.resource_type,CAST(f.timestamp AS TEXT) AS timestamp,f.from_entity AS actor,CASE WHEN a.entity_type='private_actor' THEN 'Anonymous visitor' ELSE COALESCE((SELECT COALESCE(json_extract(u.user_details,'$.display_name'),u.username) FROM entity_users eu JOIN users u ON u.id=eu.user_id WHERE eu.entity_id=f.from_entity LIMIT 1),a.name) END AS actor_name,f.details FROM flow_events f JOIN entities a ON a.id=f.from_entity AND a.host_id=f.host_id WHERE f.to_entity=? AND f.host_id=? ORDER BY f.recorded_at DESC,f.id DESC LIMIT 100")
  .bind::<Text,_>(&group.id).bind::<Integer,_>(host.0.id).load::<History>(&mut c)?;
        let responses = diesel::sql_query(
            "SELECT r.id,r.kind,r.body,r.name,r.created_at FROM member_share_responses r
             JOIN member_shares s ON s.id=r.share_id
             WHERE s.document_id=? AND s.host_id=? AND s.owner_id=? AND s.document_type='invitation'
             ORDER BY r.created_at DESC,r.id DESC",
        )
        .bind::<Text,_>(&group.invitation_id)
        .bind::<Integer,_>(host.0.id)
        .bind::<Integer,_>(auth.user_id)
        .load::<Feedback>(&mut c)?;
        invitations.push(json!({"responses":responses,"document_id":group.invitation_id,"revision_id":revision.revision_id,"group_id":group.id,"purpose":group.role,"active":group.active,"title":draft.title,"body":draft.body_md,
   "description":share.as_ref().map(|s|s.description.clone()).unwrap_or_default(),"image":share.as_ref().map(|s|s.image.clone()).unwrap_or_default(),"share_id":share.as_ref().map(|s|s.id.clone()),
   "url":share.map(|s|super::member_shares::absolute(&host.0.base_url,&format!("/api/shares/{}/preview",s.id))).transpose()?,"members":members,"history":history}));
    }
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "private, no-store"))
        .json(json!({"invitations":invitations})))
}
pub(crate) async fn save(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
    input: web::Json<Save>,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let title = input.title.trim();
    let description = input.description.trim();
    if title.is_empty()
        || title.chars().count() > 180
        || input.body.trim().is_empty()
        || input.body.len() > 100000
        || !(20..=300).contains(&description.chars().count())
    {
        return Err(AppError::BadRequest(
            "Add a title, invitation text, and a description of 20–300 characters.".into(),
        ));
    }
    let photo = super::member_shares::photo(&host.0.base_url, input.image.as_deref())?;
    let mut c = data.db_conn()?;
    let result=c.immediate_transaction::<_,AppError,_>(|c|{
  owned(c,&id,host.0.id,auth.user_id)?;
  let document=input.document_id.to_string();
  let head=draft_revisions::document_head(c,&document).optional()?;
  let draft=if let Some(head)=head {
   let old=crate::models::drafts::get_draft(c,head)?;
   let group=roles::invitation_group(c,&document,host.0.id)?.ok_or_else(||AppError::NotFound("Invitation not found".into()))?;
   if old.submitted_by!=auth.user_id||old.host_id!=host.0.id||old.doc_type!=DocType::Invitation||old.status=="deleted"||group.experiment_id!=*id{return Err(AppError::NotFound("Invitation not found".into()));}
   if Some(draft_revisions::metadata(c,head)?.revision_id)!=input.expected_revision.map(|u|u.to_string()){return Err(AppError::Conflict("This invitation changed. Reload before saving.".into()));}
   roles::ensure(c,&id,&document,host.0.id,auth.user_id,&input.purpose)?;
   let mut payload:NewDraft=serde_json::from_value(serde_json::to_value(&old).unwrap()).unwrap();payload.title=title.into();payload.body_md=input.body.clone();
   draft_revisions::append(c,head,&payload,auth.user_id,"edit")?
  }else{
   if input.expected_revision.is_some(){return Err(AppError::Conflict("Invitation not found. Reload before saving.".into()));}
   let payload:NewDraft=serde_json::from_value(json!({"doc_type":"invitation","title":title,"body_md":input.body,"submitted_by":auth.user_id,"host_id":host.0.id,"status":"draft","meta":{"workspace_version":1,"invitation":{"purpose":input.purpose},"links":[{"relation":"part_of","targets":[{"document_id":*id}]}]}})).map_err(|e|AppError::Internal(e.to_string()))?;
   diesel::insert_into(crate::schema::drafts::table).values(&payload).execute(c)?;
   let draft=crate::schema::drafts::table.order(crate::schema::drafts::id.desc()).first::<Draft>(c)?;
   draft_revisions::register_with_id(c,&draft,input.document_id)?;draft
  };
  let group=roles::ensure(c,&id,&document,host.0.id,auth.user_id,&input.purpose)?;
  let owner=crate::models::users::get_user(c,auth.user_id)?;
  let author=owner.user_details.0.get("display_name").and_then(|v|v.as_str()).unwrap_or("Experiment owner");
  let share_id=Uuid::new_v4().to_string();
  diesel::sql_query("INSERT INTO member_shares(id,host_id,owner_id,document_id,document_type,title,description,image,body,author) VALUES(?,?,?,?,'invitation',?,?,?,?,?) ON CONFLICT(host_id,owner_id,document_id) DO UPDATE SET title=excluded.title,description=excluded.description,image=excluded.image,body=excluded.body,active=1")
   .bind::<Text,_>(&share_id).bind::<Integer,_>(host.0.id).bind::<Integer,_>(auth.user_id).bind::<Text,_>(&document).bind::<Text,_>(title).bind::<Text,_>(description).bind::<Text,_>(&photo).bind::<Text,_>(&input.body).bind::<Text,_>(author).execute(c)?;
  let share=active_share(c,&document,host.0.id)?.unwrap();
  let actor=crate::services::ledger_service::LedgerService::get_user_entity_id(c,host.0.id,auth.user_id)?;
  let revision=draft_revisions::metadata(c,draft.id)?.revision_id;
  roles::event(c,&actor,&group.id,host.0.id,"invitation_published",json!({"revision_id":revision,"share_id":share.id}))?;
  Ok(json!({"document_id":document,"group_id":group.id,"share_id":share.id,"url":super::member_shares::absolute(&host.0.base_url,&format!("/api/shares/{}/preview",share.id))?}))
 })?;
    Ok(HttpResponse::Ok().json(result))
}
#[derive(QueryableByName)]
struct Open {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Integer)]
    owner_id: i32,
    #[diesel(sql_type=Text)]
    document_id: String,
    #[diesel(sql_type=Text)]
    title: String,
    #[diesel(sql_type=Text)]
    body: String,
    #[diesel(sql_type=Text)]
    description: String,
    #[diesel(sql_type=Text)]
    image: String,
    #[diesel(sql_type=Text)]
    author: String,
}
fn open(
    c: &mut SqliteConnection,
    share: &str,
    host: i32,
) -> Result<(Open, roles::Group), AppError> {
    let s=diesel::sql_query("SELECT s.id,s.owner_id,s.document_id,s.title,s.body,s.description,s.image,s.author FROM member_shares s JOIN draft_documents dd ON dd.document_id=s.document_id JOIN drafts d ON d.id=dd.current_draft_id WHERE s.id=? AND s.host_id=? AND s.active=1 AND s.document_type='invitation' AND d.host_id=s.host_id AND d.submitted_by=s.owner_id AND d.status!='deleted'")
 .bind::<Text,_>(share).bind::<Integer,_>(host).get_result::<Open>(c)?;
    let g = roles::invitation_group(c, &s.document_id, host)?
        .ok_or_else(|| AppError::NotFound("Invitation not available".into()))?;
    super::experiment_viewer::experiment(c, &g.experiment_id, host)?;
    Ok((s, g))
}
pub(crate) async fn view(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: Option<AuthContext>,
) -> Result<HttpResponse, AppError> {
    let mut c = data.db_conn()?;
    let (s, g) = open(&mut c, &id, host.0.id)?;
    let joined = if let Some(a) = auth.as_ref() {
        roles::memberships(&mut c, &g.experiment_id, host.0.id, a.user_id)?.contains(&g.id)
    } else {
        false
    };
    Ok(HttpResponse::Ok().insert_header(("Cache-Control","private, no-store")).json(json!({"id":s.id,"title":s.title,"body":s.body,"description":s.description,"image":s.image,"sender_name":s.author,"purpose":g.role,"is_sender":auth.as_ref().is_some_and(|a|a.user_id==s.owner_id),"is_recipient":true,"status":if joined{"accepted"}else{"pending"},"experiment_id":null,"following_requested":false,"response_share_id":if g.role=="feedback"{Some(s.id)}else{None},"viewer_url":if joined{Some(format!("/view/?id={}",g.experiment_id))}else{None}})))
}
pub(crate) async fn accept(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut c = data.db_conn()?;
    let result = c.immediate_transaction::<_, AppError, _>(|c| {
        let (s, g) = open(c, &id, host.0.id)?;
        if s.owner_id == auth.user_id || g.role == "feedback" {
            return Err(AppError::BadRequest(
                "Use the feedback form to respond to a feedback invitation.".into(),
            ));
        }
        crate::models::memberships::ensure_initial_membership(c, auth.user_id, host.0.id)?;
        if !crate::models::memberships::get_memberships_for_user(c, auth.user_id)?
            .iter()
            .any(|m| m.host_id == host.0.id && m.active)
        {
            return Err(AppError::Unauthorized);
        }
        roles::join(c, &g, host.0.id, auth.user_id, None)?;
        Ok(json!({"status":"accepted","viewer_url":format!("/view/?id={}",g.experiment_id)}))
    })?;
    Ok(HttpResponse::Ok().json(result))
}
pub(crate) async fn remove(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    path: web::Path<(String, String, String)>,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let (experiment, group, person) = path.into_inner();
    let mut c = data.db_conn()?;
    c.immediate_transaction::<_,AppError,_>(|c|{
  owned(c,&experiment,host.0.id,auth.user_id)?;
  if !roles::groups(c,&experiment,host.0.id)?.iter().any(|g|g.id==group){return Err(AppError::NotFound("Group not found".into()));}
  let removed=diesel::sql_query("DELETE FROM entity_relationships WHERE from_entity=? AND to_entity=? AND host_id=? AND relationship_type='member_of'")
  .bind::<Text,_>(&person).bind::<Text,_>(&group).bind::<Integer,_>(host.0.id).execute(c)?;
  if removed>0{roles::edge(c,&person,&group,host.0.id,"blocked_from")?;let actor=crate::services::ledger_service::LedgerService::get_user_entity_id(c,host.0.id,auth.user_id)?;roles::event(c,&actor,&group,host.0.id,"group_member_removed",json!({"member_entity":person}))?;}Ok(())
 })?;
    Ok(HttpResponse::Ok().json(json!({"removed":true})))
}
pub(crate) async fn close(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    path: web::Path<(String, String)>,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let (experiment, group) = path.into_inner();
    let mut c = data.db_conn()?;
    c.immediate_transaction::<_,AppError,_>(|c|{
  owned(c,&experiment,host.0.id,auth.user_id)?;
  let g=roles::groups(c,&experiment,host.0.id)?.into_iter().find(|g|g.id==group).ok_or_else(||AppError::NotFound("Group not found".into()))?;
  if g.active{
   diesel::sql_query("UPDATE entities SET details=json_set(details,'$.active',json('false')) WHERE id=? AND host_id=?").bind::<Text,_>(&group).bind::<Integer,_>(host.0.id).execute(c)?;
   diesel::sql_query("UPDATE member_shares SET active=0 WHERE document_id=? AND host_id=?").bind::<Text,_>(&g.invitation_id).bind::<Integer,_>(host.0.id).execute(c)?;
   let actor=crate::services::ledger_service::LedgerService::get_user_entity_id(c,host.0.id,auth.user_id)?;
   roles::event(c,&actor,&group,host.0.id,"invitation_closed",json!({"invitation_id":g.invitation_id}))?;
  }Ok(())
 })?;
    Ok(HttpResponse::Ok().json(json!({"closed":true})))
}
pub fn scope(path: &RoutePath) -> Scope {
    use crate::types::method::Method;
    web::scope("")
        .service(register(
            "invitation_close",
            Method::POST,
            path.as_str(),
            "experiment/{experiment}/groups/{group}/close",
            close,
            MemberRole::Member,
        ))
        .service(register(
            "invitation_definition_list",
            Method::GET,
            path.as_str(),
            "experiment/{id}",
            list,
            MemberRole::Member,
        )
        // Same-path resources need a resource-level guard so POST can reach
        // its own handler instead of receiving this GET resource's 405.
        .guard(actix_web::guard::Get()))
        .service(register(
            "invitation_definition_save",
            Method::POST,
            path.as_str(),
            "experiment/{id}",
            save,
            MemberRole::Member,
        ))
        .service(register(
            "invitation_open",
            Method::GET,
            path.as_str(),
            "{id}",
            view,
            MemberRole::Public,
        ))
        .service(register(
            "invitation_join",
            Method::POST,
            path.as_str(),
            "{id}/accept",
            accept,
            MemberRole::Public,
        ))
        .service(register(
            "invitation_member_remove",
            Method::DELETE,
            path.as_str(),
            "experiment/{experiment}/groups/{group}/members/{person}",
            remove,
            MemberRole::Member,
        ))
}
