CREATE TABLE member_invitations (
 id TEXT PRIMARY KEY NOT NULL,
 host_id INTEGER NOT NULL REFERENCES hosts(id),
 sender_id INTEGER NOT NULL REFERENCES users(id),
 recipient_id INTEGER NOT NULL REFERENCES users(id),
 invitation_document TEXT NOT NULL REFERENCES draft_documents(document_id),
 experiment_document TEXT NOT NULL REFERENCES draft_documents(document_id),
 title TEXT NOT NULL,
 body TEXT NOT NULL,
 sender_name TEXT NOT NULL,
 status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','accepted','declined')),
 delivery TEXT NOT NULL DEFAULT 'pending' CHECK(delivery IN ('pending','sending','sent','failed')),
 experiment_id TEXT REFERENCES draft_documents(document_id),
 setup_hash TEXT,
 setup_expires TEXT,
 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
 attempted_at TEXT,
 UNIQUE(host_id, invitation_document, recipient_id)
);
CREATE TABLE invitation_follow_requests (
 invitation_id TEXT NOT NULL REFERENCES member_invitations(id),
 user_id INTEGER NOT NULL REFERENCES users(id),
 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
 PRIMARY KEY(invitation_id,user_id)
);
