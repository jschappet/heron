# Invitation role groups

Experiments may have multiple independent invitation documents, each with its own
purpose, public snapshot, link, email deliveries, and ledger role-group entity.
The owner interface is **Invite or share → Manage invitations & role groups**.

The canonical ledger path is:

```
Experiment entity --has_invitation--> Invitation entity
Invitation entity --invites_into--> Role-group entity
Person entity     --member_of-----> Role-group entity
```

Experiment and invitation entity IDs are their existing permanent document IDs.
Groups use `entities.entity_type='role_group'`; their `details` carry their role,
source experiment, invitation, and active status. There is no parallel group or
membership table. Authentication accounts resolve to person entities through the
existing `entity_users` identity links. Initial roles are feedback, follow,
collaboration, and advisor. The structure supports future roles, but this change
does not introduce delegated ownership or editing. The experiment's existing
creator remains its owner; inviting a collaborator or advisor grants neither.

Invitation purpose and source experiment cannot change after creation. Create
another invitation for another role. Several invitations may have the same role,
and a person may join several groups. Each invitation keeps a revision history;
publishing a link explicitly snapshots its public title, prose, description,
and photo. Metadata and private notes are never included.

Public invitation links let signed-in users explicitly accept membership in that
specific group. Recipient-specific email links still enforce the recipient's
identity. The normal acceptance action creates membership without creating a
second experiment. The legacy API's explicit optional request to start a private
companion experiment is retained; it is not the default recipient action.

Feedback can be submitted anonymously through its invitation link and adds no
membership. Its private response record points to the share/invitation; an audit
event points to the invitation's group, without placing response prose or names
in the ledger. Anonymous events use a private system actor rather than inventing
a person identity. Owners read responses under **People & roles**.

## Access and lifecycle

Viewer Group sections select explicit group IDs. Current ledger membership and active site membership, not
an accepted delivery row or a follow request, control visibility. Group IDs must
belong to this experiment and host; feedback groups cannot grant viewing access.
Private sections, notebook details and brain dumps stay hidden. Public sections
remain available without a session. Snapshot updates retain revision checks.

Owners can remove membership or close an invitation. Removal deletes the current
`member_of` edge, records an audit event, and adds a `blocked_from` edge so the
same public invitation cannot immediately restore access. A new invitation is
needed to grant that person access again. Closing an invitation disables its
public link and new responses/memberships; it preserves existing memberships and
history. Remove memberships separately if their access should also end.

Audit events record group creation, invitation publication/closure, joining,
removal and feedback receipt. Owner screens show the latest 100 group events;
older events remain in the ledger. Role groups and private actors, their events,
and raw membership details are excluded from legacy public ledger APIs. The
site-wide ledger summary exposes category counts only.

## Deploy and verify

Apply `2026-11-06-000004_invitation_role_groups` after the viewer migration,
rebuild/restart HERON, and deploy the member site's rebuilt `dist`. The migration
adds `group_ids` to viewer snapshots; groups and memberships use existing ledger
DDL. Existing test invitations are not backfilled into groups or granted access.
Existing Group snapshots default to an empty allowed-group list and therefore
must be explicitly reselected and saved. No live database was reset during this
implementation.

Automated tests cover multiple invitations/roles, host/owner boundaries, immutable
purpose, stale revisions, repeat acceptance, multiple memberships, isolated group
viewing, removal and blocked rejoining, closure, anonymous feedback with no
membership, response privacy, ledger events, and actual public HTTP/preview paths.
The sample preview provides separate feedback/follow/collaboration invitations.
Log in as `guest` (any sample password) to review the sample recipient flow; other
sample usernames use the owner identity. This is an in-memory fixture only.
