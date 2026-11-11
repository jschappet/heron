CREATE TABLE member_share_responses (
 id TEXT PRIMARY KEY NOT NULL,
 share_id TEXT NOT NULL REFERENCES member_shares(id),
 kind TEXT NOT NULL CHECK(kind IN ('feedback','story','outcome')),
 body TEXT NOT NULL CHECK(length(body) BETWEEN 1 AND 10000),
 name TEXT NOT NULL DEFAULT '' CHECK(length(name) <= 120),
 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX member_share_responses_share ON member_share_responses(share_id,created_at);
