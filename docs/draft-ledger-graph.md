# Drafts and the ledger graph

Drafts remain the primary content store. A document's permanent UUID is also its
ledger entity ID. Saved revisions are versions of that identity, not new entities.
Ledger entities contain a neutral name and document/type identifiers, not copies
of private research or story content. Graph labels come from the authorized
current draft.

## Portable relationship format

Store relationships in `meta.links`, exported as YAML `links` in Markdown:

```yaml
links:
  - relation: grew_from
    targets:
      - document_id: 11111111-1111-4111-8111-111111111111
        path: ../interests/gardening.md
        title: Gardening
      - document_id: 22222222-2222-4222-8222-222222222222
        target_revision_id: 33333333-3333-4333-8333-333333333333
        title: A particular version of another experiment
      - url: https://example.org/research
        title: Research reference
  - relation: part_of
    targets:
      - entity_id: 44444444-4444-4444-8444-444444444444
        title: An existing ledger project
```

Each target specifies exactly one of `document_id`, `entity_id`, or `url`.
Document/entity IDs are UUIDs. Optional `target_revision_id` pins a document
reference to a particular revision. External targets are absolute HTTP(S) URLs
without embedded credentials. Relation names use lowercase letters, digits, and
underscores. To clear relationships, send `links: []`, not null.

Labels, paths, and unknown metadata survive in the complete document snapshot;
projection does not rewrite that content. The optional paths are stored as data,
not opened or fetched by the backend. External URLs are references, not ledger
entities. Missing/offline targets do not create placeholder entities.

## Projection and history

`draft_graph_nodes` connects permanent documents with their ledger entities.
`draft_graph_links` indexes each target of each saved revision, preserving order
and its original target metadata. `draft_graph_revisions` tracks indexed
snapshots. `draft_graph_relationships` identifies the existing
`entity_relationships` rows owned by this projection and their source revision.
These are derived indexes, not independent document content.

Each current internal reference becomes a pairwise ledger relationship when its
target exists on the same host. Multiple targets therefore produce multiple edges.
Duplicate targets with the same relation collapse to one ledger edge; the full
ordered reference list is retained in the snapshot and reference index.

Saving a revision, updating its entity, indexing its links, and replacing managed
current relationships occur in the same transaction. Failures roll everything
back. Removing a link or deleting its target removes the managed current edge;
previous snapshots and indexed references survive. Restoring content restores its
relationships through the normal revision path.

When an offline document arrives, references already pointing at its permanent
ID resolve without editing their source documents. Cross-host and inaccessible
targets remain opaque references. Pinned revisions must belong to their declared
target document before a ledger edge is projected.

Only projection-owned edges are removed during rebuilding. Existing unrelated
ledger relationships are preserved. Existing ledger projects remain usable via
`entity_id`, so an experiment or step can be associated with a project without
creating a parallel project table. Legacy `experiment_id` metadata is retained;
it is not automatically rewritten into new relationships.

The migration backfills entity identities for existing documents. The owner graph
API lazily rebuilds missing relationship indexes from saved snapshots, including
historical snapshots. Malformed historical links remain available in their source
snapshot but are not projected. New malformed links are rejected on save.

## Privacy and read paths

`content_graph` (GET `graph` under the existing drafts scope) returns:

- `nodes`: the caller's active documents and explicitly referenced same-host
  legacy ledger entities, plus actors for their work entries.
- `edges`: current managed document relationships whose endpoints are visible.
- `references`: the caller's own declared targets, including external and
  unresolved references. Hidden targets gain no server-supplied labels or status.
- `work`: ledger contributions attached to the caller's active documents.

This API is owner-only for documents, regardless of reviewer/admin roles. It does
not expose other creators' incoming links. Descriptive relationships grant no
read, edit, membership, or publishing authority. Private/Group/Public sharing
remains a separate next step.

Existing public-oriented ledger reads exclude all draft-backed entities and all
flows touching them before pagination, aggregation, entity-reference loading, or
resource-type summaries. Known document UUIDs cannot bypass that exclusion via
entity lookup, canonical lookup, or per-entity flows. Generic entity mutation and
merge paths reject draft-backed identities. Public ledger flow writers cannot
write to document endpoints; private work uses the owner-checked API below.

## Explicit work records

Saving or creating a document is not evidence of work performed. The previous
best-effort draft-creation transfer to IdeaBank has been removed. Existing ledger
records are retained unchanged.

`content_record_work`: POST `get/{id}/work`:

```json
{
  "event_id": "55555555-5555-4555-8555-555555555555",
  "revision_id": "66666666-6666-4666-8666-666666666666",
  "occurred_at": "2026-11-05T12:00:00Z",
  "description": "Called a local gardener about compost materials",
  "activity": "research",
  "hours": 0.5,
  "details": {"next_step": "Collect leaves"}
}
```

`hours` and `activity` are optional. Without hours, quantity is one contribution,
not a fabricated duration. Description must be nonblank; hours, when supplied,
must be positive and finite. The referenced revision may be historical but must
belong to the caller's document on this host.

The record is an immutable `flow_events` entry from the caller's ledger actor to
the document entity. Server-controlled details identify the document, revision,
and recording account; user details are nested separately. Replaying the same
`event_id` and content returns the original entry, even after later content saves.
Reusing it with different content returns HTTP 409. Actor creation and recording
are transactional. Other owners and hosts cannot record or retrieve this work.

`content_work`: GET `get/{id}/work` returns the owner's work entries.
`content_work_markdown`: GET `get/{id}/work.md` exports a readable Markdown log
with complete ledger entries in YAML frontmatter, including stable event,
document, revision, and actor identities. This keeps the work record portable
without relying on Heron's database. Full-folder archive/sync tooling remains
separate.

## Release and remaining boundaries

Apply `2026-11-05-000002_draft_graph` with the matching backend after the revision
migration. Do not run an older public-ledger backend against the graph schema.
No production database is changed by adding these files. Automatic rollback is
rejected because old readers could expose private graph/work records; restore a
pre-migration backup instead.

Tests use the existing ledger DDL and foreign-key checks. The existing April
ledger migration assumes deployed entities already have `entity_type_id` and
`canonical_entity_id`; the fixtures explicitly supply that pre-existing shape.

Group sharing, cross-host publication rules, personal archive packaging, and
owner-directed permanent erasure (including immutable work records and backup
retention) remain separate work. The ledger projection adds no automatic sharing.
