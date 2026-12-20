-- Store only the selected instructions, never the full source Idea Tree.
CREATE TABLE onboarding_invitations (
    id TEXT PRIMARY KEY NOT NULL,
    host_id INTEGER NOT NULL REFERENCES hosts(id),
    passcode_hash TEXT NOT NULL,
    source TEXT NOT NULL CHECK(json_valid(source)),
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE work_set_onboarding (
    host_id INTEGER NOT NULL REFERENCES hosts(id),
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    invitation_id TEXT REFERENCES onboarding_invitations(id),
    source TEXT NOT NULL CHECK(json_valid(source)),
    recipient_document TEXT UNIQUE REFERENCES draft_documents(document_id),
    PRIMARY KEY(host_id,user_id)
);
