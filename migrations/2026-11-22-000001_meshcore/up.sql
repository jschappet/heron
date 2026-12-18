CREATE TABLE meshcore_verifications (
    id TEXT PRIMARY KEY NOT NULL,
    host_id INTEGER NOT NULL REFERENCES hosts(id),
    user_id INTEGER REFERENCES users(id),
    transport TEXT NOT NULL CHECK (transport IN ('channel', 'dm')),
    code TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    event_id TEXT UNIQUE,
    reception TEXT,
    passphrase TEXT,
    return_expires_at INTEGER,
    confirmed_at INTEGER,
    UNIQUE (host_id, user_id)
);
