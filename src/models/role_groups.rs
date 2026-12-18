//! Experiment roles use ledger entities and relationships. Delivery records are
//! evidence of invitation responses, never the source of viewing permissions.
use crate::{errors::app_error::AppError, services::ledger_service::LedgerService};
use diesel::{
    prelude::*,
    sql_types::{Bool, Integer, Text},
};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;
#[derive(QueryableByName, Serialize, Clone)]
pub struct Group {
    #[diesel(sql_type=Text)]
    pub id: String,
    #[diesel(sql_type=Text)]
    pub role: String,
    #[diesel(sql_type=Bool)]
    pub active: bool,
    #[diesel(sql_type=Text)]
    pub experiment_id: String,
    #[diesel(sql_type=Text)]
    pub invitation_id: String,
}
pub fn invitation_group(
    c: &mut SqliteConnection,
    invitation: &str,
    host: i32,
) -> Result<Option<Group>, AppError> {
    Ok(diesel::sql_query("SELECT g.id,COALESCE(json_extract(g.details,'$.active'),1) AS active,json_extract(g.details,'$.role') AS role,json_extract(g.details,'$.experiment_id') AS experiment_id,r.from_entity AS invitation_id FROM entities g JOIN entity_relationships r ON r.to_entity=g.id AND r.relationship_type='invites_into' WHERE r.from_entity=? AND g.host_id=? AND r.host_id=g.host_id AND g.entity_type='role_group'")
 .bind::<Text,_>(invitation).bind::<Integer,_>(host).get_result(c).optional()?)
}
pub fn ensure(
    c: &mut SqliteConnection,
    experiment: &str,
    invitation: &str,
    host: i32,
    owner: i32,
    role: &str,
) -> Result<Group, AppError> {
    if !matches!(role, "feedback" | "follow" | "collaboration" | "advisor") {
        return Err(AppError::BadRequest(
            "Choose feedback, follow, collaboration, or advisor.".into(),
        ));
    }
    if let Some(g) = invitation_group(c, invitation, host)? {
        if !g.active {
            return Err(AppError::BadRequest(
                "This invitation is closed. Create a new invitation.".into(),
            ));
        }
        if g.role != role || g.experiment_id != experiment {
            return Err(AppError::BadRequest(
                "Create a separate invitation to change its role or experiment.".into(),
            ));
        }
        return Ok(g);
    }
    let id = Uuid::new_v4().to_string();
    let actor = LedgerService::get_user_entity_id(c, host, owner)?;
    diesel::sql_query("INSERT INTO entities(id,name,entity_type,host_id,created_by,details,canonical_entity_id) VALUES(?,?,'role_group',?,?,?,?)")
 .bind::<Text,_>(&id).bind::<Text,_>(format!("{role} group {id}")).bind::<Integer,_>(host).bind::<Text,_>(&actor)
 .bind::<Text,_>(json!({"role":role,"experiment_id":experiment,"invitation_id":invitation}).to_string()).bind::<Text,_>(&id).execute(c)?;
    edge(c, experiment, invitation, host, "has_invitation")?;
    edge(c, invitation, &id, host, "invites_into")?;
    event(
        c,
        &actor,
        &id,
        host,
        "role_group_created",
        json!({"experiment_id":experiment,"invitation_id":invitation,"role":role}),
    )?;
    Ok(Group {
        id,
        active: true,
        role: role.into(),
        experiment_id: experiment.into(),
        invitation_id: invitation.into(),
    })
}
pub fn edge(
    c: &mut SqliteConnection,
    from: &str,
    to: &str,
    host: i32,
    kind: &str,
) -> Result<usize, AppError> {
    Ok(diesel::sql_query("INSERT INTO entity_relationships(id,from_entity,to_entity,host_id,relationship_type) VALUES(?,?,?,?,?) ON CONFLICT(from_entity,to_entity,relationship_type) DO NOTHING")
 .bind::<Text,_>(Uuid::new_v4().to_string()).bind::<Text,_>(from).bind::<Text,_>(to).bind::<Integer,_>(host).bind::<Text,_>(kind).execute(c)?)
}
pub fn event(
    c: &mut SqliteConnection,
    actor: &str,
    to: &str,
    host: i32,
    kind: &str,
    details: serde_json::Value,
) -> Result<(), AppError> {
    diesel::sql_query("INSERT INTO flow_events(id,from_entity,to_entity,host_id,resource_type,quantity_value,quantity_unit,created_by,details,timestamp,recorded_at) VALUES(?,?,?,?,?,1,'count',?,?,strftime('%Y-%m-%d %H:%M:%f','now'),strftime('%Y-%m-%d %H:%M:%f','now'))")
 .bind::<Text,_>(Uuid::new_v4().to_string()).bind::<Text,_>(actor).bind::<Text,_>(to).bind::<Integer,_>(host).bind::<Text,_>(kind).bind::<Text,_>(actor).bind::<Text,_>(details.to_string()).execute(c)?;
    Ok(())
}
pub fn join(
    c: &mut SqliteConnection,
    g: &Group,
    host: i32,
    user: i32,
    delivery: Option<&str>,
) -> Result<(), AppError> {
    if !g.active {
        return Err(AppError::BadRequest("This invitation is closed.".into()));
    }
    if g.role == "feedback" {
        return Ok(());
    }
    let actor = LedgerService::get_user_entity_id(c, host, user)?;
    #[derive(QueryableByName)]
    struct Blocked {
        #[diesel(sql_type=Text)]
        id: String,
    }
    if diesel::sql_query("SELECT id FROM entity_relationships WHERE from_entity=? AND to_entity=? AND host_id=? AND relationship_type='blocked_from'")
 .bind::<Text,_>(&actor).bind::<Text,_>(&g.id).bind::<Integer,_>(host).get_result::<Blocked>(c).optional()?.is_some(){return Err(AppError::BadRequest("Your membership was removed. Ask the experiment owner for a new invitation.".into()));}
    if edge(c, &actor, &g.id, host, "member_of")? > 0 {
        event(
            c,
            &actor,
            &g.id,
            host,
            "group_member_joined",
            json!({"invitation_id":g.invitation_id,"delivery_id":delivery,"role":g.role}),
        )?;
    }
    Ok(())
}
pub fn groups(
    c: &mut SqliteConnection,
    experiment: &str,
    host: i32,
) -> Result<Vec<Group>, AppError> {
    Ok(diesel::sql_query("SELECT g.id,COALESCE(json_extract(g.details,'$.active'),1) AS active,json_extract(g.details,'$.role') AS role,json_extract(g.details,'$.experiment_id') AS experiment_id,r.from_entity AS invitation_id FROM entities g JOIN entity_relationships r ON r.to_entity=g.id AND r.relationship_type='invites_into' JOIN entity_relationships x ON x.to_entity=r.from_entity AND x.relationship_type='has_invitation' WHERE x.from_entity=? AND g.host_id=? AND r.host_id=g.host_id AND x.host_id=g.host_id AND g.entity_type='role_group'")
 .bind::<Text,_>(experiment).bind::<Integer,_>(host).load(c)?)
}
pub fn memberships(
    c: &mut SqliteConnection,
    experiment: &str,
    host: i32,
    user: i32,
) -> Result<Vec<String>, AppError> {
    #[derive(QueryableByName)]
    struct Id {
        #[diesel(sql_type=Text)]
        id: String,
    }
    Ok(diesel::sql_query("SELECT DISTINCT g.id FROM entities g JOIN entity_relationships m ON m.to_entity=g.id AND m.relationship_type='member_of' JOIN entities person ON person.id=m.from_entity AND person.host_id=g.host_id JOIN entity_users eu ON eu.entity_id=person.id AND eu.status='active' WHERE g.entity_type='role_group' AND g.host_id=? AND m.host_id=g.host_id AND json_extract(g.details,'$.experiment_id')=? AND eu.user_id=? AND EXISTS(SELECT 1 FROM memberships ms WHERE ms.user_id=eu.user_id AND ms.host_id=g.host_id AND ms.active=1)")
 .bind::<Integer,_>(host).bind::<Text,_>(experiment).bind::<Integer,_>(user).load::<Id>(c)?.into_iter().map(|i|i.id).collect())
}

