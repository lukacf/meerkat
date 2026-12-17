# Hand off a reviewed team

From `meta/installer` on Mac or Linux, use Forge’s Python environment to
export the [launch brief](blueprint.json) in the [portable format](portable.md).

```sh
python -m launchkit.portable_distribution export examples/capability-requirements/blueprint.json team.json
```

The command validates the Blueprint offline, writes a private file, checks
its bytes and publishes it under the new name. Use a local directory that
supports hard links. Choose a new name for each revision. If interrupted,
check for the final file and verify it before use. You can retry an export
without overwriting an earlier file.

For this example the command prints the following SHA-256 digest.

```text
705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9
```

[Launch desk](team-of-two/README.md) shows the same handoff for two peers
with different read permissions.

## Export from the browser

In the Advanced editor, import the Blueprint, open **Deployment** and
choose **Review package**. Inspect the read-only team definition, save the
JSON and compare its SHA-256 with the value in the review. Editing the
Blueprint clears the review. Validate it again before downloading.

Teams without service requests can save both the portable definition and
an eligible deployment ZIP. Teams with service requests can take the
definition to a compatible host. That host decides which reads are available.

## Review and transfer

1. Review the complete `team.json`, including instructions, roster, provider,
   model, peer connections and service declarations. Check its digest
   independently with `shasum -a 256 team.json` or `sha256sum team.json`.
2. If you approve this version, record the expected project (`launch-brief`)
   and digest in the destination’s trusted approval channel. Computing a
   digest grants no approval. A digest sent alongside the file provides no
   independent evidence of who approved it.
3. Transfer only `team.json`. Preserve the exact bytes, including the final
   newline. Where Forge is available, set `APPROVED_SHA256` from the trusted
   record and check the received file.

```sh
python -m launchkit.portable_distribution verify team.json --sha256 "$APPROVED_SHA256"
```

A successful check prints the matching digest. Stop on any error. Verification
checks only the bytes read at that moment. It does not establish runtime
readiness, grant access or change a running team.

## At the Rust host

The [Connect host guide](../../../../connect/crates/meerkat-connect/README.md#run-a-portable-team-on-meta)
describes using the library without a Python runtime or Connect setup resources.
Check the approved digest again on the exact bytes passed to
`PortableTeam::parse` with the independently expected project. Inspect
`ReadPlan::requirements` and check local models, adapters and policy before
selecting a version. Here, `researcher:main` needs `messages.history` on
`launch-channel` at startup. The optional `documents.read` request still
requires operator review.

The [local operator example](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md)
prints the destination grant targets with `--check`. Review the local
excerpts and keep their digest separately from the team digest. Pass the
reviewed excerpt digest with `--snapshots-sha256` on startup. The read-only
member can describe the missing read in a reply. Before issuing a grant
in Meta, match the sender, operation, resource and purpose against the
checked target. A chat reply cannot change access.

Use the host’s selection API for updates and rollbacks. Recheck the approval
and current prerequisites even when returning to a previously used version.
The host controls when to stop and start the runtime and checks live access
on each use.
