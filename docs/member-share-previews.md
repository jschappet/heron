# Invitation and experiment share previews

Apply `2026-11-06-000001_member_shares` after the member invitations and password
reset migrations, then apply `2026-11-06-000002_share_responses`. Rebuild/restart Heron and deploy the member site's new static
build. No live database, website, or email is changed by the local build/tests.

Shared links point to public, host-scoped HTML endpoints:

- `/api/invitations/{id}/share` for a recipient-specific invitation.
- `/api/shares/{id}/preview` for an explicitly created public snapshot.

These fit the existing production `/api/*` reverse proxy. Each initial HTML
response contains its specific title, description, absolute photo URL, canonical
share URL, `og:type`, `og:site_name`, `og:image:alt`, and large-image Twitter card
metadata. Crawlers do not need JavaScript. Browsers continue to the member app;
a no-JavaScript fallback still shows the photo, title, description, and open link.
An account setup fragment is preserved only during navigation and is never
included in metadata, canonical links, or copied/text/email share URLs.

The author can upload a JPG/PNG/WebP cover using the existing upload capability,
choose a description, inspect a card preview, and explicitly create/update the
public share. A local Highwater Farm photograph already used by RegenSkagit is
the default, served as JPEG by Heron so it is available without static-site
routing dependencies. The preview server uses an identical copy in the member
site's static directory, keeping isolated preview checkouts self-contained.

Public experiment/invitation shares store an owner-approved snapshot of title,
description, image, and public Markdown. They never load private notebook details,
other journey drafts, invitation recipient addresses, account credentials, or raw
ledger data into public responses. This is unlisted sharing by URL, not main-site
publication or inclusion in a public board. The owner can update or stop sharing.
Previously cached previews or downloaded public images cannot be recalled.
Updates reuse the document's share URL. Creating again after stopping reactivates
that same URL. Photo uploads use the existing public upload store; revoking the
share does not delete its uploaded image.

Both send and share interfaces offer Copy share link, Text link, and Email link,
with a selectable URL if clipboard access is unavailable. Preview descriptions
start from invitation prose with Markdown formatting removed. Text and email
composition is user-triggered; creating a share link does not send a message.

Anyone can view an active public share. Signed-in visitors can request to follow;
requests are deduplicated and visible to the owner. They grant no notebook access.
New share/follow/revoke events are recorded against document ledger entities and
are included only as safe category counts in the host ledger summary.

Tests cover the initial HTTP HTML and JPEG responses, exact Open Graph fields,
absolute photo/canonical URLs, escaping, host/owner boundaries, snapshot privacy,
revocation, stable URLs, private-token stripping, and text/email composition.
Messaging services decide whether to show a preview and may cache old metadata;
server-side tags make the relevant information available without guaranteeing
identical presentation in every app.

## Responses from people affected by an experiment

The public experiment page leads with **Share your experience**. Visitors can
choose feedback, a story, or a reported outcome, add their experience and an
optional name, and send it without creating an account. Invitation shares keep
their separate invitation/following flow. Copy/text/email controls are shown to
the owner rather than presented as visitor actions on an experiment page.

Responses are stored in `member_share_responses`, linked through the public share
to its experiment. They are private to the owner and visible in the experiment's
Share story & impact panel, with a refresh button. No visitor response is included
in public JSON, preview metadata, or a public activity feed. A reported outcome
is a visitor's account, not an automatically verified ledger outcome. Revoked
shares stop accepting responses; existing responses remain in the owner's inbox.

The public `share_respond` capability accepts a client-generated UUID for retry
safety, a kind (`feedback`, `story`, or `outcome`), up to 10,000 characters of text,
and an optional name of up to 120 characters. Reusing the same UUID and payload
returns a successful receipt without adding another response. Requests are
host-scoped, restricted to active experiment shares, validated, and throttled.
Deploy both the new Heron build/migration and the member site's static build.
