# Workshop pantry

The implementation adds five tables: `pantry_categories`, `pantry_items`,
`pantry_locations`, `pantry_batches`, and `pantry_consumption`.

Heron already provides `hosts`, `users`, memberships and roles, SQLite pooling,
embedded migrations, errors, route registration and the Alpine API client.
Those are reused. There is no existing food catalog or batch inventory table.
The ledger's `entities` and `flow_events` could represent locations and movements,
but that would also require entity types, transfer counterparties, batch metadata,
new validation, and coordination with ledger mutation/merge paths. Keeping pantry
records separate preserves weight constraints and history without changing ledger
semantics. Future ledger integration should link records rather than duplicate
stock balances.

## Layers

- Routes: `src/routes/pantry.rs`, registered through `scoped` and `register`.
- Domain: `src/domains/pantry_domain.rs`, pool access and input validation.
- Service/database interface: `src/services/pantry_service.rs`, parameterized
  Diesel SQL, typed `QueryableByName` models, transactions and report queries.
- Models: `src/models/pantry.rs`.
- Migration: `2026-10-31-000000_pantry`, including a reverse migration.
- Workshop UI: `/inventory/pantry/`, using the shared layout, metrics styles and
  `Alpine.store('api').call` with registered route names.

GET `/api/pantry` (`pantry_read`) returns categories, locations, item stock and
six-month deficits, positive-stock batches in rotation order, and the latest
100 consumption entries. POST `/api/pantry/commands` (`pantry_execute`) accepts
a tagged JSON command: `seed`, `category`, `location`, `item`, `target`, `batch`,
`move`, or `consume`. See `PantryCommand` for fields. Both require a member or
administrator role on the resolved host. Host IDs come only from host middleware.

All five tables are site-scoped. Composite foreign keys prevent cross-site
references, including when bypassing the API. Service writes enable SQLite foreign
keys on their acquired connection before beginning an immediate transaction.
Consumption conditionally decrements a sufficient balance and inserts history in
the same transaction. A failed insert rolls the balance back. Empty batches stay
in storage for history. There are no delete endpoints.

The two supplied SQL views are service queries rather than global database views.
Rotation prioritizes opened containers, expiration, purchase date, then batch ID.
This is expiration-priority rotation, not strict purchase-date FIFO. Deficits use
all remaining stock, matching the supplied SQL; expired stock is visibly flagged
and remains counted until discarded. Targets must be positive, preventing division
by zero. Audits occur in the selected month and six months later.

## Setup and verification

Build and restart Heron using the normal development configuration so its embedded
migration and new route registry are loaded. In the workshop repository run
`npm run build` (or `npm run watch`). The configured local hostname is
`workshop.localhost`; the supplied `workshop.local` requires separate local DNS.
Visit `/inventory/pantry/` on Heron's configured port, sign in as a workshop member,
and select **Load starter list**. Setup is idempotent, scoped to the current host,
and preserves edited targets. It adds 12 foods totaling 1,555 lbs of target stock,
four categories, and three locations; it does not fabricate inventory batches.

Checks: `cargo check --offline`, `cargo test --offline --lib pantry`, and the
workshop `npm run build` / `npm test`. Tests exercise isolation, atomic consumption,
failed-write rollback, overdraw rejection, seed replay, report ordering, validation
and host-role checks. Live authenticated browser verification requires a running
Heron instance; no server was listening on port 8582 during implementation.

Current scope: category/location/food creation, target changes, batch entry,
location/opened-state changes, consumption and recent history. Renaming, deleting,
editing purchase/expiration dates, and stock-count corrections are not exposed.
