CREATE TABLE member_password_resets (
 token_hash TEXT PRIMARY KEY NOT NULL,
 user_id INTEGER NOT NULL REFERENCES users(id),
 host_id INTEGER NOT NULL REFERENCES hosts(id),
 expires_at TEXT NOT NULL,
 used_at TEXT,
 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX member_password_reset_account ON member_password_resets(user_id,host_id);
