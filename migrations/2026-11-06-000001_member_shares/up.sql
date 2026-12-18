ALTER TABLE member_invitations ADD COLUMN preview_description TEXT;
ALTER TABLE member_invitations ADD COLUMN preview_image TEXT;
CREATE TABLE member_shares (
 id TEXT PRIMARY KEY NOT NULL,
 host_id INTEGER NOT NULL REFERENCES hosts(id),
 owner_id INTEGER NOT NULL REFERENCES users(id),
 document_id TEXT NOT NULL REFERENCES draft_documents(document_id),
 document_type TEXT NOT NULL CHECK(document_type IN ('invitation','experiment')),
 title TEXT NOT NULL,
 description TEXT NOT NULL,
 image TEXT NOT NULL,
 body TEXT NOT NULL,
 author TEXT NOT NULL,
 active BOOLEAN NOT NULL DEFAULT 1,
 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
 UNIQUE(host_id,owner_id,document_id)
);
CREATE TABLE member_share_follows (
 share_id TEXT NOT NULL REFERENCES member_shares(id),
 user_id INTEGER NOT NULL REFERENCES users(id),
 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
 PRIMARY KEY(share_id,user_id)
);
