//! Rebuildable ledger projection. Document snapshots remain authoritative.
use crate::models::{draft_revisions, drafts::Draft};
use crate::types::{DocType, JsonField};
use diesel::{
    prelude::*,
    sql_types::{Integer, Nullable, Text},
};
use serde::Serialize;
use serde_json::{Value, json};

// Legacy ledger readers are public-oriented. Owner graph reads use separate queries.
pub const PUBLIC_ENTITY: &str = "entities.id NOT IN (SELECT document_id FROM draft_documents) AND entities.entity_type NOT IN ('role_group','private_actor')";
pub const PUBLIC_FLOW: &str = "flow_events.from_entity NOT IN (SELECT document_id FROM draft_documents UNION SELECT id FROM entities WHERE entity_type IN ('role_group','private_actor')) AND flow_events.to_entity NOT IN (SELECT document_id FROM draft_documents UNION SELECT id FROM entities WHERE entity_type IN ('role_group','private_actor'))";

#[derive(Debug)]
struct Link {
    relation: String,
    group: i32,
    index: i32,
    kind: &'static str,
    target: String,
    revision: Option<String>,
    original: Value,
}

fn links(meta: Option<&JsonField>) -> Result<Vec<Link>, String> {
    let Some(value) = meta.and_then(|m| m.0.get("links")) else {
        return Ok(vec![]);
    };
    let groups = value.as_array().ok_or("links must be an array")?;
    let mut result = Vec::new();
    for (group_index, group) in groups.iter().enumerate() {
        let relation = group
            .get("relation")
            .and_then(Value::as_str)
            .ok_or("Each link needs a relation")?;
        if relation.is_empty()
            || relation.len() > 64
            || !relation
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            return Err("Relations must use lowercase letters, numbers, and underscores".into());
        }
        let targets = group
            .get("targets")
            .and_then(Value::as_array)
            .ok_or("Each link needs a targets array")?;
        if targets.is_empty() {
            return Err("A relationship must have at least one target".into());
        }
        for (index, target) in targets.iter().enumerate() {
            let object = target.as_object().ok_or("Each target must be an object")?;
            let keys = ["document_id", "entity_id", "url"];
            let present = keys
                .into_iter()
                .filter(|k| object.contains_key(*k))
                .collect::<Vec<_>>();
            if present.len() != 1 {
                return Err(
                    "Each target must name exactly one document_id, entity_id, or url".into(),
                );
            }
            let key = present[0];
            let raw = object[key]
                .as_str()
                .ok_or("Target identifiers must be strings")?;
            let (kind, id) = if key == "url" {
                let url = reqwest::Url::parse(raw)
                    .map_err(|_| "External targets must be absolute HTTP or HTTPS URLs")?;
                if !matches!(url.scheme(), "http" | "https")
                    || url.host_str().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    return Err(
                        "External targets must be HTTP or HTTPS URLs without embedded credentials"
                            .into(),
                    );
                }
                ("url", raw.to_owned())
            } else {
                let id = uuid::Uuid::parse_str(raw)
                    .map_err(|_| "Document and entity targets must use permanent UUIDs")?
                    .to_string();
                (
                    if key == "document_id" {
                        "document"
                    } else {
                        "entity"
                    },
                    id,
                )
            };
            let revision = object
                .get("target_revision_id")
                .map(|r| {
                    if kind != "document" {
                        return Err(
                            "Only document targets can specify target_revision_id".to_owned()
                        );
                    }
                    uuid::Uuid::parse_str(r.as_str().ok_or("target_revision_id must be a UUID")?)
                        .map(|u| u.to_string())
                        .map_err(|_| "target_revision_id must be a UUID".to_owned())
                })
                .transpose()?;
            result.push(Link {
                relation: relation.into(),
                group: group_index as i32,
                index: index as i32,
                kind,
                target: id,
                revision,
                original: target.clone(),
            });
        }
    }
    Ok(result)
}

pub fn validate_links(meta: Option<&JsonField>) -> Result<(), String> {
    links(meta).map(|_| ())
}
fn invalid(message: String) -> diesel::result::Error {
    diesel::result::Error::SerializationError(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message,
    )))
}

#[derive(QueryableByName)]
struct Id {
    #[diesel(sql_type=Text)]
    id: String,
}
#[derive(QueryableByName)]
struct RowId {
    #[diesel(sql_type=Integer)]
    id: i32,
}

