-- Removing graph visibility guards would expose document-backed entities to old readers.
CREATE TEMP TABLE draft_graph_rollback_guard (id INTEGER);
CREATE TEMP TRIGGER reject_draft_graph_rollback BEFORE INSERT ON draft_graph_rollback_guard
BEGIN
 SELECT RAISE(ABORT, 'Draft graph integration requires a pre-migration backup to roll back safely');
END;
INSERT INTO draft_graph_rollback_guard VALUES (1);
