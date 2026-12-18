CREATE TABLE experiment_view_sections (
 experiment_id TEXT NOT NULL REFERENCES draft_documents(document_id),
 document_id TEXT NOT NULL REFERENCES draft_documents(document_id),
 revision_id TEXT NOT NULL REFERENCES draft_revision_records(revision_id),
 audience TEXT NOT NULL CHECK(audience IN ('group','public')),
 title TEXT NOT NULL,
 body TEXT NOT NULL,
 doc_type TEXT NOT NULL,
 PRIMARY KEY(experiment_id,document_id)
);
