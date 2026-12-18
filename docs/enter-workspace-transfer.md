# Copy an Enter Workspace between Heron sites

Run `utils/transfer-enter-workspace.py` from the Heron checkout. It uses curl and
the existing draft and photo APIs. Export reads the current workspace snapshot.
Import creates a new private workspace owned by the signed-in account on the
destination. The source workspace stays available.

For Genevieve’s workspace, use her authenticated session on both sites. An
administrator’s session cannot export another member’s private workspace.
Obtain each session by signing in with that account on its own site. Keep the
cookie jars and export directory private.

## Sign in for curl

Run this in Bash or Zsh once per site, changing `site` and `jar`. Enter the target
account’s password at the hidden prompt. The password is passed on standard
input and does not appear in the curl command arguments.

```sh
umask 077
site=https://mydev.regenerateskagit.org
jar=./genevieve-dev.cookies
printf 'Username: '
IFS= read -r username
printf 'Password: '
IFS= read -rs password
printf '\n'
printf '%s' "$password" | curl --fail-with-body --silent --show-error \
  --cookie-jar "$jar" --data-urlencode "username=$username" \
  --data-urlencode 'password@-' "$site/api/auth/login"
unset password
```

Repeat for `https://my.regenerateskagit.org` using
`./genevieve-prod.cookies`. If the production account lacks membership, it
must be set up there before import.

## Export and import

Copy the UUID after `workspace=` in the dev Enter Workspace URL.

```sh
python3 utils/transfer-enter-workspace.py export \
  --site https://mydev.regenerateskagit.org \
  --cookies ./genevieve-dev.cookies \
  --workspace WORKSPACE_UUID \
  --bundle ./genevieve-enter-export

python3 utils/transfer-enter-workspace.py import \
  --site https://my.regenerateskagit.org \
  --cookies ./genevieve-prod.cookies \
  --bundle ./genevieve-enter-export
```

The import prints the production workspace URL. The bundle includes the Enters,
Trash, commits, Story Markdown, and referenced Heron photos. Import reuses
identical photos already served by the destination and uploads missing photos
through Heron. It updates their URLs in Commit and Story. External links in
Story remain references to their original destinations.

Reusing the same bundle on the same site returns the existing import URL.
Create a fresh export to make a separate copy. Revision history is outside the
snapshot.