fn ensure_node(conn: &mut SqliteConnection, draft: &Draft, document: &str) -> QueryResult<()> {
    let details = json!({"document_id":document,"doc_type":draft.doc_type}).to_string();
    let changed=diesel::sql_query("INSERT INTO entities(id,name,entity_type,host_id,created_by,details,canonical_entity_id)
        VALUES (?,?,'document',?,?,?,?) ON CONFLICT(id) DO UPDATE SET details=excluded.details
        WHERE EXISTS(SELECT 1 FROM draft_graph_nodes n WHERE n.document_id=excluded.id AND n.entity_id=excluded.id)")
        .bind::<Text,_>(document).bind::<Text,_>(format!("Document {document}"))
        .bind::<Integer,_>(draft.host_id).bind::<Text,_>(format!("user:{}",draft.submitted_by))
        .bind::<Text,_>(details).bind::<Text,_>(document).execute(conn)?;
    if changed == 0 {
        return Err(invalid(
            "Document identity conflicts with an existing ledger entity".into(),
        ));
    }
    diesel::sql_query("INSERT INTO draft_graph_nodes(document_id,entity_id) VALUES (?,?) ON CONFLICT(document_id) DO NOTHING")
        .bind::<Text,_>(document).bind::<Text,_>(document).execute(conn)?;
    Ok(())
}

fn index_revision(
    conn: &mut SqliteConnection,
    draft: &Draft,
    revision: &draft_revisions::Revision,
) -> QueryResult<()> {
    let indexed = diesel::sql_query(
        "SELECT revision_id AS id FROM draft_graph_revisions WHERE revision_id=?",
    )
    .bind::<Text, _>(&revision.revision_id)
    .get_result::<Id>(conn)
    .optional()?
    .is_some();
    if indexed {
        return Ok(());
    }
    let parsed = links(draft.meta.as_ref()).map_err(invalid)?;
    for link in parsed {
        diesel::sql_query("INSERT INTO draft_graph_links(id,revision_id,relation,group_index,target_index,target_kind,target_id,target_revision_id,target_json) VALUES (?,?,?,?,?,?,?,?,?)")
            .bind::<Text,_>(uuid::Uuid::new_v4().to_string()).bind::<Text,_>(&revision.revision_id)
            .bind::<Text,_>(&link.relation).bind::<Integer,_>(link.group).bind::<Integer,_>(link.index)
            .bind::<Text,_>(link.kind).bind::<Text,_>(&link.target).bind::<Nullable<Text>,_>(link.revision.as_deref())
            .bind::<Text,_>(link.original.to_string()).execute(conn)?;
    }
    diesel::sql_query("INSERT INTO draft_graph_revisions(revision_id) VALUES (?)")
        .bind::<Text, _>(&revision.revision_id)
        .execute(conn)?;
    Ok(())
}

fn project_edges(conn: &mut SqliteConnection, document: &str) -> QueryResult<()> {
    // Only remove edges we own; manually recorded ledger relationships survive.
    diesel::sql_query("DELETE FROM entity_relationships WHERE id IN (SELECT relationship_id FROM draft_graph_relationships WHERE source_document_id=?)")
        .bind::<Text,_>(document).execute(conn)?;
    diesel::sql_query("DELETE FROM draft_graph_relationships WHERE source_document_id=?")
        .bind::<Text, _>(document)
        .execute(conn)?;
    let candidates=diesel::sql_query("SELECT DISTINCT l.target_id AS id,l.relation,l.revision_id FROM draft_graph_links l
        JOIN draft_revision_records r ON r.revision_id=l.revision_id
        JOIN draft_documents dd ON dd.current_draft_id=r.draft_id
        JOIN drafts source ON source.id=dd.current_draft_id
        JOIN entities target ON target.id=l.target_id AND target.host_id=source.host_id
        LEFT JOIN draft_graph_nodes n ON n.entity_id=target.id
        LEFT JOIN draft_documents td ON td.document_id=n.document_id
        LEFT JOIN drafts ts ON ts.id=td.current_draft_id
        WHERE dd.document_id=? AND source.status!='deleted' AND l.target_kind IN ('document','entity')
          AND (l.target_kind!='document' OR n.document_id=l.target_id)
          AND (n.entity_id IS NULL OR ts.status!='deleted')
          AND (l.target_revision_id IS NULL OR EXISTS(SELECT 1 FROM draft_revision_records tr WHERE tr.revision_id=l.target_revision_id AND tr.document_id=l.target_id))")
        .bind::<Text,_>(document).load::<Candidate>(conn)?;
    for target in candidates {
        let id = uuid::Uuid::new_v4().to_string();
        let inserted=diesel::sql_query("INSERT INTO entity_relationships(id,from_entity,to_entity,host_id,relationship_type)
            SELECT ?,?,?,s.host_id,? FROM draft_documents d JOIN drafts s ON s.id=d.current_draft_id WHERE d.document_id=?
            ON CONFLICT(from_entity,to_entity,relationship_type) DO NOTHING")
            .bind::<Text,_>(&id).bind::<Text,_>(document).bind::<Text,_>(&target.id)
            .bind::<Text,_>(&target.relation).bind::<Text,_>(document).execute(conn)?;
        if inserted == 1 {
            diesel::sql_query("INSERT INTO draft_graph_relationships(relationship_id,source_document_id,source_revision_id) VALUES (?,?,?)")
                .bind::<Text,_>(&id).bind::<Text,_>(document).bind::<Text,_>(&target.revision_id).execute(conn)?;
        }
    }
    Ok(())
}
#[derive(QueryableByName)]
struct Candidate {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    relation: String,
    #[diesel(sql_type=Text)]
    revision_id: String,
}

/// Called inside the same transaction that saves a revision.
pub fn sync_revision(conn: &mut SqliteConnection, draft: &Draft) -> QueryResult<()> {
    if draft.doc_type == DocType::Config {
        return Ok(());
    }
    let revision = draft_revisions::metadata(conn, draft.id)?;
    ensure_node(conn, draft, &revision.document_id)?;
    index_revision(conn, draft, &revision)?;
    project_edges(conn, &revision.document_id)?;
    // Offline references resolve when their target arrives, without editing the source.
    let sources = diesel::sql_query(
        "SELECT DISTINCT d.document_id AS id FROM draft_graph_links l
        JOIN draft_revision_records r ON r.revision_id=l.revision_id
        JOIN draft_documents d ON d.current_draft_id=r.draft_id
        WHERE l.target_id=? AND l.target_kind IN ('document','entity')",
    )
    .bind::<Text, _>(&revision.document_id)
    .load::<Id>(conn)?;
    for source in sources {
        project_edges(conn, &source.id)?;
    }
    Ok(())
}

/// Older snapshots can be reindexed without modifying them. This is an index repair,
/// not an edit; malformed historical links stay in their original snapshot.
fn repair_owner(conn: &mut SqliteConnection, user: i32, host: i32) -> QueryResult<()> {
    let missing=diesel::sql_query("SELECT s.id FROM drafts s JOIN draft_revision_records r ON r.draft_id=s.id
        WHERE s.submitted_by=? AND s.host_id=? AND s.doc_type!='config' AND NOT EXISTS(SELECT 1 FROM draft_graph_revisions i WHERE i.revision_id=r.revision_id)")
        .bind::<Integer,_>(user).bind::<Integer,_>(host).load::<RowId>(conn)?;
    for row in missing {
        let snapshot: Draft = crate::schema::drafts::table.find(row.id).first(conn)?;
        let revision = draft_revisions::metadata(conn, row.id)?;
        if links(snapshot.meta.as_ref()).is_err() {
            // This immutable snapshot cannot become repairable by retrying the
            // same GET. Mark it handled without projecting malformed links.
            diesel::sql_query("INSERT OR IGNORE INTO draft_graph_revisions(revision_id) VALUES (?)")
                .bind::<Text,_>(&revision.revision_id).execute(conn)?;
            log::warn!("Skipped malformed historical graph links for revision {}", revision.revision_id);
            continue;
        }
        index_revision(conn, &snapshot, &revision)?;
        let current = crate::models::drafts::get_draft(conn, row.id)?;
        if validate_links(current.meta.as_ref()).is_ok() {
            sync_revision(conn, &current)?;
        } else {
            project_edges(conn, &revision.document_id)?;
        }
    }
    Ok(())
}

#[derive(QueryableByName, Serialize)]
pub struct GraphNode {
    #[diesel(sql_type=Text)]
    pub id: String,
    #[diesel(sql_type=Text)]
    pub title: String,
    #[diesel(sql_type=Text)]
    pub node_type: String,
    #[diesel(sql_type=Nullable<Text>)]
    pub revision_id: Option<String>,
}
#[derive(QueryableByName, Serialize)]
pub struct GraphEdge {
    #[diesel(sql_type=Text)]
    pub id: String,
    #[diesel(sql_type=Text)]
    pub from: String,
    #[diesel(sql_type=Text)]
    pub to: String,
    #[diesel(sql_type=Text)]
    pub relation: String,
    #[diesel(sql_type=Text)]
    pub source_revision_id: String,
}
#[derive(QueryableByName)]
struct ReferenceRow {
    #[diesel(sql_type=Text)]
    source: String,
    #[diesel(sql_type=Text)]
    relation: String,
    #[diesel(sql_type=Text)]
    target_json: String,
}
#[derive(Serialize)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub references: Vec<Value>,
    pub work: Vec<crate::models::flow_events::FlowEvent>,
}

/// The editing graph contains private records and stays owner-only. Experiment
/// viewers use explicitly shared snapshots through the separate visibility API.
/// Legacy ledger entities are included only when referenced and on this host.
pub fn owner_graph(conn: &mut SqliteConnection, user: i32, host: i32) -> QueryResult<Graph> {
    // Most page loads need no repairs and must remain read-only. Do the legacy
    // repair check before starting the read snapshot to avoid read-to-write upgrades.
    let missing=diesel::sql_query("SELECT s.id FROM drafts s JOIN draft_revision_records r ON r.draft_id=s.id WHERE s.submitted_by=? AND s.host_id=? AND s.doc_type!='config' AND NOT EXISTS(SELECT 1 FROM draft_graph_revisions i WHERE i.revision_id=r.revision_id) LIMIT 1")
        .bind::<Integer,_>(user).bind::<Integer,_>(host).load::<RowId>(conn)?;
    if !missing.is_empty() {
        conn.immediate_transaction(|conn|repair_owner(conn,user,host))?;
    }
    conn.transaction(|conn| {
        let mut nodes=diesel::sql_query("SELECT d.document_id AS id,s.title,s.doc_type AS node_type,r.revision_id FROM draft_documents d
            JOIN drafts s ON s.id=d.current_draft_id JOIN draft_revision_records r ON r.draft_id=s.id
            WHERE s.submitted_by=? AND s.host_id=? AND s.status!='deleted' AND s.doc_type!='config' ORDER BY d.document_id")
            .bind::<Integer,_>(user).bind::<Integer,_>(host).load::<GraphNode>(conn)?;
        let edges=diesel::sql_query("SELECT e.id,e.from_entity AS 'from',e.to_entity AS 'to',e.relationship_type AS relation,g.source_revision_id
            FROM entity_relationships e JOIN draft_graph_relationships g ON g.relationship_id=e.id
            JOIN draft_documents sd ON sd.document_id=g.source_document_id JOIN drafts s ON s.id=sd.current_draft_id
            JOIN entities target ON target.id=e.to_entity
            LEFT JOIN draft_graph_nodes tn ON tn.entity_id=target.id LEFT JOIN draft_documents td ON td.document_id=tn.document_id
            LEFT JOIN drafts ts ON ts.id=td.current_draft_id
            WHERE s.submitted_by=? AND s.host_id=? AND s.status!='deleted' AND e.host_id=s.host_id AND target.host_id=s.host_id
              AND (tn.entity_id IS NULL OR (ts.submitted_by=s.submitted_by AND ts.host_id=s.host_id AND ts.status!='deleted')) ORDER BY e.id")
            .bind::<Integer,_>(user).bind::<Integer,_>(host).load::<GraphEdge>(conn)?;
        for edge in &edges {
            if nodes.iter().any(|n|n.id==edge.to) {continue;}
            let node=diesel::sql_query("SELECT id,name AS title,entity_type AS node_type,NULL AS revision_id FROM entities WHERE id=? AND host_id=?")
                .bind::<Text,_>(&edge.to).bind::<Integer,_>(host).get_result::<GraphNode>(conn)?;
            nodes.push(node);
        }
        let references=diesel::sql_query("SELECT d.document_id AS source,l.relation,l.target_json FROM draft_graph_links l
            JOIN draft_revision_records r ON r.revision_id=l.revision_id JOIN draft_documents d ON d.current_draft_id=r.draft_id
            JOIN drafts s ON s.id=d.current_draft_id WHERE s.submitted_by=? AND s.host_id=? AND s.status!='deleted'
            ORDER BY d.document_id,l.group_index,l.target_index")
            .bind::<Integer,_>(user).bind::<Integer,_>(host).load::<ReferenceRow>(conn)?.into_iter()
            .map(|r|json!({"source":r.source,"relation":r.relation,"target":serde_json::from_str::<Value>(&r.target_json).unwrap_or(Value::Null)})).collect();
        let work_ids=diesel::sql_query("SELECT f.id FROM flow_events f JOIN draft_documents d ON d.document_id=f.to_entity
            JOIN drafts s ON s.id=d.current_draft_id JOIN entities actor ON actor.id=f.from_entity AND actor.host_id=s.host_id
            WHERE s.submitted_by=? AND s.host_id=? AND s.status!='deleted' AND f.host_id=s.host_id AND f.resource_type='work'")
            .bind::<Integer,_>(user).bind::<Integer,_>(host).load::<Id>(conn)?.into_iter().map(|r|r.id).collect::<Vec<_>>();
        let work=crate::schema::flow_events::table.filter(crate::schema::flow_events::id.eq_any(work_ids))
            .order((crate::schema::flow_events::timestamp.asc(),crate::schema::flow_events::id.asc()))
            .load::<crate::models::flow_events::FlowEvent>(conn)?;
        for event in &work {
            if nodes.iter().any(|n|n.id==event.from_entity) {continue;}
            let actor=diesel::sql_query("SELECT id,name AS title,entity_type AS node_type,NULL AS revision_id FROM entities WHERE id=? AND host_id=?")
                .bind::<Text,_>(&event.from_entity).bind::<Integer,_>(host).get_result::<GraphNode>(conn)?;
            nodes.push(actor);
        }
        Ok(Graph {nodes,edges,references,work})
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{
            draft_work,
            drafts::{NewDraft, get_draft},
        },
        services::{draft_service::DraftService, ledger_service::LedgerService},
        types::flow_query::FlowQuery,
    };
    use diesel::{
        connection::SimpleConnection,
        r2d2::{ConnectionManager, Pool},
    };

    fn database() -> (tempfile::NamedTempFile, crate::db::DbPool) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let pool = Pool::builder()
            .max_size(2)
            .build(ConnectionManager::<SqliteConnection>::new(
                file.path().to_str().unwrap(),
            ))
            .unwrap();
        {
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
            conn.batch_execute("PRAGMA foreign_keys=ON;").unwrap();
        }
        (file, pool)
    }
    fn create(conn: &mut SqliteConnection, user: i32, host: i32, meta: Value) -> Draft {
        let payload:NewDraft=serde_json::from_value(json!({"doc_type":"experiment","title":"Private project","body_md":"Private research","details":"Private notebook","submitted_by":user,"host_id":host,"meta":meta})).unwrap();
        DraftService::create_draft(conn, &payload).unwrap()
    }
    fn meta(targets: Value) -> Value {
        json!({"links":[{"relation":"grew_from","targets":targets}],"unknown":{"keep":true}})
    }
    fn document(conn: &mut SqliteConnection, draft: &Draft) -> String {
        draft_revisions::metadata(conn, draft.id)
            .unwrap()
            .document_id
    }
    fn project(conn: &mut SqliteConnection, host: i32) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        diesel::sql_query("INSERT INTO entities(id,name,entity_type,host_id,created_by,canonical_entity_id) VALUES (?,?,'project',?,'system',?)")
            .bind::<Text,_>(&id).bind::<Text,_>(format!("Community project {id}")).bind::<Integer,_>(host).bind::<Text,_>(&id).execute(conn).unwrap();
        id
    }
    fn rows(conn: &mut SqliteConnection, table: &str) -> i64 {
        #[derive(QueryableByName)]
        struct Count {
            #[diesel(sql_type=diesel::sql_types::BigInt)]
            count: i64,
        }
        diesel::sql_query(format!("SELECT count(*) AS count FROM {table}"))
            .get_result::<Count>(conn)
            .unwrap()
            .count
    }

    #[test]
    fn concurrent_graph_readers_and_revision_writers_keep_complete_histories() {
        let (file,initial_pool)=database();drop(initial_pool);
        let pool=crate::db::create_pool(file.path().to_str().unwrap()).unwrap();
        let documents={let mut c=pool.get().unwrap();vec![(7,document(&mut c,&create_for_test(&pool,7))),(8,document(&mut c,&create_for_test(&pool,8))) ]};
        let barrier=std::sync::Arc::new(std::sync::Barrier::new(4));
        let mut threads=Vec::new();
        for (user,id) in documents.clone() {
            let pool=pool.clone();let barrier=barrier.clone();
            threads.push(std::thread::spawn(move||{let mut c=pool.get().unwrap();barrier.wait();
                for n in 0..20 {
                    c.immediate_transaction::<_,diesel::result::Error,_>(|c|{
                        let head=draft_revisions::document_head(c,&id)?;let old=get_draft(c,head)?;
                        let mut payload:NewDraft=serde_json::from_value(serde_json::to_value(&old).unwrap()).unwrap();
                        payload.body_md=format!("Worker {user} revision {n}");
                        draft_revisions::append(c,head,&payload,user,"edit")?;Ok(())
                    }).unwrap();
                }
            }));
        }
        for user in [7,8] {let pool=pool.clone();let barrier=barrier.clone();
            threads.push(std::thread::spawn(move||{let mut c=pool.get().unwrap();barrier.wait();
                for _ in 0..100 {let g=owner_graph(&mut c,user,1).unwrap();assert_eq!(g.nodes.len(),1);assert!(g.nodes.iter().all(|n|n.node_type=="experiment"));}
            }));
        }
        for t in threads {t.join().unwrap();}
        let mut c=pool.get().unwrap();
        for(user,id)in documents{let head=draft_revisions::document_head(&mut c,&id).unwrap();assert_eq!(get_draft(&mut c,head).unwrap().body_md,format!("Worker {user} revision 19"));assert_eq!(draft_revisions::history(&mut c,head).unwrap().len(),21);}
    }
    fn create_for_test(pool:&crate::db::DbPool,user:i32)->Draft {create(&mut pool.get().unwrap(),user,1,json!({}))}

    #[test]
    fn indexed_graph_reads_work_on_a_read_only_connection() {
        let (_file,pool)=database();let mut c=pool.get().unwrap();
        create(&mut c,7,1,json!({}));
        c.batch_execute("PRAGMA query_only=ON;").unwrap();
        assert_eq!(owner_graph(&mut c,7,1).unwrap().nodes.len(),1);
        c.batch_execute("PRAGMA query_only=OFF;").unwrap();
    }

    #[test]
    fn migration_backfills_identity_and_lazily_projects_existing_links() {
        let mut c = SqliteConnection::establish(":memory:").unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-01-04-170231_drafts/up.sql"
        ))
        .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"
        ))
        .unwrap();
        diesel::sql_query("INSERT INTO drafts(doc_type,title,body_md,submitted_by,host_id,meta) VALUES ('idea','Existing idea','Existing body',7,1,?)")
            .bind::<Text,_>(meta(json!([{"url":"https://example.org/original","title":"Original reference"}])).to_string()).execute(&mut c).unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-11-05-000001_draft_revisions/up.sql"
        ))
        .unwrap();
        crate::test_support::db::install_draft_graph(&mut c);
        c.batch_execute("PRAGMA foreign_keys=ON;").unwrap();
        let g = owner_graph(&mut c, 7, 1).unwrap();
        assert_eq!(g.nodes.len(), 1);
        assert_eq!(g.references.len(), 1);
        assert_eq!(g.nodes[0].title, "Existing idea");
        assert_eq!(g.references[0]["target"]["title"], "Original reference");
        assert_eq!(rows(&mut c, "drafts"), 1);
        assert_eq!(rows(&mut c, "draft_graph_nodes"), 1);
        assert_eq!(draft_revisions::history(&mut c, 1).unwrap().len(), 1);
    }

    #[test]
    fn document_entities_and_multi_target_edges_are_revisioned_and_rebuildable() {
        let (_file, pool) = database();
        let mut c = pool.get().unwrap();
        let a = create(&mut c, 7, 1, json!({}));
        let aid = document(&mut c, &a);
        let b = create(&mut c, 7, 1, json!({}));
        let bid = document(&mut c, &b);
        let p = project(&mut c, 1);
        let source = create(
            &mut c,
            7,
            1,
            meta(json!([
                {"document_id":aid,"path":"../experiments/a.md","title":"A"},
                {"document_id":bid},{"entity_id":p},
                {"url":"https://example.org/research","title":"Reference","custom":"retained"}
            ])),
        );
        let sid = document(&mut c, &source);
        assert_eq!(
            sid,
            diesel::sql_query("SELECT entity_id AS id FROM draft_graph_nodes WHERE document_id=?")
                .bind::<Text, _>(&sid)
                .get_result::<Id>(&mut c)
                .unwrap()
                .id
        );
        let graph = owner_graph(&mut c, 7, 1).unwrap();
        assert_eq!(graph.nodes.len(), 4);
        assert_eq!(graph.edges.len(), 3);
        assert_eq!(graph.references.len(), 4);
        assert_eq!(graph.references[3]["target"]["custom"], "retained");
        let revision = draft_revisions::metadata(&mut c, source.id).unwrap();
        assert!(
            graph
                .edges
                .iter()
                .all(|e| e.source_revision_id == revision.revision_id)
        );
        let changed = draft_revisions::change(&mut c, source.id, Some(7), "edit", |p| {
            p.meta = Some(JsonField(meta(json!([{"document_id":aid}]))))
        })
        .unwrap();
        assert_eq!(owner_graph(&mut c, 7, 1).unwrap().edges.len(), 1);
        assert_eq!(rows(&mut c, "draft_graph_nodes"), 3); // no new entity per revision
        assert_eq!(rows(&mut c, "draft_graph_links"), 5); // historical links retained
        draft_revisions::restore(&mut c, changed.id, &revision.revision_id, 7).unwrap();
        assert_eq!(owner_graph(&mut c, 7, 1).unwrap().edges.len(), 3);
        assert_eq!(rows(&mut c, "flow_events"), 0); // editing is not work
        // Rebuild the derived indexes without touching document history.
        c.batch_execute("DELETE FROM entity_relationships; DELETE FROM draft_graph_relationships; DELETE FROM draft_graph_links; DELETE FROM draft_graph_revisions;").unwrap();
        assert_eq!(owner_graph(&mut c, 7, 1).unwrap().edges.len(), 3);
        assert_eq!(
            draft_revisions::history(&mut c, source.id).unwrap().len(),
            3
        );
    }

    #[test]
    fn private_and_cross_host_targets_never_escape_into_owner_or_public_views() {
        let (_file, pool) = database();
        let mut c = pool.get().unwrap();
        let hidden = create(&mut c, 8, 1, json!({}));
        let hidden_id = document(&mut c, &hidden);
        let foreign = create(&mut c, 7, 2, json!({}));
        let foreign_id = document(&mut c, &foreign);
        let foreign_project = project(&mut c, 2);
        let source = create(
            &mut c,
            7,
            1,
            meta(json!([
                {"document_id":hidden_id},{"document_id":foreign_id},{"entity_id":foreign_project}
            ])),
        );
        let sid = document(&mut c, &source);
        let graph = owner_graph(&mut c, 7, 1).unwrap();
        assert_eq!(graph.nodes.len(), 1);
        assert_eq!(graph.nodes[0].id, sid);
        assert!(graph.edges.is_empty());
        assert_eq!(graph.references.len(), 3); // only the author's own opaque references
        let other = owner_graph(&mut c, 8, 1).unwrap();
        assert_eq!(other.nodes.len(), 1);
        assert!(other.edges.is_empty());
        assert!(LedgerService::get_entities(&mut c, 1).unwrap().is_empty());
        assert!(LedgerService::get_entity(&mut c, &sid).is_err());
        assert!(
            LedgerService::get_canonical_map(&mut c, vec![uuid::Uuid::parse_str(&sid).unwrap()])
                .unwrap()
                .is_empty()
        );
        assert!(crate::models::entities::get_entity(&mut c, &hidden_id).is_err());
        assert_eq!(rows(&mut c, "entity_relationships"), 1); // same-host private edge exists internally only
        assert!(LedgerService::merge_entities(&mut c, &sid, &hidden_id, 1, 7).is_err());
    }

    #[test]
    fn offline_links_resolve_on_arrival_and_disconnect_on_deletion() {
        let (_file, pool) = database();
        let mut c = pool.get().unwrap();
        let later = uuid::Uuid::new_v4();
        let source = create(
            &mut c,
            7,
            1,
            meta(json!([{"document_id":later,"path":"later.md"}])),
        );
        assert!(owner_graph(&mut c, 7, 1).unwrap().edges.is_empty());
        let payload:NewDraft=serde_json::from_value(json!({"doc_type":"idea","title":"Offline idea","body_md":"Text","submitted_by":7,"host_id":1})).unwrap();
        let target = DraftService::create_draft_with_id(&mut c, &payload, Some(later)).unwrap();
        assert_eq!(owner_graph(&mut c, 7, 1).unwrap().edges.len(), 1);
        assert_eq!(
            draft_revisions::history(&mut c, source.id).unwrap().len(),
            1
        );
        crate::models::drafts::delete_drafts(&mut c, &[target.id], 1).unwrap();
        assert!(owner_graph(&mut c, 7, 1).unwrap().edges.is_empty());
        assert_eq!(owner_graph(&mut c, 7, 1).unwrap().references.len(), 1);
    }

    #[test]
    fn malformed_graph_data_rolls_back_the_entire_save() {
        let (_file, pool) = database();
        let mut c = pool.get().unwrap();
        let source = create(&mut c, 7, 1, json!({}));
        let invalid_links =
            json!({"links":[{"relation":"grew_from","targets":[{"document_id":"not-a-uuid"}]}]});
        assert!(validate_links(Some(&JsonField(invalid_links.clone()))).is_err());
        assert!(
            draft_revisions::change(&mut c, source.id, Some(7), "edit", |p| p.meta =
                Some(JsonField(invalid_links)))
            .is_err()
        );
        assert_eq!(rows(&mut c, "drafts"), 1);
        assert_eq!(rows(&mut c, "draft_graph_nodes"), 1);
        assert_eq!(get_draft(&mut c, source.id).unwrap().id, source.id);
        for invalid in [
            json!({"links":"bad"}),
            meta(json!([{"url":"javascript:alert(1)"}])),
            meta(json!([{"url":"https://user:secret@example.org/"}])),
            meta(json!([{"url":"https://example.org/","document_id":uuid::Uuid::new_v4()}])),
            json!({"links":[{"relation":"grew_from","targets":[]}]}),
        ] {
            assert!(validate_links(Some(&JsonField(invalid))).is_err());
        }
    }

    #[test]
    fn exact_revision_targets_are_checked_against_the_target_document() {
        let (_file, pool) = database();
        let mut c = pool.get().unwrap();
        let a = create(&mut c, 7, 1, json!({}));
        let aid = document(&mut c, &a);
        let ar = draft_revisions::metadata(&mut c, a.id).unwrap();
        let b = create(&mut c, 7, 1, json!({}));
        let br = draft_revisions::metadata(&mut c, b.id).unwrap();
        create(
            &mut c,
            7,
            1,
            meta(json!([
                {"document_id":aid,"target_revision_id":ar.revision_id},
                {"document_id":aid,"target_revision_id":br.revision_id},
            ])),
        );
        let g = owner_graph(&mut c, 7, 1).unwrap();
        assert_eq!(g.edges.len(), 1);
        assert_eq!(g.references.len(), 2);
    }

    #[test]
    fn completed_act_records_duration_on_the_completion_revision() {
        let (_file, pool) = database();
        let domain = crate::domains::draft_domain::DraftDomain::new(pool.clone());
        let mut payload: NewDraft = serde_json::from_value(json!({
            "doc_type": "act", "title": "Watch birds", "body_md": "Try it twice",
            "submitted_by": 7, "host_id": 1,
            "meta": {"plan": {"done": false, "duration": "15"}}
        })).unwrap();
        let planned = domain.create_draft(&payload).unwrap();
        let mut conn = pool.get().unwrap();
        assert!(draft_work::list(&mut conn, planned.id, 7, 1).unwrap().is_empty());

        payload.meta.as_mut().unwrap().0["plan"]["done"] = json!(true);
        let completed = conn.immediate_transaction::<_, crate::errors::app_error::AppError, _>(|conn| {
            let saved = draft_revisions::append(conn, planned.id, &payload, 7, "edit")?;
            draft_work::record_act_completion(conn, Some(&planned), &saved)?;
            Ok(saved)
        }).unwrap();
        let revision = draft_revisions::metadata(&mut conn, completed.id).unwrap();
        payload.meta.as_mut().unwrap().0["plan"]["reflection"] = json!("I noticed two wrens.");
        let reviewed = draft_revisions::append(&mut conn, completed.id, &payload, 7, "edit").unwrap();
        draft_work::record_act_completion(&mut conn, Some(&completed), &reviewed).unwrap();
        let entries = draft_work::list(&mut conn, reviewed.id, 7, 1).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].details.0["revision_id"], revision.revision_id);
        assert_eq!(entries[0].details.0["details"]["duration_minutes"], 15);
        assert_eq!(entries[0].quantity_value, 0.25);
        assert!(draft_work::markdown(&mut conn, reviewed.id, 7, 1).unwrap()
            .contains("For how long: 15 minutes"));
        drop(conn);

        let created_done = domain.create_draft(&payload).unwrap();
        let mut conn = pool.get().unwrap();
        assert_eq!(draft_work::list(&mut conn, created_done.id, 7, 1).unwrap().len(), 1);
        drop(conn);

        for invalid in ["", "0", "-5", "1.5", "15 minutes"] {
            payload.meta.as_mut().unwrap().0["plan"]["duration"] = json!(invalid);
            assert!(matches!(
                domain.create_draft(&payload),
                Err(crate::errors::app_error::AppError::BadRequest(_))
            ));
        }
        let mut conn = pool.get().unwrap();
        assert_eq!(rows(&mut conn, "draft_documents"), 2);
        assert_eq!(rows(&mut conn, "flow_events"), 2);
    }

    #[test]
    fn explicit_work_is_private_revision_linked_idempotent_and_portable() {
        let (_file, pool) = database();
        let mut c = pool.get().unwrap();
        let source = create(&mut c, 7, 1, json!({}));
        let sid = document(&mut c, &source);
        let revision = draft_revisions::metadata(&mut c, source.id).unwrap();
        assert_eq!(rows(&mut c, "flow_events"), 0);
        let mut input:draft_work::RecordWork=serde_json::from_value(json!({"event_id":uuid::Uuid::new_v4(),"revision_id":revision.revision_id,
            "occurred_at":"2026-11-05T12:00:00Z","description":"Called a local gardener","hours":0.5,"activity":"research","details":{"questions":["Compost sources?"]}})).unwrap();
        let event = draft_work::record(&mut c, source.id, 7, 1, &input).unwrap();
        assert_eq!(event.to_entity, sid);
        assert_eq!(event.details.0["revision_id"], revision.revision_id);
        assert_eq!(
            draft_work::record(&mut c, source.id, 7, 1, &input)
                .unwrap()
                .id,
            event.id
        );
        assert_eq!(rows(&mut c, "flow_events"), 1);
        draft_revisions::change(&mut c, source.id, Some(7), "edit", |p| {
            p.body_md = "Later notes".into()
        })
        .unwrap();
        assert_eq!(
            draft_work::record(&mut c, source.id, 7, 1, &input)
                .unwrap()
                .id,
            event.id
        );
        assert!(draft_work::list(&mut c, source.id, 8, 1).is_err());
        assert!(draft_work::list(&mut c, source.id, 7, 2).is_err());
        input.description = "Different work".into();
        assert!(matches!(
            draft_work::record(&mut c, source.id, 7, 1, &input),
            Err(crate::errors::app_error::AppError::Conflict(_))
        ));
        assert_eq!(rows(&mut c, "flow_events"), 1);
        let exported = draft_work::markdown(&mut c, source.id, 7, 1).unwrap();
        let front = exported.split("---\n").nth(1).unwrap();
        let parsed: Value = serde_yaml::from_str(front).unwrap();
        assert_eq!(parsed["document_id"], sid);
        assert_eq!(parsed["entries"][0]["id"], event.id);
        assert!(exported.contains("Called a local gardener"));
        let graph = owner_graph(&mut c, 7, 1).unwrap();
        assert_eq!(graph.work.len(), 1);
        assert!(graph.nodes.iter().any(|n| n.id == event.from_entity));
        assert!(owner_graph(&mut c, 8, 1).unwrap().work.is_empty());
        let public = LedgerService::get_flow_events(&mut c, FlowQuery::new(1)).unwrap();
        assert!(public.0.is_empty());
        assert!(public.1.is_empty());
        assert!(public.2.is_empty());
        assert!(LedgerService::get_inflows(&mut c, &sid).unwrap().is_empty());
        assert!(
            crate::models::flow_events::get_flows_for_entity(&mut c, &sid)
                .unwrap()
                .is_empty()
        );
        assert!(
            LedgerService::get_flow_events(
                &mut c,
                FlowQuery::new(1).entity(uuid::Uuid::parse_str(&sid).unwrap())
            )
            .is_err()
        );
        // Existing public project contributions still work, including pagination.
        let p = project(&mut c, 1);
        let normal = crate::models::flow_events::NewFlowEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp: chrono::Utc::now().naive_utc(),
            recorded_at: chrono::Utc::now().naive_utc(),
            from_entity: event.from_entity.clone(),
            to_entity: p.clone(),
            host_id: 1,
            resource_type: "volunteer".into(),
            quantity_value: 1.0,
            quantity_unit: "hours".into(),
            notes: None,
            details: JsonField(json!({})),
            created_by: event.from_entity.clone(),
        };
        LedgerService::create_flow_event(&mut c, normal).unwrap();
        let mut query = FlowQuery::new(1);
        query.limit = Some(1);
        let public = LedgerService::get_flow_events(&mut c, query).unwrap();
        assert_eq!(public.0.len(), 1);
        assert!(public.1.iter().all(|e| e.id != sid));
        let injected = crate::models::flow_events::NewFlowEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp: chrono::Utc::now().naive_utc(),
            recorded_at: chrono::Utc::now().naive_utc(),
            from_entity: event.from_entity.clone(),
            to_entity: sid.clone(),
            host_id: 1,
            resource_type: "work".into(),
            quantity_value: 1.0,
            quantity_unit: "count".into(),
            notes: None,
            details: JsonField(json!({})),
            created_by: event.from_entity,
        };
        let allowed = crate::models::flow_events::NewFlowEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp: injected.timestamp,
            recorded_at: injected.recorded_at,
            from_entity: injected.from_entity.clone(),
            to_entity: p,
            host_id: 1,
            resource_type: "volunteer".into(),
            quantity_value: 1.0,
            quantity_unit: "hours".into(),
            notes: None,
            details: JsonField(json!({})),
            created_by: injected.created_by.clone(),
        };
        assert!(LedgerService::save_all_flow_events(&mut c, vec![allowed, injected]).is_err());
        assert_eq!(rows(&mut c, "flow_events"), 2); // the earlier allowed event rolls back too
        let foreign = create(&mut c, 7, 1, json!({}));
        input.event_id = uuid::Uuid::new_v4();
        input.revision_id = uuid::Uuid::parse_str(
            &draft_revisions::metadata(&mut c, foreign.id)
                .unwrap()
                .revision_id,
        )
        .unwrap();
        assert!(draft_work::record(&mut c, source.id, 7, 1, &input).is_err());
        input.hours = Some(f32::NAN);
        assert!(matches!(
            draft_work::record(&mut c, source.id, 7, 1, &input),
            Err(crate::errors::app_error::AppError::BadRequest(_))
        ));
        assert_eq!(rows(&mut c, "flow_events"), 2);
    }
}
