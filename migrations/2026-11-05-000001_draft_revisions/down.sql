-- Reverting to pre-versioning queries would expose historical rows as current.
-- Restore a pre-migration backup instead. Never silently discard history.
CREATE TEMP TABLE draft_revision_rollback_guard (id INTEGER);
CREATE TEMP TRIGGER reject_draft_revision_rollback BEFORE INSERT ON draft_revision_rollback_guard
BEGIN
 SELECT RAISE(ABORT, 'Draft revisions require a pre-migration backup to roll back safely');
END;
INSERT INTO draft_revision_rollback_guard VALUES (1);
