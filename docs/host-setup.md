# Host setup and initial membership

While signed in as an administrator on an existing host, open `/api/admin/hosts/setup`.
For example: `https://regenerateskagit.org/api/admin/hosts/setup`.
The endpoint returns the host list after creating any missing known site identities:

- `regenerateskagit.org`
- `dev.regenerateskagit.org`
- `revillagesociety.org`
- `workshop.schappet.com`
- `my.regenerateskagit.org`

Repeated visits preserve existing IDs, settings, and memberships. The setup operation
runs in a transaction. Add future site identities to the list in `src/services/hosts.rs`.
Use an existing host to run setup because local development sites require their API
host identity to exist before requests can be served.

After a successful login by an active user, the site grants an active `member`
membership if the user has no membership history on that host. Existing roles and
inactive memberships are preserved. Unknown and inactive hosts receive no automatic
memberships. Account verification and password checks remain required.
