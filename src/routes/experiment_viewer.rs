//! Read-only, explicitly selected snapshots. Private drafts/metadata never leave
//! the editing APIs. Group access requires current ledger membership in a selected role group.
use super::{RoutePath, register};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::{draft_revisions, drafts::Draft},
    types::{DocType, MemberRole},
    validator::AuthContext,
};
use actix_web::{HttpResponse, Scope, web};
use diesel::{
    prelude::*,
    sql_types::Text,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

#[derive(QueryableByName, Serialize)]
struct Section {
    #[diesel(sql_type=Text)]
    document_id: String,
    #[diesel(sql_type=Text)]
    revision_id: String,
    #[diesel(sql_type=Text)]
    audience: String,
    #[diesel(sql_type=Text)]
    title: String,
    #[diesel(sql_type=Text)]
    body: String,
    #[diesel(sql_type=Text)]
    doc_type: String,
    #[diesel(sql_type=Text)]
    #[serde(skip_serializing)]
    group_ids: String,
}
#[derive(Deserialize)]
pub(crate) struct Selection {
    pub(crate) document_id: Uuid,
    pub(crate) revision_id: Uuid,
    pub(crate) audience: String,
    #[serde(default)]
    pub(crate) group_ids: Vec<Uuid>,
}
#[derive(Deserialize)]
pub(crate) struct Publish {
    pub(crate) sections: Vec<Selection>,
}
pub(crate) fn experiment(conn: &mut SqliteConnection, id: &str, host: i32) -> Result<Draft, AppError> {
    Uuid::parse_str(id).map_err(|_| AppError::NotFound("Experiment not found".into()))?;
    let head = draft_revisions::document_head(conn, id)?;
    let draft = crate::models::drafts::get_draft(conn, head)?;
    if draft.host_id != host || draft.doc_type != DocType::Experiment || draft.status == "deleted" {
        return Err(AppError::NotFound("Experiment not found".into()));
    }
    Ok(draft)
}
pub(super) fn belongs(draft: &Draft, id: &str) -> bool {
    draft
        .meta
        .as_ref()
        .and_then(|m| m.0.get("links"))
        .and_then(|v| v.as_array())
        .is_some_and(|links| {
            links.iter().any(|link| {
                link["relation"] == "part_of"
                    && link["targets"]
                        .as_array()
                        .is_some_and(|targets| targets.iter().any(|t| t["document_id"] == id))
            })
        })
}
fn shareable(draft: &Draft) -> bool {
    matches!(
        draft.doc_type,
        DocType::Experiment
            | DocType::Interest
            | DocType::Invitation
            | DocType::Participation
            | DocType::MeetingPlan
            | DocType::ExperimentStart
            | DocType::Exploration
            | DocType::Action
            | DocType::Reflection
            | DocType::Story
            | DocType::Submission
    )
}
fn sections(conn: &mut SqliteConnection, id: &str) -> Result<Vec<Section>, AppError> {
    Ok(diesel::sql_query("SELECT document_id,revision_id,audience,title,body,doc_type,group_ids FROM experiment_view_sections WHERE experiment_id=? ORDER BY CASE WHEN document_id=experiment_id THEN 0 ELSE 1 END,doc_type,document_id")
        .bind::<Text,_>(id).load(conn)?)
}
pub(crate) async fn settings(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(&auth,host.0.id,&[MemberRole::Member,MemberRole::Reviewer,MemberRole::Admin])?;
    let mut conn = data.db_conn()?;
    let root = experiment(&mut conn, &id, host.0.id)?;
    if root.submitted_by != auth.user_id {
        return Err(AppError::NotFound("Experiment not found".into()));
    }
    use crate::schema::drafts::dsl as d;
    let drafts = d::drafts
        .filter(d::host_id.eq(host.0.id))
        .filter(d::submitted_by.eq(auth.user_id))
        .filter(d::status.ne("deleted"))
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "drafts.id IN (SELECT current_draft_id FROM draft_documents)",
        ))
        .load::<Draft>(&mut conn)?;
    let saved = sections(&mut conn, &id)?;
    let choices=drafts.into_iter().filter(|d|shareable(d)&&(d.id==root.id||belongs(d,&id))).map(|d|{
        let revision=draft_revisions::metadata(&mut conn,d.id)?;
        let published=saved.iter().find(|s|s.document_id==revision.document_id);
        Ok(json!({"document_id":revision.document_id,"revision_id":revision.revision_id,"title":d.title,"doc_type":d.doc_type.value(),"body":d.body_md,
            "group_ids":published.map(|s|serde_json::from_str::<serde_json::Value>(&s.group_ids).unwrap_or(json!([]))).unwrap_or(json!([])),"audience":published.map(|s|s.audience.as_str()).unwrap_or("private"),"updated":published.is_some_and(|s|s.revision_id!=revision.revision_id)}))
    }).collect::<Result<Vec<_>,AppError>>()?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "private, no-store"))
        .json(json!({"sections":choices,"groups":crate::models::role_groups::groups(&mut conn,&id,host.0.id)?})))
}
pub(crate) async fn publish(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    id: web::Path<String>,
    input: web::Json<Publish>,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(&auth,host.0.id,&[MemberRole::Member,MemberRole::Reviewer,MemberRole::Admin])?;
    if input.sections.len() > 100 {
        return Err(AppError::BadRequest("Choose up to 100 sections.".into()));
    }
    let mut conn = data.db_conn()?;
    conn.immediate_transaction::<_,AppError,_>(|conn|{
        let root=experiment(conn,&id,host.0.id)?;
        if root.submitted_by!=auth.user_id{return Err(AppError::NotFound("Experiment not found".into()));}
        let valid_groups=crate::models::role_groups::groups(conn,&id,host.0.id)?;
        let mut seen=std::collections::HashSet::new();
        // Validate everything before replacing the owner's selected snapshots.
        let mut snapshots=Vec::new();
        for selection in &input.sections {
            let document=selection.document_id.to_string();
            if !seen.insert(document.clone())||!matches!(selection.audience.as_str(),"private"|"group"|"public"){
                return Err(AppError::BadRequest("Choose Private, Group, or Public once for each section.".into()));
            }
            let head=draft_revisions::document_head(conn,&document)?;
            let draft=crate::models::drafts::get_draft(conn,head)?;
            if draft.host_id!=host.0.id||draft.submitted_by!=auth.user_id||draft.status=="deleted"||!shareable(&draft)||(draft.id!=root.id&&!belongs(&draft,&id)){
                return Err(AppError::NotFound("Shareable section not found".into()));
            }
            let revision=draft_revisions::metadata(conn,draft.id)?;
            if revision.revision_id!=selection.revision_id.to_string(){return Err(AppError::Conflict("A section changed. Reload the sharing choices before publishing.".into()));}
            if selection.audience=="group"&&(selection.group_ids.is_empty()||selection.group_ids.iter().any(|id|!valid_groups.iter().any(|g|g.id==id.to_string()&&g.role!="feedback"))){return Err(AppError::BadRequest("Choose at least one invitation role group for each Group section.".into()));}
            if selection.audience!="private" {
                snapshots.push((document,revision.revision_id,selection.audience.clone(),serde_json::to_string(&if selection.audience=="group"{selection.group_ids.clone()}else{vec![]}).unwrap(),draft));
            }
        }
        diesel::sql_query("DELETE FROM experiment_view_sections WHERE experiment_id=?").bind::<Text,_>(&*id).execute(conn)?;
        for(document,revision,audience,group_ids,draft)in snapshots{
            diesel::sql_query("INSERT INTO experiment_view_sections(experiment_id,document_id,revision_id,audience,title,body,doc_type,group_ids) VALUES(?,?,?,?,?,?,?,?)")
                .bind::<Text,_>(&*id).bind::<Text,_>(document).bind::<Text,_>(revision).bind::<Text,_>(audience)
                .bind::<Text,_>(draft.title).bind::<Text,_>(draft.body_md).bind::<Text,_>(draft.doc_type.value()).bind::<Text,_>(group_ids).execute(conn)?;
        }
        Ok(())
    })?;
    Ok(HttpResponse::Ok().json(json!({"saved":true,"url":format!("/view/?id={}",id)})))
}
pub(super) fn section_visible(audience: &str, group_ids: &str, owner: bool, memberships: &[String]) -> bool {
    audience == "public"
        || owner
        || (audience == "group"
            && serde_json::from_str::<Vec<String>>(group_ids)
                .unwrap_or_default()
                .iter()
                .any(|group| memberships.contains(group)))
}

