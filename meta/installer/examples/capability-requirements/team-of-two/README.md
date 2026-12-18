# Launch desk

The [Blueprint](blueprint.json) describes a team preparing a launch brief.
The operator asks `research:main` to summarize the discussion, then gives the
handoff to `editor:main` to check dates. Both members are read-only. Meta
wires them as peers in both directions. The link alone grants neither
permission to send a message nor access to the other member’s tools.

| Member | Required operation | Resource | Purpose |
| --- | --- | --- | --- |
| `research:main` | `messages.history` | `launch-channel` | `collect-updates` |
| `editor:main` | `documents.read` | `release-calendar` | `check-dates` |

From `meta/installer` in Forge’s Python environment, export a new file.

```sh
python -m launchkit.portable_distribution export examples/capability-requirements/team-of-two/blueprint.json paired.json
```

[Review and verify the exact file](../distribution.md) for the project
`launch-desk`. The destination supplies its own approved reads for each
member. A missing required read prevents that member from starting.

The Meta host test for the companion Connect change
uses the [exported file](../../../../../connect/crates/meerkat-connect/tests/fixtures/portable/paired.json)
with local snapshots and a scripted model. It checks the live peer link,
then asks each member to read its own record. The researcher sees the
launch discussion and the editor sees the release calendar.
