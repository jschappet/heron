-- Ledger entities are a projection of document identities, not another content store.
CREATE TABLE draft_graph_nodes (
 document_id TEXT PRIMARY KEY NOT NULL REFERENCES draft_documents(document_id),
 entity_id TEXT NOT NULL UNIQUE REFERENCES entities(id)
);
CREATE TABLE draft_graph_revisions (
 revision_id TEXT PRIMARY KEY NOT NULL REFERENCES draft_revision_records(revision_id)
);
CREATE TABLE draft_graph_links (
 id TEXT PRIMARY KEY NOT NULL,
 revision_id TEXT NOT NULL REFERENCES draft_revision_records(revision_id),
 relation TEXT NOT NULL,
 group_index INTEGER NOT NULL,
 target_index INTEGER NOT NULL,
 target_kind TEXT NOT NULL CHECK(target_kind IN ('document','entity','url')),
 target_id TEXT NOT NULL,
 target_revision_id TEXT,
 target_json TEXT NOT NULL,
 UNIQUE(revision_id,group_index,target_index)
);
CREATE INDEX draft_graph_target ON draft_graph_links(target_kind,target_id);
-- Only these relationships may be rebuilt by the document projection.
CREATE TABLE draft_graph_relationships (
 relationship_id TEXT PRIMARY KEY NOT NULL REFERENCES entity_relationships(id) ON DELETE CASCADE,
 source_document_id TEXT NOT NULL REFERENCES draft_documents(document_id),
 source_revision_id TEXT NOT NULL REFERENCES draft_revision_records(revision_id)
);
CREATE INDEX draft_graph_source ON draft_graph_relationships(source_document_id);

INSERT INTO entities(id,name,entity_type,host_id,created_by,details,canonical_entity_id)
 SELECT d.document_id,'Document ' || d.document_id,'document',s.host_id,
 'user:' || s.submitted_by,
 json_object('document_id',d.document_id,'doc_type',s.doc_type),d.document_id
 FROM draft_documents d JOIN drafts s ON s.id=d.current_draft_id;
INSERT INTO draft_graph_nodes(document_id,entity_id)
 SELECT document_id,document_id FROM draft_documents;
-- Link indexes are rebuilt from snapshots by the owner graph API on first use.
