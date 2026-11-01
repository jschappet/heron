# Device enrollment and deployment

## Trust and lifecycle

A device generates 32 cryptographically random bytes, hex encodes them, and sends
`Authorization: Bearer <64 lowercase hex characters>`. Firmware persists the token
in ESP32 Preferences, separately for each backend URL. It never prints or places
the token in metadata. Heron stores a SHA-256 hash; raw tokens are neither archived
nor returned to browsers. The token is bound to one host and one device ID.
Possession authenticates subsequent submissions, but physical identity depends on
the administrator recognizing the metadata and sample values.

First submission creates a provisional enrollment, including bounded registration
metadata. Up to five distinct valid readings are retained. Identical retries do
not consume slots; conflicting reuse of a stored report ID returns 409. Once full,
new reports are deliberately discarded and acknowledged with 202; they have no
stored report-ID history. `sample_recorded: false` distinguishes this from storing
a new sample. The enrollment and token hash remain, allowing later approval.
Clients wait 10,800 seconds (three hours) after every provisional response, including
discovery. Consequently five samples may take several checks to collect. Approval
can happen with fewer samples.

Workshop `/devices/` provides a paginated list, metadata, samples, approve/revoke
controls, explicit replacement confirmation and actor/time audit history. Only
an active Admin membership on the selected host can access these endpoints.
Browser mutation requests require `X-IoT-Admin: 1`; do not enable credentialed
cross-origin CORS on these routes. Metadata and sample JSON are rendered through
textContent, never inserted as HTML. Sample values are evidence for human review,
not proof against an attacker who knows the expected metadata/measurements.

Approval atomically promotes the five samples into normal metrics. Later readings
are accepted without schema-specific validation. Replacing a credential requires
the exact previous enrollment ID, revokes the previous credential atomically and
preserves all historical metrics. Conflicting sample report IDs abort the entire
approval, leaving the old credential active. A revoked token cannot enroll again
or be reapproved. A lost token/factory reset needs a new provisional credential and
explicit replacement approval. A different token cannot silently overwrite a device.
Revocation stops future uploads; it does not delete readings or audit records.

Device tokens grant no read/admin access. Metric reads require an active Member,
Reviewer, or Admin membership on the selected host. Unknown hosts are rejected.

## Resource limits and denial of service

- Entire HTTP JSON body: 16 KiB, enforced by the request extractor.
- `data`: object only, at most 12 KiB serialized JSON, maximum depth 8 below root.
- Schema: 80 bytes; report/boot IDs: 160 bytes; device ID: 80 bytes.
- Five provisional samples, enforced inside an immediate SQLite transaction.
- At most 100 pending enrollments per host and 20 newly created enrollments per
  rolling hour per host. Revoking an enrollment does not reset the hourly count.
- Unknown/provisional submissions: 120 per minute per host. Approved credentials
  each have a separate 600-per-minute allowance, accommodating bounded offline
  queue replay. Counts use fixed minute windows; boundaries permit short bursts.
- Quotas persist across process restarts. Their keys are host/enrollment identities,
  never arbitrary remote addresses or unbounded attacker-provided token strings.
- Metrics pages contain at most 500 readings; enrollment pages contain at most 50.
- No per-request raw files. The ESP32 ring buffer remains bounded at 2,048 records;
  a full ring overwrites oldest records and reports the loss in diagnostics.

Limits return 429 and a three-hour retry instruction. These application limits
bound accepted work and storage growth; they are not network DDoS protection.
Malformed requests and rejected/conflicting submissions still cost parsing/database
work. Pending quota exhaustion can delay legitimate enrollment but does not consume
an approved device's quota. SQLite writers still share the underlying database.
Approved metrics and revoked enrollment history are retained indefinitely; monitor
disk use and adopt a retention policy before growing the fleet. A compromised
approved credential must be revoked. No automatic deletion policy is enabled.

At deployment, configure the reverse proxy with request/connection limits,
request-body size and read timeouts. Tune IP limits with NAT and offline replay in
mind. Block direct backend access; overwrite client-supplied `X-Forwarded-Host`
with the actual allowed public host. Heron's host middleware trusts that header.
Use TLS at the public edge, keep CA validation enabled in firmware and verify
Secure/HttpOnly session cookies. Release builds now set Secure; debug builds allow
local HTTP. A managed edge service is optional if real attack volume warrants it.

## Deployment sequence

1. Back up SQLite and existing archives. Apply the new embedded migration when
   deploying Heron. The migration preserves historic metrics and their JSON;
   schema-specific columns remain for historical queries, with nullable GPIO.
   New reports store generic JSON, not specialized column values.
2. Deploy Workshop and Heron's shared browser client together. The new approval
   screen relies on the enrollment routes and custom admin header forwarding.
3. Reflash the single existing device using the updated flash tool. Configuration
   needs the HTTPS endpoint and CA, not DEVICE_TOKEN. The first boot generates and
   persists its token. Old shared-token firmware will be rejected.
4. Sign in as a Workshop host admin, open `/devices/`, recognize metadata and
   samples, and approve. The online device resumes at its next three-hour check.
5. Verify a metric arrives, then confirm its token cannot read metrics or submit
   to another host/device. Check the proxy and disk monitoring controls above.

This migration is deliberately forward-only: automatically reverting it would
remove credential revocation and discard enrollment/sample history. Restore the
pre-deployment backup only as a coordinated rollback with firmware and frontend;
otherwise use a forward fix. Existing archives are not removed automatically.

## Verification

`cargo test iot --lib` covers generic/historical data, validation, duplicate/conflict
behavior, five-sample concurrency, approval rollback, replacement, revocation,
host scoping, body limits, admin membership and the browser mutation header.
Workshop's `npm test` exercises safe sample rendering and approval/replacement UI.
The flash-tool tests verify no configured token is required or emitted.
