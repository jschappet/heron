# Two-week experiment journey

Implemented locally for Regenerate Skagit and ReVillage Society. Deployment is separate.

## Entry points

- `/my/experiment/`: start a journey; `?id=123` resumes a saved experiment.
- `/my/content/`: find saved work. Experiment links open the journey; older experiments fall back to the existing generic editor without converting their content.
- `/experiments/map/`: published stories and their contributor-selected public locations.

The eight steps are interest, private brain dump, choosing a small experiment, week-one exploration, personal check-in, week-two action, story, and review/submission. Groups, invitations, and meeting scheduling are deferred. Dates guide the journey without locking pages. Incomplete work can be saved at every step. The final story is required regardless of outcome, and submission enters the existing review process; approval and site publication remain separate.

## Storage and privacy

The existing `drafts.details` text column stores the owner's JSON workspace: interest, deeper why, brain dump, chosen piece, hope, needs, setup notes, week-one notes, discoveries, next action, check-in notes, week-two notes, start date, current step, and whether the story introduction has been seeded. No migration is required.

For experiments, all draft response handlers remove `details` for anyone other than the owner, including reviewers/admins. Non-owner updates preserve the stored notebook. The draft exporter never exports the details column. Journey metadata is restricted to an explicit public allowlist, and Markdown body/description are constructed from public story fields rather than the notebook. The application's owner-only privacy does not encrypt data against database operators.

Public metadata contains `journey_version: 1`, permanent experiment ID, progress, optional existing code name, three story fields, location label, latitude, longitude, and the compatibility question field. Published layouts escape the plain-text story fields. The author is controlled by the existing server byline rules. The story introduction is seeded once from interest and chosen piece; the brain dump and working notes are never automatically copied.

The frontend checks `experiment_workspace_ready` before collecting work, failing closed against older servers without the privacy protections. Release the backend before or alongside the frontend.

## Publication

Regenerate Skagit uses its existing `utils/get_approved_recipes.mjs` exporter. ReVillage retains its existing recipe exporter and adds `utils/export-experiments.mjs` for approved experiments. Both support `--dry-run`, require deployment credentials from the environment, validate exports before writes, build before marking drafts deployed, and do not deploy hosting. Do not run against real accounts just to test the form.

The map reads only published experiment files. Draft/submitted files are excluded; selecting a map location or submitting alone does not publish a story. Coordinates have a manual input fallback if Leaflet/tiles cannot load. No geolocation lookup or external story-map account is required.

## Maintenance and verification

Shared scripts/components are canonical in `shared/admin/`. Run `node utils/sync-admin.mjs` after edits. Site-specific map pages and public experiment layouts live in their respective repositories.

Verification: backend tests for private persistence, owner/reviewer response separation, export exclusion, and required story/location; frontend tests for saves, resumption, failure recovery, one-time prefilling, older-server rejection, and submission locking; Regenerate Skagit build fixture for published map inclusion and unpublished exclusion; both full site builds. Browser walkthroughs use a temporary local mock API, not production data.

## Personal journey timeline

My Content includes “My experiment journeys,” linked from the shared navigation. A locally bundled vis-timeline chart places every personal experiment on its own row against a shared calendar axis. People can drag to pan, zoom with buttons or Ctrl-scroll, and use Show all to return to the full history. The axis adapts to the zoom level. Phase blocks span recorded dates; open phases extend to today without a projected finish. Short phases use labeled compact blocks; overlapping blocks stack within their project row to remain selectable. Older undated drafts remain visible without invented dates. Content filters and pagination do not hide timeline projects.

Hover, focus, or tap a phase block to open its notes in a panel below the calendar. The panel stays open for reading and supports Close and Escape. Phase controls are keyboard focusable, and their browser tooltips include a brief notes preview. Notes render as text and remain in the owner's personal view; the admin listing has no timeline. No public metadata gains private notes.

The first save of a new experiment records `interest_at`. First visits to exploration, action, and story preparation record `exploring_at`, `action_at`, and `story_at` in private `details`. Existing `start_date` values provide exploration dates for older drafts. The next recorded phase closes the preceding block; a submitted story uses the server submission date. These dates describe visits to parts of the journey, not proof of completing an action. vis-timeline 8.5.6 is pinned in Heron and its standalone bundle, stylesheet, and MIT license are synchronized to each site by `utils/sync-admin.mjs`; site builds need no Heron checkout or CDN access. Chart instances are kept outside Alpine reactivity and destroyed when the workspace is removed.

No deadlines, countdowns, overdue states, progress scores, or age-based color changes are calculated.
