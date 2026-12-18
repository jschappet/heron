# Member invitations

The member frontend adds an email form to saved invitation notes and a fixed,
public `/invitations/?id=UUID` landing page. Heron serves the named invitation
capabilities under `/api/invitations`; the static frontend has no email secrets.

Apply migration `2026-11-05-000003_member_invitations` before starting the updated
server. Existing SMTP settings and the resolved host's base URL determine email
delivery and links. These changes do not apply migrations to live databases,
send live email, configure SMTP, or deploy either repository.

Sending requires host membership and ownership of both a saved invitation and its
parent experiment. An immediate transaction normalizes the recipient email,
reuses or creates an inactive/passwordless user, ensures ledger entities,
records an invitation event, and snapshots the invitation body, experiment title,
and sender display name. No experiment body or notebook is published. The
invitation document/recipient pair is unique within a host. Retrying failed mail
reuses that invitation. The SMTP operation runs outside the database transaction
and worker thread, with a 30-second transport timeout. Delivery successes and
failures are recorded in the ledger; failures remain retryable after one minute.
Interrupted sending claims expire after ten minutes. SMTP acknowledgement loss
can yield a duplicate email, but not duplicate invitation/acceptance records.
Sending is limited to 20 distinct invitations per sender per hour.

Public viewing returns only the snapshot. Recipient addresses and response data
are excluded from anonymous responses. The owner-only status endpoint exposes
delivery/response status and follow requests. Follow requests require sign-in,
are idempotent, and grant no private content access. Ledger events terminate at
the invitation document, so legacy public ledger readers exclude them.

Account setup credentials are distinct from public invitation IDs. Their hashes
are persisted, their seven-day validity is checked in the invitation's host,
and successful setup consumes all invitation setup credentials for that user.
The email supplies credentials in a fragment, which the landing page removes
from the address bar. Setup only activates inactive, passwordless accounts;
it never resets existing passwords or reactivates disabled password accounts.
Expired setup links can be recovered through the member site’s Forgot password
flow. Successful invitation sends remain deduplicated; they do not resend email.

Only the authenticated recipient can accept or decline. First acceptance creates
an owner-private experiment and a `grew_from` or `alongside` ledger relationship
to the original experiment, then records the response atomically. Repeat clicks
return the same experiment. Acceptance does not start the clock, share private
notebooks, or confirm meeting dates. Initial membership respects prior
revocations. A completed response cannot be changed by replaying another action.

Validation: `cargo test --offline --lib routes::invitations::tests -- --test-threads=1`
uses isolated temporary databases and deliberately absent SMTP configuration.
The suite covers account creation and reuse, failed-mail retries, public data
boundaries and host isolation, credential expiry and replay, recipient checks,
atomic repeatable acceptance, decline, revocation, and deduplicated follow
requests visible only to the owner. Frontend checks, tests, and production build
run from the sibling member repository. No test sends email.
