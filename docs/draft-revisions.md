# Versioned drafts: first backend increment

## Storage contract

All content snapshots remain in `drafts`. Ordinary changes insert a new row;
no saved content row is updated. A database trigger rejects in-place updates.
`draft_documents` provides permanent UUID identity and a mutable pointer to the
current snapshot. `draft_revision_records` records the revision UUID, preceding
revision, sequence, recorded save time, actor, change kind, schema version, and
optional restoration source. Approval and publication pointers preserve the exact
approved/exported snapshot independently of the current working document.

A save of identical content returns the existing revision. Revision insertion
and head advancement occur in one transaction. SQLite obtains its write lock
before reading the head; nested calls use savepoints. A stale content writer is
rejected rather than silently rebased onto somebody else's work.

Existing integer IDs remain readable aliases for a document's current snapshot.
The returned integer ID changes when a revision is added. Clients must retain the
ID returned by a successful save. Existing shared editors and the specialized
research editor also adopt the current row ID when opening an older bookmark. Permanent graph links use `document_id`, never
these changing integer IDs. Historical reads are explicit.

## API additions

Existing `content_create`, `content_get`, and `content_update` responses retain
all existing draft fields and add a `revision` object. GET/save responses include
an ETag containing the quoted revision UUID. Creates accept an optional top-level
`document_id` UUID for documents created offline. Reusing an existing identity
returns a conflict; its attempted content insertion is rolled back.

`content_update` accepts `If-Match: "<revision UUID>"`. A stale UUID or stale
numeric row ID returns HTTP 409. For compatibility, the header is optional when
the caller supplies the current row ID. Header values must be a single strong
ETag; wildcard and weak ETags are not supported. Conflicts never create rows.

New member capabilities under the existing drafts scope:

- `content_history`: GET `get/{id}/history`, newest revision first.
- `content_revision`: GET `get/{id}/revisions/{revision_id}`, exact saved content.
- `content_restore`: POST `get/{id}/restore` with `revision_id` and
  `expected_revision_id`.

History and restoration are owner-only, even when a reviewer can access the
current document. Revision IDs must belong to that same document. Restoration
requires an editable draft and appends copied content while preserving current
ownership, author, host, and workflow. It cannot revive historical approval.

Ordinary edits to submitted, approved, deployed, or rejected content by an
otherwise authorized editor return the working document to draft status. The
previous approval/publication pointers remain associated with the old snapshot.

Markdown exports include canonical `document_id`, `revision_id`,
`previous_revision_id`, and `schema_version`; user metadata cannot override them.
Private notebook details remain excluded from the existing public-oriented
Markdown exporter. The JSON revision endpoint is the current owner-only way to
retrieve complete historical snapshots; a full personal Markdown archive is
still a separate implementation step.

## Journey types

The configured draft schema now includes interest, brain_dump, invitation,
participation, meeting_plan, experiment_start, exploration, action, reflection,
story, and submission. Existing experiment and idea types remain. All these new
journey types default to owner-only access, including exclusion from other users'
admin listings, until explicit sharing and review delegation are implemented.
This is a privacy boundary, not the finished Private/Group/Public interface.

Relationships can be retained in `meta.links`, including groups of multiple
internal document targets and external URL targets. Unknown metadata is retained
in full snapshots. The legacy experiment journey's public metadata allowlist also
permits `links`. Clients must send complete metadata on content saves.

The five-tab workflow uses `spark`, `focus`, `brainstorm`, `act`, and `story`.
Clients creating an experiment in this workflow set `meta.workflow_version` to
the JSON number `2` on the parent `experiment` draft and retain it on saves.
An absent marker identifies the original workflow. Existing drafts retain their
document types and require no data migration.

## Migration and release

`2026-11-05-000001_draft_revisions` creates revision 1 for each existing row,
including existing soft-deleted rows, without changing their content or integer
IDs. Its `change_kind` is `migration` and its actor is unknown. The save timestamp
records the baseline capture, not a fabricated historical edit time.

Deploy the migration and revision-aware backend together. Old backend writers
cannot operate after the migration because in-place updates are rejected. Take a
backup before release. Automatic rollback is deliberately rejected: removing the
revision index would cause old queries to treat historical rows as current
content. Restore a pre-migration backup for rollback.

No production database is changed by adding these migration files.

## Remaining work

- Ledger integration is now implemented; see [Drafts and the ledger graph](draft-ledger-graph.md)
  for projection, private graph reads, and explicit work records.
- Private/Group/Public scopes, group membership, and host-specific roles.
- Revision-pinned transfer rules between member and public sites.
- A portable personal archive with readable Markdown, attachments, and history.
- Sync by permanent document ID, operation IDs for replay-safe retries, and
  attachment identity/versioning. The existing numeric routes are transitional.
- Revision-aware export/build tooling in the site repositories.
- The member frontend and migration of legacy notebooks into step documents.
- Owner-directed permanent erasure across revisions and backup-retention policy.

The graph increment replaces the old best-effort draft-creation flow with atomic
document entity/relationship projection. Work is recorded explicitly, separately
from saves; see [Drafts and the ledger graph](draft-ledger-graph.md).

## Earlier local development schemas

If a development database applied the initial unreleased revision migration
before its restoration/approval fields were added, run
`python3 utils/repair-draft-revision-schema.py --database local_database.db`.
The repair adds only missing columns, backfills approval/publication pointers
from known states, and preserves document content and identities. It is atomic
and safe to run again. Fresh installations use the current normal migration.
