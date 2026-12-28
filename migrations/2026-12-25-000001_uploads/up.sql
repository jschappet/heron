-- The host and owner come from the authenticated request, never the filename.
CREATE TABLE uploads (
    id TEXT PRIMARY KEY NOT NULL,
    host_id INTEGER NOT NULL REFERENCES hosts(id),
    uploaded_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
    uploaded_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    original_filename TEXT NOT NULL,
    file_path TEXT NOT NULL UNIQUE,
    content_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK(size_bytes >= 0),
    document_id TEXT REFERENCES draft_documents(document_id) ON DELETE SET NULL,
    sheet_id TEXT,
    review_status TEXT NOT NULL DEFAULT 'pending' CHECK(review_status IN ('pending','reviewed','removed')),
    reviewed_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
    reviewed_at TEXT,
    removed_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
    removed_at TEXT
);
CREATE INDEX uploads_host_time ON uploads(host_id, uploaded_at DESC, id DESC);
CREATE INDEX uploads_host_sheet ON uploads(host_id, sheet_id);
CREATE INDEX uploads_unlinked ON uploads(host_id, uploaded_by)
 WHERE document_id IS NULL AND removed_at IS NULL;

-- Uploads precede the first save of a new workspace. Bind them inside the
-- revision transaction, without trusting client-provided ownership or draft IDs.
CREATE TRIGGER uploads_link_revision AFTER INSERT ON draft_revision_records
BEGIN
    UPDATE uploads
       SET document_id = NEW.document_id,
           sheet_id = CASE WHEN d.doc_type='enter_workspace' AND json_valid(d.details)
             THEN json_extract(d.details,'$.entries[0].metadata.sheetId') END
      FROM drafts AS d
     WHERE d.id=NEW.draft_id AND uploads.host_id=d.host_id
       AND uploads.uploaded_by=d.submitted_by AND uploads.uploaded_by=NEW.saved_by
       AND uploads.document_id IS NULL AND uploads.removed_at IS NULL
       AND (instr(d.details,uploads.file_path)>0 OR instr(d.body_md,uploads.file_path)>0
            OR instr(d.meta,uploads.file_path)>0);
END;
