# Member workspace frontend

The independent frontend lives beside Heron at `../my.regenerateskagit.org`, with
its own package, lockfile, source, tests, and static `dist` output. It follows the
same website-project layout as `../regen-skagit` and the other sites.

Heron's development-site entry uses `my.regen.localhost`, serves that `dist`
directory, and resolves APIs against `my.regenerateskagit.org`. No public-site
identity or role assignment is reused. The member host/account membership must
be configured separately before real authenticated use.

Frontend requests use the existing capabilities client. `shared/api/` stays
canonical in Heron; `node utils/sync-member-client.mjs` synchronizes the standalone
site's vendored package and manifest. That copy allows deployment without a Heron
checkout. `--check` verifies agreement. Do not run the shared administration sync
against the Svelte site; it does not use Alpine administration templates.

## API support added for the frontend

- `content_list` includes revision metadata on each authorized current draft.
  Metadata is loaded in one additional host-scoped query, rather than one query
  per document. Only already-authorized list entries are serialized.
- `content_document` GET `document/{document_id}` resolves a permanent UUID to
  its current revision, then applies the same host/ownership checks as existing
  draft reads. Stable frontend links no longer depend on changing numeric row IDs.

Normal content saves still use revision ETags, and restore/work/graph operations
use the existing capabilities. No new authentication system or server runtime
was introduced.

## Static serving

The app prerenders fixed pages (`/`, `/library/`, `/experiments/`, `/documents/`,
`/connections/`, `/exports/`) and puts document UUIDs/step names in query
parameters. Heron's existing directory index behavior and the production file
server therefore work without SPA fallback changes. Missing API routes continue
to return errors instead of HTML.

Build from the standalone site using `npm ci` and `npm run build`; deploy `dist`.
The site README documents the optional Vite hot-reload proxy and the explicit,
in-memory sample preview. Production output never contains the preview fixture.

No source was pushed, production files deployed, DNS changed, or live accounts
modified as part of this frontend increment.
