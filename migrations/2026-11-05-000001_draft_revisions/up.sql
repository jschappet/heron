-- Content snapshots remain in drafts. These tables identify documents and revisions.
CREATE TABLE draft_documents (
 document_id TEXT PRIMARY KEY NOT NULL,
 current_draft_id INTEGER NOT NULL UNIQUE REFERENCES drafts(id),
 approved_revision_id TEXT,
 published_revision_id TEXT,
 created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE draft_revision_records (
 draft_id INTEGER PRIMARY KEY NOT NULL REFERENCES drafts(id),
 document_id TEXT NOT NULL REFERENCES draft_documents(document_id),
 revision_id TEXT NOT NULL UNIQUE,
 previous_revision_id TEXT REFERENCES draft_revision_records(revision_id),
 revision_number INTEGER NOT NULL CHECK(revision_number > 0),
 saved_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
 saved_by INTEGER,
 change_kind TEXT NOT NULL,
 schema_version INTEGER NOT NULL DEFAULT 1,
 restored_from_revision_id TEXT REFERENCES draft_revision_records(revision_id),
 UNIQUE(document_id, revision_number)
);
-- Historical save times and actors are unknown; do not invent them.
INSERT INTO draft_documents(document_id,current_draft_id)
 SELECT lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))),id FROM drafts;
INSERT INTO draft_revision_records(draft_id,document_id,revision_id,revision_number,change_kind)
 SELECT current_draft_id,document_id,lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))),1,'migration' FROM draft_documents;
UPDATE draft_documents SET approved_revision_id = (
 SELECT revision_id FROM draft_revision_records WHERE draft_id=current_draft_id
) WHERE current_draft_id IN (SELECT id FROM drafts WHERE status IN ('approved','deployed'));
UPDATE draft_documents SET published_revision_id=approved_revision_id
 WHERE current_draft_id IN (SELECT id FROM drafts WHERE status='deployed');
CREATE INDEX draft_revision_document ON draft_revision_records(document_id,revision_number);

-- An old writer must fail rather than silently overwrite saved history.
CREATE TRIGGER immutable_draft_snapshots BEFORE UPDATE ON drafts
BEGIN
 SELECT RAISE(ABORT, 'Draft snapshots are immutable; append a new revision');
END;