pub(crate) async fn collaborations(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
) -> Result<HttpResponse, AppError> {
    crate::validator::require_role_for_host(&auth, host.0.id, &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin])?;
    let mut conn = data.db_conn()?;
    let experiments = crate::models::role_groups::collaborating_experiments(&mut conn, host.0.id, auth.user_id, None)?;
    Ok(HttpResponse::Ok().insert_header(("Cache-Control", "private, no-store")).json(experiments))
}

pub(crate) async fn view(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: Option<AuthContext>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let result=conn.transaction::<_,AppError,_>(|conn|{
        let root=experiment(conn,&id,host.0.id)?;
        let owner=auth.as_ref().is_some_and(|a|a.user_id==root.submitted_by);
        let memberships=if let Some(a)=auth.as_ref(){crate::models::role_groups::memberships(conn,&id,host.0.id,a.user_id)?}else{vec![]};
        let group=!memberships.is_empty();
        let sections=sections(conn,&id)?.into_iter().filter(|s|section_visible(&s.audience,&s.group_ids,owner,&memberships)).collect::<Vec<_>>();
        let collaboration=if let Some(a)=auth.as_ref().filter(|_|group){
            crate::models::role_groups::collaborating_experiments(conn,host.0.id,a.user_id,Some(&id))?.pop()
        }else{None};
        if sections.is_empty()&&!owner&&collaboration.is_none(){return Err(AppError::NotFound("No shared sections are available. Sign in to view sections shared with your invitation role groups.".into()));}
        #[derive(QueryableByName)]
        struct ResponseLink { #[diesel(sql_type=Text)] id:String }
        let response_share_id=diesel::sql_query("SELECT id FROM member_shares WHERE document_id=? AND host_id=? AND owner_id=? AND document_type='experiment' AND active=1")
            .bind::<Text,_>(&*id).bind::<diesel::sql_types::Integer,_>(host.0.id).bind::<diesel::sql_types::Integer,_>(root.submitted_by)
            .get_result::<ResponseLink>(conn).optional()?.map(|s|s.id);
        Ok(json!({"sections":sections,"is_owner":owner,"group_access":group,"collaboration":collaboration,"response_share_id":response_share_id}))
    })?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "private, no-store"))
        .json(result))
}
pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register(
            "experiment_collaborations",
            crate::types::method::Method::GET,
            path.as_str(),
            "collaborations",
            collaborations,
            MemberRole::Member,
        ))
        .service(register(
            "experiment_view",
            crate::types::method::Method::GET,
            path.as_str(),
            "{id}/view",
            view,
            MemberRole::Public,
        ))
        .service(register(
            "experiment_view_settings",
            crate::types::method::Method::GET,
            path.as_str(),
            "{id}/visibility",
            settings,
            MemberRole::Member,
        )
        // Same-path resources need a resource-level guard so POST can reach
        // its own handler instead of receiving this GET resource's 405.
        .guard(actix_web::guard::Get()))
        .service(register(
            "experiment_view_publish",
            crate::types::method::Method::POST,
            path.as_str(),
            "{id}/visibility",
            publish,
            MemberRole::Member,
        ))
}
