# Assess an installed Forge team for portable export

Use this offline check to decide whether an installed team's **initial design**
can be reviewed on a fresh Meta host. Forge keeps ownership of the installation.
The command never starts the installed code, contacts a provider, changes
settings or opens the team's live databases.

## Inspect the selected installation

Run from `meta/installer` in the Forge Python environment. Set `RECEIPT` to the
selected local `deployments/<guide-id>/<deployment-id>/receipt.json` and
`TEAM_DIR` to its existing installation folder. Use the original paths without
symlinks. The two paths are supplied independently.

```sh
python -B -m launchkit.portable_migration \
  --receipt "$RECEIPT" --destination "$TEAM_DIR"
```

This prints JSON and writes no files. Exit code 0 means the requested check
or export succeeded. Exit code 1 means the report lists blockers.

| Field | What it tells you |
| --- | --- |
| `installed_source` | `matched` means the selection, receipt, owner marker, retained ZIP, package provenance and installed source bytes agreed during inspection. Native teams also require the original file modes. |
| `route` | The source distinguishes a compiled `native_team` from an application. An ordinary application can have a paired runtime. A helperless application can still use Connect's native inventory. |
| `portable_design` | `supported` means the [portable compiler](examples/capability-requirements/portable.md) can represent the blueprint. Application behavior, custom policy and lifecycle hooks may exist outside that blueprint. |
| `candidate_sha256` | Digest of the proposed JSON when the source and design qualify for review. A separate decision is required to admit those bytes on the destination. |
| `package_pin` | Whether a separately supplied digest matches the original ZIP. A read-only assessment can omit it. |

Only a local compiler-owned native team with a fixed read-only roster can
export. The receipt must record a running or stopped installation with no
update selected. The check cannot establish current process health, pending
effects, state compatibility or historical acceptance of a custom build.

## Export a candidate for a separate review

Obtain `APPROVED_PACKAGE_SHA256` from an independently retained approval of
the **original package.zip**. Copying a digest from this report would only
confirm that the same local bytes are still present. Choose a new file in an
existing review directory outside both the installation and deployment records.

```sh
python -B -m launchkit.portable_migration \
  --receipt "$RECEIPT" --destination "$TEAM_DIR" \
  --package-sha256 "$APPROVED_PACKAGE_SHA256" \
  --export "$REVIEW_DIR/team.json"
```

On success, `exported` is true. The command publishes one private file without
replacing an existing name. Review the roster, model choices, peer edges and
instructions, which can include sensitive text. The portable compiler uses
read-only collaboration guidance and omits reusable application profiles.
The destination must independently approve the candidate digest and supply
its own models, account bindings and policy. Running this JSON requires a
separate compatible host with the [Connect portable team APIs](../../connect/crates/meerkat-connect/README.md#run-a-portable-team-on-meta).
The [local Meta example](../../connect/crates/meerkat-connect/examples/portable_team/README.md)
can check the candidate without starting a runtime. The Forge
export command only creates the review file. See the
[portable handoff](examples/capability-requirements/distribution.md).

## Preserve the current installation

- For `unverified_installation`, check the selected local receipt, original
  paths and package integrity with the existing owner. Keep all historical bytes.
- For `application_requires_original_host` or `unsupported_portable_design`,
  continue using the existing host. Do not remove tools, acquisition roles,
  policies or application code to make a check pass.
- For `review_installation_with_current_owner`, use the original owner's
  recovery procedure. Leave pending operations and their IDs with that owner.
- For a missing or mismatched pin, check the independent approval record.
  For `publication_refused`, check the output location, choose a fresh name
  and reassess the original selection.

Export copies no sessions, credentials, live grants, decisions or operation
journals. Evaluate the candidate in an isolated destination without admitting
production work. To abandon the review, leave the original installation in
service. There is no cutover to undo.
