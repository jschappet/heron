# Heron smoke tests

Use ONLINE to identify the deployed build. With the lightweight probes
deployed, it also checks that SQLite responds to `SELECT 1` and that the
configured upload path is a directory. The directory check does not test
permissions or serving. Mail is `not_checked` on purpose. The runner ignores
these flags and verifies functionality separately.

For a no-send SMTP check, run the deployed Heron binary with its normal
settings, working directory and `RUN_MODE`:

```sh
./heron --check-smtp
```

This opens a new TLS connection using the configured relay credentials and
issues SMTP NOOP. It sends no message, starts no HTTP server, and exits
nonzero on failure. Success is not proof of mail delivery.

## Read-only deployment check

```sh
HERON_SMOKE_URL=https://my.regenerateskagit.org node utils/smoke-heron.mjs
```

Optionally set `HERON_SMOKE_EXPECT_BUILD` to the exact expected build ID.
This mode makes only unauthenticated GET requests to ONLINE and the profile
endpoint. Fixture checks are reported as **SKIP**, not passed.

## Functional suite

Run against a disposable local Heron instance with an isolated database,
isolated upload directory served over HTTP, a seeded active member, and Heron
configured to deliver only to a local Mailpit SMTP sink. Do not point this at a
tunnel or forward it to production. Heron and Mailpit URLs must be loopback.
Inject the seeded member credentials via `HERON_SMOKE_USER` and
`HERON_SMOKE_PASSWORD` in your test environment.

```sh
HERON_SMOKE_FIXTURE=1 HERON_SMOKE_URL=http://localhost:8080 \
  HERON_SMOKE_MAILPIT_URL=http://localhost:8025 node utils/smoke-heron.mjs
```

The suite exercises login and a database-backed profile, private draft listing,
story submission to map review without a manual pin, image upload and
byte-for-byte serving, registration with delivery of a
verification message to Mailpit, and logout. Fixture mode creates a test
registration, story, and image and sends to the configured SMTP sink. Dispose of the
fixture database, uploads, and mailbox after the run. Any failed check exits
nonzero. Run the harness tests with `node --test tests/smoke-heron.test.mjs`.

For workshop readiness, the independent browser rehearsal still covers the
member-side work-set experience, retrying an existing draft for review, and
checking public map visibility and location precision after reviewer approval.
A successful draft read is not evidence that review or map publication worked.
