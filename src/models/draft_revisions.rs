//! Revision identities are separate from immutable content snapshots in drafts.
use crate::models::drafts::{Draft, NewDraft};
use diesel::{
    prelude::*,
    sql_types::{Integer, Nullable, Text},
};
use serde::Serialize;

#[derive(QueryableByName, Serialize, Debug)]
pub struct Revision {
    #[diesel(sql_type = Integer)]
    pub draft_id: i32,
    #[diesel(sql_type = Text)]
    pub document_id: String,
    #[diesel(sql_type = Text)]
    pub revision_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub previous_revision_id: Option<String>,
    #[diesel(sql_type = Integer)]
    pub revision_number: i32,
    #[diesel(sql_type = Text)]
    pub saved_at: String,
    #[diesel(sql_type = Nullable<Integer>)]
    pub saved_by: Option<i32>,
    #[diesel(sql_type = Text)]
    pub change_kind: String,
    #[diesel(sql_type = Integer)]
    pub schema_version: i32,
    #[diesel(sql_type = Nullable<Text>)]
    pub restored_from_revision_id: Option<String>,
}

pub fn metadata(conn: &mut SqliteConnection, id: i32) -> QueryResult<Revision> {
    diesel::sql_query("SELECT * FROM draft_revision_records WHERE draft_id = ?")
        .bind::<Integer, _>(id)
        .get_result(conn)
}

pub fn current_metadata_for_host(conn: &mut SqliteConnection, host: i32) -> QueryResult<Vec<Revision>> {
    diesel::sql_query("SELECT r.* FROM draft_revision_records r JOIN draft_documents d ON d.current_draft_id=r.draft_id JOIN drafts s ON s.id=r.draft_id WHERE s.host_id=?")
        .bind::<Integer,_>(host).load(conn)
}

pub fn document_head(conn: &mut SqliteConnection, document: &str) -> QueryResult<i32> {
    diesel::sql_query("SELECT current_draft_id AS id FROM draft_documents WHERE document_id=?")
        .bind::<Text,_>(document).get_result::<Head>(conn).map(|h|h.id)
}

pub fn history(conn: &mut SqliteConnection, id: i32) -> QueryResult<Vec<Revision>> {
    diesel::sql_query("SELECT * FROM draft_revision_records WHERE document_id = (SELECT document_id FROM draft_revision_records WHERE draft_id = ?) ORDER BY revision_number DESC")
 .bind::<Integer,_>(id).load(conn)
}

#[derive(QueryableByName)]
struct Head {
    #[diesel(sql_type = Integer)]
    id: i32,
}
pub fn head(conn: &mut SqliteConnection, id: i32) -> QueryResult<i32> {
    diesel::sql_query("SELECT d.current_draft_id AS id FROM draft_documents d JOIN draft_revision_records r ON r.document_id = d.document_id WHERE r.draft_id = ?")
 .bind::<Integer,_>(id).get_result::<Head>(conn).map(|h|h.id)
}

pub fn register(conn: &mut SqliteConnection, draft: &Draft) -> QueryResult<()> {
    register_with_id(conn, draft, uuid::Uuid::new_v4())
}

pub fn register_with_id(
    conn: &mut SqliteConnection,
    draft: &Draft,
    document: uuid::Uuid,
) -> QueryResult<()> {
    let document = document.to_string();
    diesel::sql_query("INSERT INTO draft_documents(document_id,current_draft_id) VALUES (?,?)")
        .bind::<Text, _>(&document)
        .bind::<Integer, _>(draft.id)
        .execute(conn)?;
    diesel::sql_query("INSERT INTO draft_revision_records(draft_id,document_id,revision_id,revision_number,saved_by,change_kind) VALUES (?,?,?,1,?,'create')")
 .bind::<Integer,_>(draft.id).bind::<Text,_>(&document).bind::<Text,_>(uuid::Uuid::new_v4().to_string())
 .bind::<Integer,_>(draft.submitted_by).execute(conn)?;
    super::draft_graph::sync_revision(conn,draft)?;
    Ok(())
}

pub fn append(
    conn: &mut SqliteConnection,
    id: i32,
    payload: &NewDraft,
    actor: i32,
    kind: &str,
) -> QueryResult<Draft> {
    let mut payload = payload.clone();
    payload.store_tags(None);
    append_revision(conn, id, &payload, actor, kind)
}