#[derive(QueryableByName, Serialize)]
pub struct CollaboratingExperiment {
    #[diesel(sql_type=Text)]
    pub document_id: String,
    #[diesel(sql_type=Text)]
    pub title: String,
}

pub fn collaborating_experiments(
    conn: &mut SqliteConnection,
    host: i32,
    user: i32,
    experiment: Option<&str>,
) -> Result<Vec<CollaboratingExperiment>, AppError> {
    use diesel::sql_types::Nullable;

    Ok(diesel::sql_query(
        "SELECT DISTINCT d.document_id, root.title
         FROM entities g
         JOIN entity_relationships m ON m.to_entity=g.id AND m.relationship_type='member_of' AND m.host_id=g.host_id
         JOIN entities person ON person.id=m.from_entity AND person.host_id=g.host_id
         JOIN entity_users eu ON eu.entity_id=person.id AND eu.status='active'
         JOIN draft_documents d ON d.document_id=json_extract(g.details,'$.experiment_id')
         JOIN drafts root ON root.id=d.current_draft_id AND root.host_id=g.host_id
         WHERE g.host_id=? AND g.entity_type='role_group'
           AND json_extract(g.details,'$.role')='collaboration'
           AND eu.user_id=? AND root.submitted_by<>eu.user_id
           AND root.doc_type='experiment' AND root.status<>'deleted'
           AND d.document_id=COALESCE(?,d.document_id)
           AND EXISTS (SELECT 1 FROM memberships ms WHERE ms.user_id=eu.user_id AND ms.host_id=g.host_id AND ms.active=1)
         ORDER BY root.title COLLATE NOCASE, d.document_id",
    )
    .bind::<Integer, _>(host)
    .bind::<Integer, _>(user)
    .bind::<Nullable<Text>, _>(experiment)
    .load(conn)?)
}
