use super::{
    draft_revisions,
    drafts::{get_draft, Draft},
};
use crate::{
    errors::app_error::AppError,
    types::{DocType, JsonField},
};
use diesel::{
    sql_types::{Integer, Text},
    OptionalExtension, RunQueryDsl, SqliteConnection,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

// These three Work Sets belong to the first invitation. Give future
// occurrences their own identifiers, even if they reuse the same prompts.
const EVENT: &str = "storming-the-sound-01";
const WORK: [&str; 3] = [
    "storming-the-sound",
    "storming-the-sound-attention",
    "storming-the-sound-experience",
];

pub(crate) fn key(meta: &Option<JsonField>) -> Option<&str> {
    meta.as_ref()?.0["experiment_id"].as_str().filter(|k| {
        k.starts_with("raft-story-enter-") && WORK.iter().any(|w| k.ends_with(&format!("-{w}")))
    })
}

// Matches stableDocumentId in the member app. The document PK serializes retries.
fn publication_id(key: &str) -> Uuid {
    let mut bytes: [u8; 16] = Sha256::digest(key.as_bytes())[..16].try_into().unwrap();
    bytes[6] = (bytes[6] & 15) | 80;
    bytes[8] = (bytes[8] & 63) | 128;
    Uuid::from_bytes(bytes)
}

pub fn validate(
    conn: &mut SqliteConnection,
    meta: &mut Option<JsonField>,
    previous: Option<&Draft>,
    document: Option<Uuid>,
    host: i32,
    owner: i32,
    actor: i32,
) -> Result<(), AppError> {
    let invalid = || AppError::BadRequest("Invalid event story source or document identity".into());
    let current = key(meta);
    if let Some(old) = previous {
        if key(&old.meta) != current {
            return Err(invalid());
        }
    }
    let Some(k) = current else { return Ok(()) };
    let source = k.strip_prefix("raft-story-enter-").ok_or_else(invalid)?;
    let workspace = source.get(..36).ok_or_else(invalid)?;
    let work = source.get(37..).ok_or_else(invalid)?;
    if actor != owner
        || !WORK.contains(&work)
        || source.as_bytes()[36] != b'-'
        || Uuid::parse_str(workspace)
            .map(|v| v.to_string())
            .ok()
            .as_deref()
            != Some(workspace)
    {
        return Err(invalid());
    }
    let expected = publication_id(k);
    if let Some(old) = previous {
        if draft_revisions::metadata(conn, old.id)?.document_id != expected.to_string() {
            return Err(invalid());
        }
    } else if document != Some(expected) {
        return Err(invalid());
    }
    let id = draft_revisions::document_head(conn, workspace)
        .optional()?
        .ok_or_else(invalid)?;
    let draft = get_draft(conn, id)?;
    if draft.host_id != host
        || draft.submitted_by != owner
        || draft.doc_type != DocType::EnterWorkspace
        || draft.status == "deleted"
    {
        return Err(invalid());
    }
    // A legacy client could create the same key under an arbitrary document ID.
    // Check only live heads under the caller's immediate write transaction.
    #[derive(diesel::QueryableByName)]
    struct Duplicate {
        #[diesel(sql_type = Integer)]
        found: i32,
    }
    let duplicate = diesel::sql_query(
        "SELECT EXISTS (
        SELECT 1 FROM draft_documents d JOIN drafts p ON p.id=d.current_draft_id
        WHERE p.host_id=? AND p.submitted_by=? AND p.doc_type='experiment'
          AND p.status!='deleted' AND d.document_id!=?
          AND json_extract(CASE WHEN json_valid(p.meta) THEN p.meta END,'$.experiment_id')=?
    ) AS found",
    )
    .bind::<Integer, _>(host)
    .bind::<Integer, _>(owner)
    .bind::<Text, _>(expected.to_string())
    .bind::<Text, _>(k)
    .get_result::<Duplicate>(conn)?;
    if duplicate.found != 0 {
        return Err(AppError::Conflict(
            "Another publication already exists for this Work Set".into(),
        ));
    }
    let tree: Value =
        serde_json::from_str(draft.details.as_deref().unwrap_or("")).map_err(|_| invalid())?;
    let mut matches = tree["commits"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|c| c["id"] == work);
    let commit = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some() || commit.get("eventId").is_some_and(|v| v != EVENT) {
        return Err(invalid());
    }
    let work = work.to_owned();
    let workspace = workspace.to_owned();
    let fields = &mut meta.as_mut().ok_or_else(invalid)?.0;
    fields["source_workspace_revision_id"] =
        json!(draft_revisions::metadata(conn, id)?.revision_id);
    fields["event_id"] = json!(EVENT);
    fields["work_set_id"] = json!(work);
    fields["source_workspace_id"] = json!(workspace);
    Ok(())
}