/// Store the supplied metadata verbatim while keeping the derived tag column current.
pub fn append_raw(
    conn: &mut SqliteConnection,
    id: i32,
    mut payload: NewDraft,
    actor: i32,
) -> QueryResult<Draft> {
    let raw_meta = payload.meta.clone();
    payload.store_tags(None);
    payload.meta = raw_meta;
    append_revision(conn, id, &payload, actor, "edit")
}

fn append_revision(
    conn: &mut SqliteConnection,
    id: i32,
    payload: &NewDraft,
    actor: i32,
    kind: &str,
) -> QueryResult<Draft> {
    use crate::schema::drafts;
    conn.transaction(|conn| {
 diesel::sql_query("UPDATE draft_documents SET current_draft_id = current_draft_id WHERE 0").execute(conn)?;
   let current_id = head(conn,id)?;
   if current_id != id {
       return Err(diesel::result::Error::DatabaseError(
           diesel::result::DatabaseErrorKind::SerializationFailure,
           Box::new("Draft changed; reload its current revision".to_string())));
   }
   let old = metadata(conn,current_id)?;
   let current: Draft = drafts::table.find(current_id).first(conn)?;
   let previous: NewDraft = serde_json::from_value(serde_json::to_value(&current).unwrap()).unwrap();
   if serde_json::to_value(&previous).unwrap() == serde_json::to_value(payload).unwrap() { return Ok(current); }
   diesel::insert_into(drafts::table).values(payload).execute(conn)?;
   let saved: Draft = drafts::table.order(drafts::id.desc()).first(conn)?;
   let revision_id=uuid::Uuid::new_v4().to_string();
   diesel::sql_query("INSERT INTO draft_revision_records(draft_id,document_id,revision_id,previous_revision_id,revision_number,saved_by,change_kind) VALUES (?,?,?,?,?,?,?)")
   .bind::<Integer,_>(saved.id).bind::<Text,_>(&old.document_id).bind::<Text,_>(&revision_id)
   .bind::<Text,_>(&old.revision_id).bind::<Integer,_>(old.revision_number+1).bind::<Integer,_>(actor).bind::<Text,_>(kind).execute(conn)?;
   diesel::sql_query("UPDATE draft_documents SET current_draft_id = ? WHERE document_id = ?")
   .bind::<Integer,_>(saved.id).bind::<Text,_>(&old.document_id).execute(conn)?;
   if kind == "approve" {
       diesel::sql_query("UPDATE draft_documents SET approved_revision_id = ? WHERE document_id = ?")
           .bind::<Text,_>(&revision_id).bind::<Text,_>(&old.document_id).execute(conn)?;
   } else if kind == "publish" {
       // The approved snapshot was exported before the deployment acknowledgement.
       diesel::sql_query("UPDATE draft_documents SET published_revision_id = ? WHERE document_id = ?")
           .bind::<Text,_>(&old.revision_id).bind::<Text,_>(&old.document_id).execute(conn)?;
   }
   super::draft_graph::sync_revision(conn,&saved)?;
   Ok(saved)
 })
}

pub fn change(
    conn: &mut SqliteConnection,
    id: i32,
    actor: Option<i32>,
    kind: &str,
    edit: impl FnOnce(&mut NewDraft),
) -> QueryResult<Draft> {
    conn.transaction(|conn| {
        diesel::sql_query("UPDATE draft_documents SET current_draft_id = current_draft_id WHERE 0")
            .execute(conn)?;
        let draft = crate::models::drafts::get_draft(conn, id)?;
        let mut payload: NewDraft =
            serde_json::from_value(serde_json::to_value(&draft).unwrap()).unwrap();
        edit(&mut payload);
        append(
            conn,
            draft.id,
            &payload,
            actor.unwrap_or(draft.submitted_by),
            kind,
        )
    })
}

