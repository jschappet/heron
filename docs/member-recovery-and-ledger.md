# Member recovery, source links, and ledger summary

Apply `2026-11-05-000004_member_password_resets` after the invitation migration.
Recovery uses new public capabilities under `/api/auth/password-reset/` rather
than the legacy users reset handler (which consumes a token on GET and redirects
without collecting a password). The member site supplies static
`/forgot-password/` and `/reset-password/` routes. SMTP settings and the current
host's configured base URL determine delivery. No live email or migrations are
performed by builds or tests.

Requests accept email and return a generic message for existing/missing accounts.
Eligible users must have an active membership or an invitation on this host;
disabled accounts with passwords cannot recover. Requests are throttled by
email hash and remote IP. Reset tokens are hashed, host-bound, expire in 30
minutes, and are never consumed by GET. The email carries the token in a URL
fragment, removed from the address bar by the reset form. Completion validates
the password, atomically updates it, and consumes all pending recovery tokens
and invitation setup tokens for that account. Passwordless invited accounts are
verified on successful completion; prior membership revocations remain intact.
Existing signed-in sessions are not revoked by this change.

Connections now links journey documents to their actual experiment step, and
shows both the original reference and its source document. A recipient's
accepted experiment can link back to the public invitation snapshot; this does
not grant access to the inviter's private original experiment. The graph endpoint
enriches these references only for their authenticated recipient and host.

`member_ledger_summary` under `/api/member/ledger-summary` requires a membership
on the current host. All members see the same site-wide counts, never individual
records. SQL aggregates active entity categories, connection categories, and
activity categories before serialization. Categories are allowlisted; arbitrary
entity types, relationship types, or resource labels are grouped as other, so
custom free text cannot leak through category names. Responses exclude record IDs,
titles, names, email, notes, details, timestamps, and quantities. Cross-host
entities, endpoints, and flows are excluded. Counts are exact, not differential
privacy or minimum-cohort statistics.

The member frontend puts Ledger summary under a collapsed More menu. Its D3
force layout adapts RegenSkagit's `src/assets/js/d3-flows.js` with count-scaled
links, dragging, zoom, category filters, and accessible count tables. D3 is
bundled locally rather than loaded from a CDN. Raw records never reach the graph.
