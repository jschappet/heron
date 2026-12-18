# First security remediation pass — 2026-11-01

## Saved starting point

- Heron c0d265d: pantry plus intertwined existing IoT/admin work.
- Workshop 8961055: pantry UI and session handling.
- Existing ReVillage admin edits remain separate from dependency changes.

## Applied locally

- Installed Node 22.23.4 through existing nvm and made it the default for new shells. Existing processes must restart to use it. Added .nvmrc and supported patched Node engine ranges to all six npm packages. Production machines are unchanged.
- Refreshed Rust dependencies: actix-http 3.20.0, actix-files 0.6.10, Diesel 2.3.14, patched OpenSSL bindings, bytes, time, Tokio and zstd. Migrated reqwest 0.11 to 0.12.28 and removed unused dotenv (dotenvy was already used).
- Updated Docker builder Rust version to 1.98.1 and required --locked builds. Container build and Linux runtime are not verified here.
- Updated all six npm trees; explicitly upgraded csv-parse to 7.0.3, Eleventy Image to 7.1.1, Nodemailer to 10.3.1. Adapted Regenerate Skagit’s CommonJS image wrapper for Eleventy Image’s default ESM export.
- Synchronized shared browser API clients using Heron’s existing sync script after tests detected drift. These shared-admin working-tree changes are separate from dependency commits.
- Added GitHub workflows that audit lockfiles, including development/build dependencies and nested packages, on pushes, pull requests and weekly. Fail at high severity; moderate findings remain visible. These checks do not install package scripts. Workflows take effect only after pushing.

## Validation

- cargo test --locked: 48 library and 48 binary tests passed; doc tests passed.
- Heron JavaScript/firmware-tool tests: 30 passed.
- Workshop tests: 8 passed.
- Regenerate Skagit tests: 13 passed.
- All three production site builds passed with Node 22.23.4.
- Email smoke test: real Nodemailer and Handlebars render to an in-memory stream with stubbed API data, without SMTP or API network access. Passed.
- CSV parser check: quoted-column behavior and prototype protection passed.
- Final npm audit: Heron, summary utility and email sender have zero findings. Workshop has 3 moderate entries, Regenerate Skagit 5 moderate, ReVillage 9 moderate. No high or critical npm findings remain.
- Final OSV query: only h2 0.3.27 and unsafe-libyaml 0.2.11 match. See rust-after.json.

## Still outstanding

1. Actix’s HTTP/2 dependency h2 0.3.27 matches RUSTSEC-2026-0258 (low severity, unbounded empty DATA frames). The advisory reports a fix in 0.4.16; Actix still brings the 0.3 family, while reqwest now uses patched h2 0.4.20. Do not force an incompatible override. Evaluate disabling backend HTTP/2 if unused, or use an upstream-supported fix; deployment protocol must first be verified.
2. unsafe-libyaml remains through serde_yaml and is unmaintained (RUSTSEC-2024-0449), not a newly demonstrated remote exploit. Plan a maintained YAML implementation migration with frontmatter/export compatibility tests.
3. Moderate npm advisories remain in minimatch/glob and related build tools; Regenerate Skagit also has postcss-selector-parser via Tailwind typography. Automatic proposals include old package downgrades. Replacing parents or compatible targeted overrides needs separate testing; no forced downgrade was applied.
4. Pin/self-host floating CDN browser libraries and finish their advisory inventory.
5. Verify and update production Node, container/native libraries and deployed Heron binary; inspect proxy HTTP framing. Rebuild/redeploy all services and sites. Local tests do not prove production remediation.
6. Add Rust advisory enforcement with an explicitly reviewed policy for the two outstanding issues; the new automated jobs cover npm only.

Raw final scans are stored next to this document. Counts are affected-package entries, not independent CVEs or demonstrated exploit paths.
