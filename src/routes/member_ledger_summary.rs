//! Site-wide aggregates intentionally contain no record identities or free-text fields.
use super::{RoutePath, register};
use crate::types::method::Method;
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    types::MemberRole,
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpResponse, web};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Text},
};
use serde::Serialize;
#[derive(QueryableByName, Serialize)]
pub struct SummaryNode {
    #[diesel(sql_type=Text)]
    pub id: String,
    #[diesel(sql_type=BigInt)]
    pub count: i64,
}
#[derive(QueryableByName, Serialize)]
pub struct SummaryLink {
    #[diesel(sql_type=Text)]
    pub source: String,
    #[diesel(sql_type=Text)]
    pub target: String,
    #[diesel(sql_type=Text)]
    pub relation: String,
    #[diesel(sql_type=Text)]
    pub kind: String,
    #[diesel(sql_type=BigInt)]
    pub count: i64,
}
#[derive(Serialize)]
pub struct Summary {
    pub nodes: Vec<SummaryNode>,
    pub links: Vec<SummaryLink>,
    pub entity_count: i64,
    pub relationship_count: i64,
    pub event_count: i64,
}
const NODES:&str="WITH scoped_nodes AS (
 SELECT e.id,CASE
 WHEN dd.document_id IS NOT NULL THEN CASE WHEN d.doc_type IN ('interest','idea','experiment','brain_dump','invitation','participation','meeting_plan','experiment_start','exploration','action','reflection','story','submission') THEN 'document:'||d.doc_type ELSE 'document:other' END
 WHEN lower(e.entity_type) IN ('person','organization','project','event','place','group','role_group') THEN lower(e.entity_type)
 ELSE 'other' END AS kind
 FROM entities e LEFT JOIN draft_documents dd ON dd.document_id=e.id LEFT JOIN drafts d ON d.id=dd.current_draft_id
 WHERE e.host_id=? AND (dd.document_id IS NULL OR (d.host_id=e.host_id AND d.status!='deleted'))
) ";
pub fn summary(conn: &mut SqliteConnection, host: i32) -> Result<Summary, AppError> {
    conn.transaction::<_,AppError,_>(|conn|{
  let nodes=diesel::sql_query(format!("{NODES} SELECT kind AS id,COUNT(*) AS count FROM scoped_nodes GROUP BY kind ORDER BY kind"))
   .bind::<diesel::sql_types::Integer,_>(host).load::<SummaryNode>(conn)?;
  let links=diesel::sql_query(format!("{NODES}
   SELECT source,target,relation,kind,COUNT(*) AS count FROM (
    SELECT s.kind AS source,t.kind AS target,CASE WHEN r.relationship_type IN ('grew_from','alongside','part_of','related_to','supports','member_of','has_invitation','invites_into','blocked_from') THEN r.relationship_type ELSE 'other_connection' END AS relation,'relationship' AS kind
    FROM entity_relationships r JOIN scoped_nodes s ON s.id=r.from_entity JOIN scoped_nodes t ON t.id=r.to_entity WHERE r.host_id=?
    UNION ALL
    SELECT s.kind AS source,t.kind AS target,CASE WHEN lower(f.resource_type) IN ('work','hours','donation','meals','usd','plants','tools','product','invitation_created','invitation_emailed','invitation_email_failed','invitation_accepted','invitation_declined','invitation_follow_requested','document_shared','document_follow_requested','document_share_revoked','role_group_created','group_member_joined','group_member_removed','invitation_published','invitation_closed','invitation_feedback_received') THEN lower(f.resource_type) ELSE 'other_activity' END AS relation,'event' AS kind
    FROM flow_events f JOIN scoped_nodes s ON s.id=f.from_entity JOIN scoped_nodes t ON t.id=f.to_entity WHERE f.host_id=?
   ) GROUP BY source,target,relation,kind ORDER BY kind,source,target,relation"))
   .bind::<diesel::sql_types::Integer,_>(host).bind::<diesel::sql_types::Integer,_>(host).bind::<diesel::sql_types::Integer,_>(host).load::<SummaryLink>(conn)?;
  let entity_count=nodes.iter().map(|n|n.count).sum();
  let relationship_count=links.iter().filter(|l|l.kind=="relationship").map(|l|l.count).sum();
  let event_count=links.iter().filter(|l|l.kind=="event").map(|l|l.count).sum();
  Ok(Summary{nodes,links,entity_count,relationship_count,event_count})
 })
}
async fn get(
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let mut conn = data.db_conn()?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "private, no-store"))
        .json(summary(&mut conn, host.0.id)?))
}
pub fn configure(cfg: &mut web::ServiceConfig, path: &RoutePath) {
    cfg.service(register(
        "member_ledger_summary",
        Method::GET,
        path.as_str(),
        "ledger-summary",
        get,
        MemberRole::Member,
    ));
}
