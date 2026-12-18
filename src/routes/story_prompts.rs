use actix_web::{HttpResponse, web};
use diesel::{prelude::*, sql_types::Text};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::{
        draft_revisions,
        drafts::{Draft, NewDraft},
    },
    schema::drafts,
    services::draft_service::DraftService,
    types::{DocType, JsonField, MemberRole},
    validator::{AuthContext, require_role_for_host},
};

const KEY: &str = "story-prompts";

#[derive(Serialize)]
struct Snapshot {
    #[serde(skip)]
    id: i32,
    revision: String,
    prompts: Vec<String>,
}

#[derive(Serialize)]
struct EditorState {
    draft: Option<Snapshot>,
    published: Option<Snapshot>,
}

#[derive(Deserialize)]
pub(super) struct SavePrompts {
    revision: Option<String>,
    prompts: Vec<String>,
    publish: bool,
}

fn load(
    conn: &mut SqliteConnection,
    host: i32,
    published: bool,
) -> Result<Option<Snapshot>, AppError> {
    use diesel::{dsl::sql, sql_types::Bool};

    let selection = if published {
        "drafts.id IN (
           SELECT r.draft_id FROM draft_documents d JOIN draft_revision_records r
           ON r.revision_id = d.published_revision_id AND r.document_id = d.document_id
         )"
    } else {
        "drafts.id IN (SELECT current_draft_id FROM draft_documents)"
    };
    let draft = drafts::table
        .filter(drafts::host_id.eq(host))
        .filter(drafts::doc_type.eq(DocType::Config.value()))
        .filter(drafts::title.eq(KEY))
        .filter(sql::<Bool>(selection))
        .select(Draft::as_select())
        .first(conn)
        .optional()?;
    draft
        .map(|draft| {
            let prompts = draft
                .meta
                .and_then(|meta| meta.0.get("prompts").cloned())
                .and_then(|value| serde_json::from_value(value).ok())
                .ok_or_else(|| AppError::Internal("Story prompt revision is invalid".into()))?;
            let revision = draft_revisions::metadata(conn, draft.id)?.revision_id;
            Ok(Snapshot {
                id: draft.id,
                revision,
                prompts,
            })
        })
        .transpose()
}

fn editor_state(conn: &mut SqliteConnection, host: i32) -> Result<EditorState, AppError> {
    Ok(EditorState {
        draft: load(conn, host, false)?,
        published: load(conn, host, true)?,
    })
}

fn response(body: impl Serialize) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(body)
}

pub(super) async fn published(
    data: web::Data<AppState>,
    host: HostContext,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let snapshot = load(&mut conn, host.0.id, true)?.ok_or_else(|| {
        AppError::NotFound("Publish story prompts in Manage Content before building".into())
    })?;
    Ok(response(snapshot))
}

pub(super) async fn editor(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin, MemberRole::Reviewer])?;
    let mut conn = data.db_conn()?;
    let state = conn.transaction(|conn| editor_state(conn, host.0.id))?;
    Ok(response(state))
}

pub(super) async fn save(
    data: web::Data<AppState>,
    host: HostContext,
    auth: AuthContext,
    input: web::Json<SavePrompts>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin, MemberRole::Reviewer])?;
    let mut conn = data.db_conn()?;
    let state = save_prompts(&mut conn, host.0.id, auth.user_id, input.into_inner())?;
    Ok(response(state))
}

fn save_prompts(
    conn: &mut SqliteConnection,
    host_id: i32,
    actor: i32,
    mut input: SavePrompts,
) -> Result<EditorState, AppError> {
    for prompt in &mut input.prompts {
        *prompt = prompt.trim().to_owned();
    }
    if input.prompts.is_empty() || input.prompts.iter().any(String::is_empty) {
        return Err(AppError::BadRequest(
            "Enter at least one prompt and remove any blank prompts".into(),
        ));
    }

    conn.immediate_transaction(|conn| {
        let current = load(conn, host_id, false)?;
        if input.revision.as_deref() != current.as_ref().map(|draft| draft.revision.as_str()) {
            return Err(AppError::Conflict(
                "Someone changed the prompts. Reload before saving".into(),
            ));
        }

        let mut payload = NewDraft {
            doc_type: DocType::Config.value().into(),
            title: KEY.into(),
            description: None,
            tags: None,
            author: None,
            body_md: String::new(),
            meta: Some(JsonField(json!({ "prompts": &input.prompts }))),
            status: Some("draft".into()),
            submitted_by: Some(actor),
            submitted_at: None,
            reviewed_by: None,
            reviewed_at: None,
            review_notes: None,
            details: None,
            host_id,
        };
        let saved_id = if let Some(current) = current {
            if current.prompts == input.prompts {
                current.id
            } else {
                let draft = crate::models::drafts::get_draft(conn, current.id)?;
                payload.submitted_by = Some(draft.submitted_by);
                draft_revisions::append(conn, draft.id, &payload, actor, "edit")?.id
            }
        } else {
            DraftService::create_draft(conn, &payload)?.id
        };

        if input.publish {
            let revision = draft_revisions::metadata(conn, saved_id)?;
            diesel::sql_query(
                "UPDATE draft_documents SET published_revision_id = ? WHERE document_id = ?",
            )
            .bind::<Text, _>(&revision.revision_id)
            .bind::<Text, _>(&revision.document_id)
            .execute(conn)?;
        }
        editor_state(conn, host_id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    #[test]
    fn build_reads_only_the_published_revision_for_its_host() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        for migration in [
            include_str!("../../migrations/2026-01-04-170231_drafts/up.sql"),
            include_str!("../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"),
            include_str!("../../migrations/2026-11-05-000001_draft_revisions/up.sql"),
        ] {
            conn.batch_execute(migration).unwrap();
        }
        crate::test_support::db::install_draft_graph(&mut conn);

        let input = |revision, prompt: &str, publish| SavePrompts {
            revision,
            prompts: vec![prompt.into()],
            publish,
        };
        let first = save_prompts(&mut conn, 1, 7, input(None, "First prompt", true)).unwrap();
        let first_revision = first.draft.unwrap().revision;
        let edit = save_prompts(
            &mut conn,
            1,
            8,
            input(Some(first_revision.clone()), "New prompt", false),
        )
        .unwrap();
        assert_eq!(edit.published.unwrap().revision, first_revision);
        assert_eq!(
            load(&mut conn, 1, true).unwrap().unwrap().prompts,
            ["First prompt"]
        );
        assert!(load(&mut conn, 2, true).unwrap().is_none());
        assert!(matches!(
            save_prompts(
                &mut conn,
                1,
                7,
                input(Some(first_revision), "Stale edit", true)
            ),
            Err(AppError::Conflict(_))
        ));

        let draft = edit.draft.unwrap();
        let result = save_prompts(
            &mut conn,
            1,
            8,
            input(Some(draft.revision.clone()), "New prompt", true),
        )
        .unwrap();
        assert_eq!(result.published.unwrap().revision, draft.revision);
        assert_eq!(
            load(&mut conn, 1, true).unwrap().unwrap().prompts,
            ["New prompt"]
        );
    }
}
