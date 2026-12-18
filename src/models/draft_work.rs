//! Explicit contributions associated with a document revision, stored in the ledger.
use crate::{
    errors::app_error::AppError,
    models::{
        draft_revisions,
        drafts::Draft,
        flow_events::{FlowEvent, NewFlowEvent},
    },
    services::ledger_service::LedgerService,
    types::{DocType, JsonField},
};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct RecordWork {
    pub event_id: uuid::Uuid,
    pub revision_id: uuid::Uuid,
    pub occurred_at: DateTime<Utc>,
    pub description: String,
    pub hours: Option<f32>,
    pub activity: Option<String>,
    #[serde(default)]
    pub details: Value,
}

fn act_plan(draft: &Draft) -> Option<&Value> {
    draft.meta.as_ref()?.0.get("plan")
}

pub fn record_act_completion(
    conn: &mut SqliteConnection,
    previous: Option<&Draft>,
    saved: &Draft,
) -> Result<(), AppError> {
    if saved.doc_type != DocType::Act {
        return Ok(());
    }
    let Some(plan) = act_plan(saved) else {
        return Ok(());
    };
    let previous_plan = previous.and_then(act_plan);
    let completed = plan["done"].as_bool() == Some(true)
        && previous_plan.and_then(|plan| plan["done"].as_bool()) != Some(true);
    let duration = &plan["duration"];
    let minutes = duration.as_str()
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|minutes| *minutes > 0);
    let blank = duration.is_null() || duration.as_str() == Some("");
    let changed = previous_plan.is_none_or(|plan| &plan["duration"] != duration);
    if minutes.is_none() && (completed || (changed && !blank)) {
        return Err(AppError::BadRequest("Enter the act duration in whole minutes greater than zero".into()));
    }
    let Some(minutes) = minutes.filter(|_| completed) else {
        return Ok(());
    };
    let revision = draft_revisions::metadata(conn, saved.id)?;
    let revision_id = uuid::Uuid::parse_str(&revision.revision_id)
        .map_err(|error| AppError::Internal(error.to_string()))?;
    record(conn, saved.id, saved.submitted_by, saved.host_id, &RecordWork {
        event_id: uuid::Uuid::new_v4(),
        revision_id,
        occurred_at: Utc::now(),
        description: format!("Completed act: {}", saved.title),
        hours: Some(minutes as f32 / 60.0),
        activity: Some("act_completion".into()),
        details: json!({"duration_minutes": minutes}),
    })?;
    Ok(())
}

fn owned(conn: &mut SqliteConnection, id: i32, user: i32, host: i32) -> Result<Draft, AppError> {
    let draft = crate::models::drafts::get_draft(conn, id)?;
    if draft.host_id != host || draft.submitted_by != user || draft.status == "deleted" {
        return Err(AppError::NotFound("Content not found".into()));
    }
    Ok(draft)
}

pub fn record(
    conn: &mut SqliteConnection,
    id: i32,
    user: i32,
    host: i32,
    input: &RecordWork,
) -> Result<FlowEvent, AppError> {
    if input.description.trim().is_empty() {
        return Err(AppError::BadRequest("Describe the work done".into()));
    }
    if input.hours.is_some_and(|h| !h.is_finite() || h <= 0.0) {
        return Err(AppError::BadRequest(
            "Hours must be a positive finite number".into(),
        ));
    }
    conn.transaction::<_,AppError,_>(|conn| {
        diesel::sql_query("UPDATE draft_documents SET current_draft_id=current_draft_id WHERE 0").execute(conn)?;
        let draft=owned(conn,id,user,host)?;
        let revision=draft_revisions::metadata(conn,draft.id)?;
        let revision_id=input.revision_id.to_string();
        if !draft_revisions::history(conn,draft.id)?.iter().any(|r|r.revision_id==revision_id) {
            return Err(AppError::NotFound("Revision not found".into()));
        }
        let details=json!({"document_id":revision.document_id,"revision_id":revision_id,"recorded_by":user,"activity":input.activity,"details":input.details});
        let quantity=input.hours.unwrap_or(1.0);
        let unit=if input.hours.is_some() {"hours"} else {"count"};
        let description=input.description.trim();
        let event_id=input.event_id.to_string();
        let existing=crate::schema::flow_events::table.find(&event_id).first::<FlowEvent>(conn).optional()?;
        if let Some(existing)=existing {
            if existing.host_id==host && existing.to_entity==revision.document_id && existing.resource_type=="work"
                && existing.timestamp==input.occurred_at.naive_utc() && existing.notes.as_deref()==Some(description)
                && existing.quantity_value==quantity && existing.quantity_unit==unit && existing.details.0==details {
                return Ok(existing);
            }
            return Err(AppError::Conflict("Work event identity already exists with different content".into()));
        }
        let actor=LedgerService::get_user_entity_id(conn,host,user)?;
        let event=NewFlowEvent {id:event_id,timestamp:input.occurred_at.naive_utc(),recorded_at:Utc::now().naive_utc(),
            from_entity:actor.clone(),to_entity:revision.document_id,host_id:host,resource_type:"work".into(),
            quantity_value:quantity,quantity_unit:unit.into(),notes:Some(description.into()),details:JsonField(details),created_by:actor};
        // The generic ledger write API rejects document endpoints. This owner-checked
        // path is deliberately the only contribution writer for draft documents.
        diesel::insert_into(crate::schema::flow_events::table).values(&event).execute(conn)?;
        Ok(crate::schema::flow_events::table.find(&event.id).first(conn)?)
    })
}

pub fn list(
    conn: &mut SqliteConnection,
    draft_id: i32,
    user: i32,
    host: i32,
) -> Result<Vec<FlowEvent>, AppError> {
    let draft = owned(conn, draft_id, user, host)?;
    let revision = draft_revisions::metadata(conn, draft.id)?;
    use crate::schema::flow_events::dsl::*;
    Ok(flow_events
        .filter(to_entity.eq(&revision.document_id))
        .filter(host_id.eq(host))
        .filter(resource_type.eq("work"))
        .order((timestamp.asc(), crate::schema::flow_events::id.asc()))
        .load(conn)?)
}

pub fn markdown(
    conn: &mut SqliteConnection,
    id: i32,
    user: i32,
    host: i32,
) -> Result<String, AppError> {
    let draft = owned(conn, id, user, host)?;
    let revision = draft_revisions::metadata(conn, draft.id)?;
    let entries = list(conn, id, user, host)?;
    let frontmatter=serde_yaml::to_string(&json!({"type":"work_log","document_id":revision.document_id,"schema_version":1,"entries":entries}))
        .map_err(|e|AppError::Internal(e.to_string()))?;
    let mut body = format!("---\n{frontmatter}---\n\n# Work log\n\n");
    for event in entries {
        body.push_str(&format!(
            "## {}\n\n{}\n\n",
            event.timestamp,
            event.notes.as_deref().unwrap_or("")
        ));
        if event.details.0["activity"].as_str() == Some("act_completion") {
            let details = &event.details.0["details"];
            if let Some(minutes) = details["duration_minutes"].as_u64() {
                body.push_str(&format!("For how long: {minutes} minutes\n\n"));
            } else if let Some(duration) = details["duration"].as_str() {
                body.push_str(&format!("For how long: {duration}\n\n"));
            }
        } else if event.quantity_unit == "hours" {
            body.push_str(&format!("Time: {} hours\n\n", event.quantity_value));
        }
    }
    Ok(body)
}
