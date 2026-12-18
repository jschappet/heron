CREATE TABLE meshcore_invites (
    id TEXT PRIMARY KEY NOT NULL,
    host_id INTEGER NOT NULL REFERENCES hosts(id),
    experiment_id TEXT NOT NULL REFERENCES entities(id),
    event_id TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    user_id INTEGER UNIQUE REFERENCES users(id),
    linked_at INTEGER,
    UNIQUE (host_id, event_id)
);
