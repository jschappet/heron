# SQLite concurrency and experiment viewing

The runtime pool now applies a 5-second busy timeout and foreign-key enforcement
on every new connection. Startup enables WAL once before opening the worker pool.
Restart HERON for these settings to take effect. WAL uses adjacent `-wal` and
`-shm` files; the database directory must be writable and on a local filesystem.
SQLite still permits one writer at a time. A timeout handles brief contention;
it does not make sustained write overload safe.

Ordinary graph GETs now use read-only transactions. Historical graph indexes are
repaired only when missing, in a separate immediate write transaction before
opening the read snapshot. Malformed immutable legacy links are marked handled
without projecting them, so repeated page loads do not keep retrying repairs.
The editing graph remains owner-only because it includes private drafts and work.

Initial automated tests use temporary databases, never the running site's data:

- Default independent connections reproduce a lock failure under a held writer.
- Eight workers perform 240 inserts and interleaved reads; all inserts survive.
- A writer waits for another transaction to commit while a WAL reader succeeds.
- Two revision writers save 40 revisions while two readers load 200 owner graphs;
  each document retains all 21 revisions, including its initial version.
- An indexed graph can load with SQLite `query_only=ON`.

These are regression checks, not a capacity certification. Before a public launch,
exercise the HTTP server with realistic overlapping saves, invitations and public
responses. Measure errors and latency, test a burst and sustained load, and verify
backup/restore including WAL. No claim about maximum users follows from these tests.

## Experiment viewer

Apply migrations `2026-11-06-000003_experiment_viewer` and
`2026-11-06-000004_invitation_role_groups`, then deploy both builds.
In **Invite or share → Share experiment story & impact**, owners select audiences
for saved sections and review their title/text before saving viewer choices:

- Private: absent from the viewer for everyone, including its owner.
- Group: visible to the owner and current ledger members of the explicitly
  selected invitation role groups. See `invitation-role-groups.md`.
- Public: visible to anyone with the viewer link, without an account.

The viewer at `/view/?id=...` uses a separate API with explicit snapshots. It never
returns notebook details, raw metadata, private graphs, or the private brain dump.
Pending/declined invitations, follow requests, and possession of an invitation URL
do not grant Group access. Tests cover these boundaries, host isolation, non-owner
publishing, unchanged snapshots after private edits, stale revisions, withdrawal,
and blocked brain-dump sharing. Viewer responses are private and never cached.

Later editing does not update shared snapshots automatically. Saving viewer
choices publishes the reviewed saved versions; stale versions are rejected.
Setting a section back to Private removes its viewer snapshot. These choices
control the viewer separately from existing public story snapshots and invitation
text, which retain their own explicit sharing controls. Accepted invitation pages
link to the original experiment viewer; their private companion experiment remains
separate. Public story pages link to the viewer once sections have been selected.
If an active public experiment share exists, the viewer also offers the existing
private feedback/story/outcome response form.