/// Restore editable content only; current ownership and workflow stay authoritative.
pub fn restore(
    conn: &mut SqliteConnection,
    current_id: i32,
    source: &str,
    actor: i32,
) -> QueryResult<Draft> {
    conn.transaction(|conn| {
        diesel::sql_query("UPDATE draft_documents SET current_draft_id = current_draft_id WHERE 0").execute(conn)?;
        if head(conn,current_id)? != current_id {
            return Err(diesel::result::Error::DatabaseError(diesel::result::DatabaseErrorKind::SerializationFailure,
                Box::new("Draft changed; reload its current revision".to_string())));
        }
        let current = crate::models::drafts::get_draft(conn,current_id)?;
        let target = history(conn,current_id)?.into_iter().find(|r|r.revision_id==source)
            .ok_or(diesel::result::Error::NotFound)?;
        let old: Draft = crate::schema::drafts::table.find(target.draft_id).first(conn)?;
        let mut restored: NewDraft = serde_json::from_value(serde_json::to_value(old).unwrap()).unwrap();
        restored.status=Some(current.status.clone());
        restored.author=current.author;
        restored.submitted_by=Some(current.submitted_by); restored.host_id=current.host_id;
        restored.submitted_at=current.submitted_at; restored.reviewed_by=current.reviewed_by;
        restored.reviewed_at=current.reviewed_at; restored.review_notes=current.review_notes;
        let saved=append(conn,current_id,&restored,actor,"restore")?;
        if saved.id != current_id {
            diesel::sql_query("UPDATE draft_revision_records SET restored_from_revision_id = ? WHERE draft_id = ?")
                .bind::<Text,_>(&target.revision_id).bind::<Integer,_>(saved.id).execute(conn)?;
        }
        Ok(saved)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{models::drafts::*, services::draft_service::DraftService};
    use diesel::connection::SimpleConnection;
    fn database() -> SqliteConnection {
        let mut c = SqliteConnection::establish(":memory:").unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-01-04-170231_drafts/up.sql"
        ))
        .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"
        ))
        .unwrap();
        c.batch_execute("INSERT INTO drafts(doc_type,title,body_md,submitted_by,host_id,details) VALUES ('experiment','Original','Original body',7,1,'private notes');").unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-11-05-000001_draft_revisions/up.sql"
        ))
        .unwrap();
        crate::test_support::db::install_draft_graph(&mut c);
        c
    }
    #[test]
    fn migration_preserves_content_and_unknown_history() {
        let mut c = database();
        let r = metadata(&mut c, 1).unwrap();
        assert_eq!(r.revision_number, 1);
        assert_eq!(r.saved_by, None);
        assert_eq!(r.change_kind, "migration");
        uuid::Uuid::parse_str(&r.document_id).unwrap();
        assert_eq!(get_draft(&mut c, 1).unwrap().body_md, "Original body");
    }
    #[test]
    fn full_snapshots_noop_workflow_and_current_lists() {
        let mut c = database();
        let old = metadata(&mut c, 1).unwrap();
        let d = change(&mut c, 1, Some(7), "edit", |p| p.body_md = "Changed".into()).unwrap();
        assert_ne!(d.id, 1);
        assert_eq!(get_draft(&mut c, 1).unwrap().id, d.id);
        let raw: Draft = crate::schema::drafts::table.find(1).first(&mut c).unwrap();
        assert_eq!(raw.body_md, "Original body");
        assert_eq!(d.details, raw.details);
        let same = change(&mut c, 1, Some(7), "edit", |_| {}).unwrap();
        assert_eq!(same.id, d.id);
        let r = metadata(&mut c, d.id).unwrap();
        assert_eq!(r.document_id, old.document_id);
        assert_eq!(
            r.previous_revision_id.as_deref(),
            Some(old.revision_id.as_str())
        );
        submit_draft(&mut c, 1).unwrap();
        approve_draft(&mut c, 1, 8).unwrap();
        deploy_draft(&mut c, 1, 8).unwrap();
        let h = history(&mut c, 1).unwrap();
        assert_eq!(h.len(), 5);
        assert_eq!(h[0].change_kind, "publish");
        assert_eq!(h[1].saved_by, Some(8));
        assert_eq!(_get_drafts(&mut c).unwrap().len(), 1);
        delete_drafts(&mut c, &[1], 1).unwrap();
        assert_eq!(history(&mut c, 1).unwrap().len(), 6);
        assert!(_get_drafts(&mut c).unwrap().is_empty());
    }
    #[test]
    fn rollback_removes_content_and_revision_together() {
        let mut c = database();
        let result = c.transaction::<(), diesel::result::Error, _>(|c| {
            change(c, 1, Some(7), "edit", |p| p.title = "Rolled back".into())?;
            Err(diesel::result::Error::RollbackTransaction)
        });
        assert!(result.is_err());
        assert_eq!(history(&mut c, 1).unwrap().len(), 1);
        assert_eq!(get_draft(&mut c, 1).unwrap().title, "Original");
    }
    #[test]
    fn restoring_creates_a_revision_without_reviving_approval() {
        let mut c = database();
        let source = metadata(&mut c, 1).unwrap();
        let edited = change(&mut c, 1, Some(7), "edit", |p| p.body_md = "Changed".into()).unwrap();
        let restored = restore(&mut c, edited.id, &source.revision_id, 7).unwrap();
        assert_eq!(restored.body_md, "Original body");
        let r = metadata(&mut c, restored.id).unwrap();
        assert_eq!(r.restored_from_revision_id, Some(source.revision_id));
        assert_eq!(r.change_kind, "restore");
        let approved = approve_draft(&mut c, 1, 8).unwrap();
        let approved_revision = metadata(&mut c, approved.id).unwrap();
        let editable = change(&mut c, approved.id, Some(8), "request_changes", |p| {
            p.status = Some("changes_requested".into())
        })
        .unwrap();
        let restored = restore(&mut c, editable.id, &approved_revision.revision_id, 7).unwrap();
        assert_eq!(restored.status, "changes_requested");
        let other:NewDraft=serde_json::from_value(serde_json::json!({"doc_type":"story","title":"Other","body_md":"Secret","submitted_by":9,"host_id":2})).unwrap();
        let d = DraftService::create_draft(&mut c, &other).unwrap();
        let foreign = metadata(&mut c, d.id).unwrap();
        assert!(restore(&mut c, restored.id, &foreign.revision_id, 7).is_err());
    }

    #[test]
    fn event_story_requires_owned_work_set_and_canonical_publication() {
        use crate::models::event_story::validate;
        use serde_json::json;
        let mut c = database();
        let workspace = "52c12800-8162-4d00-a814-bb5c62112704";
        let publication = uuid::Uuid::parse_str("8b4d7d97-1e32-5b66-a863-8d334560a2e9").unwrap();
        let key = format!("raft-story-enter-{workspace}-storming-the-sound");
        let tree = json!({"commits":[{"id":"storming-the-sound","eventId":"storming-the-sound-01"}]});
        let p: NewDraft = serde_json::from_value(json!({"doc_type":"enter_workspace",
            "title":"Private","body_md":"","submitted_by":7,"host_id":1,"details":tree.to_string()})).unwrap();
        DraftService::create_draft_with_id(&mut c, &p, Some(workspace.parse().unwrap())).unwrap();
        let mut copy: NewDraft = serde_json::from_value(json!({"doc_type":"experiment",
            "title":"River","author":"Anonymous","body_md":"Birds","submitted_by":7,"host_id":1,
            "meta":{"experiment_id":key,"event_id":"spoofed","journey_version":1}})).unwrap();
        for (host,owner,actor,id) in [(2,7,7,publication),(1,8,8,publication),
            (1,7,8,publication),(1,7,7,uuid::Uuid::new_v4())] {
            assert!(validate(&mut c,&mut copy.meta,None,Some(id),host,owner,actor).is_err());
        }
        validate(&mut c,&mut copy.meta,None,Some(publication),1,7,7).unwrap();
        let fields = &copy.meta.as_ref().unwrap().0;
        assert_eq!(fields["event_id"],"storming-the-sound-01");
        assert_eq!(fields["source_workspace_id"],workspace);
        assert_eq!(fields["work_set_id"],"storming-the-sound");
        assert!(fields["source_workspace_revision_id"].is_string());
        let saved = DraftService::create_draft_with_id(&mut c,&copy,Some(publication)).unwrap();
        assert!(DraftService::create_draft_with_id(&mut c,&copy,Some(publication)).is_err());
        validate(&mut c,&mut copy.meta,Some(&saved),None,1,7,7).unwrap();
        assert!(validate(&mut c,&mut None,Some(&saved),None,1,7,7).is_err());
        let legacy = DraftService::create_draft(&mut c,&copy).unwrap();
        assert!(matches!(validate(&mut c,&mut copy.meta,Some(&saved),None,1,7,7),
            Err(crate::errors::app_error::AppError::Conflict(_))));
        change(&mut c,legacy.id,Some(7),"delete",|p| p.status=Some("deleted".into())).unwrap();
        validate(&mut c,&mut copy.meta,Some(&saved),None,1,7,7).unwrap();
        let source = document_head(&mut c,workspace).unwrap();
        change(&mut c,source,Some(7),"edit",|p| {
            p.details=Some(json!({"commits":[{"id":"storming-the-sound-attention"}]}).to_string());
        }).unwrap();
        assert!(validate(&mut c,&mut copy.meta,Some(&saved),None,1,7,7).is_err());
    }

    #[test]
    fn client_identity_is_preserved_and_duplicates_roll_back() {
        let mut c = database();
        let document = uuid::Uuid::new_v4();
        let p:NewDraft=serde_json::from_value(serde_json::json!({"doc_type":"story","title":"Local story","body_md":"Offline writing","submitted_by":7,"host_id":1})).unwrap();
        let d = DraftService::create_draft_with_id(&mut c, &p, Some(document)).unwrap();
        assert_eq!(
            metadata(&mut c, d.id).unwrap().document_id,
            document.to_string()
        );
        assert!(DraftService::create_draft_with_id(&mut c, &p, Some(document)).is_err());
        assert_eq!(_get_drafts(&mut c).unwrap().len(), 2);
        assert_eq!(
            crate::schema::drafts::table
                .count()
                .get_result::<i64>(&mut c)
                .unwrap(),
            2
        );
    }

    #[test]
    fn stale_writer_cannot_append_over_new_content() {
        let mut c = database();
        let old = get_draft(&mut c, 1).unwrap();
        let mut p: NewDraft = serde_json::from_value(serde_json::to_value(&old).unwrap()).unwrap();
        p.title = "First writer".into();
        append(&mut c, old.id, &p, 7, "edit").unwrap();
        p.title = "Stale writer".into();
        assert!(matches!(
            append(&mut c, old.id, &p, 7, "edit"),
            Err(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::SerializationFailure,
                _
            ))
        ));
        assert_eq!(history(&mut c, 1).unwrap().len(), 2);
        assert_eq!(get_draft(&mut c, 1).unwrap().title, "First writer");
    }

    #[test]
    fn snapshots_reject_in_place_updates_and_unsafe_rollback() {
        let mut c = database();
        assert!(
            c.batch_execute("UPDATE drafts SET body_md='overwrite' WHERE id=1")
                .is_err()
        );
        let result = c.transaction::<(), diesel::result::Error, _>(|c| {
            c.batch_execute(include_str!(
                "../../migrations/2026-11-05-000001_draft_revisions/down.sql"
            ))
        });
        assert!(result.is_err());
        assert_eq!(get_draft(&mut c, 1).unwrap().body_md, "Original body");
    }

    #[test]
    fn mixed_graph_targets_and_unknown_metadata_survive_revisions() {
        let mut c = database();
        let links = serde_json::json!([{ "relation":"grew_from", "targets":[
            {"document_id":"00000000-0000-4000-8000-000000000001", "path":"../experiments/a.md"},
            {"document_id":"00000000-0000-4000-8000-000000000002", "path":"../stories/b.md"},
            {"url":"https://example.org/research"}
        ]}]);
        let d = change(&mut c, 1, Some(7), "edit", |p| {
            p.meta = Some(crate::types::JsonField(
                serde_json::json!({"links":links,"custom_field":{"keep":true}}),
            ))
        })
        .unwrap();
        let next = change(&mut c, d.id, Some(7), "edit", |p| {
            p.title = "Another title".into()
        })
        .unwrap();
        assert_eq!(next.meta.as_ref().unwrap().0["links"], links);
        assert_eq!(next.meta.as_ref().unwrap().0["custom_field"]["keep"], true);
    }

    #[test]
    fn creation_registers_identity_and_journey_types_roundtrip() {
        let mut c = database();
        for kind in [
            "interest",
            "brain_dump",
            "invitation",
            "participation",
            "meeting_plan",
            "experiment_start",
            "enter_workspace",
            "exploration",
            "action",
            "reflection",
            "story",
            "submission",
        ] {
            let p:NewDraft=serde_json::from_value(serde_json::json!({"doc_type":kind,"title":kind,"body_md":"Text","submitted_by":7,"host_id":1})).unwrap();
            let d = DraftService::create_draft(&mut c, &p).unwrap();
            assert_eq!(d.doc_type.value(), kind);
            assert_eq!(metadata(&mut c, d.id).unwrap().revision_number, 1);
        }
    }
}
