# Export the launch team for a Rust host

To try a team without writing a host, follow the
[local Meta example](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md).
On the destination, run `portable_team open FILE` with the reviewed JSON
download and paste **Project and SHA-256** from the Forge review. The
[local example host](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#open-a-team-from-forge)
can use a fixed excerpt or a reviewed HTTP MCP service for each required
read. Sign in only on the destination. The host can run after Forge exits.

From `meta/installer`, use Forge’s Python environment to compile the [example
Blueprint](blueprint.json) into a single UTF-8 file.

```sh
python -m launchkit.portable_distribution export examples/capability-requirements/blueprint.json team.json
```

See [Hand off a reviewed team](distribution.md) for verification and transfer.
The command runs offline without a Guide session or model credentials. Check
that it exited successfully and review the entire file, including the prompts,
before giving it to the destination. The Rust host needs only the reviewed
`team.json` from Forge. It supplies its own runtime, model credentials, service
adapters, storage and access policy. No Python process runs on its behalf.

In Forge’s Advanced editor, import the [example Blueprint](blueprint.json)
and open **Connections**. You can edit the two reads there, or use **Add
read requirement** to declare them on another fixed read-only team. Select
the member who will make the request. For the example, use `researcher:main`.

| When needed | Operation | Resource | Purpose |
| --- | --- | --- | --- |
| Required at startup | `messages.history` | `launch-channel` | `weekly-summary` |
| Request later for operator review | `documents.read` | `project-documents` | `decision-context` |

Select **Review team**. The deployment ZIP remains unavailable. Under
**Read-only team definition**, inspect the generated file, then select **Save team JSON**.
This saves the same bytes as the command above. After editing the plan,
review it again to refresh the download.

The destination can use Connect's `meta-host` feature with default features
off. Parse the approved bytes with `PortableTeam::parse` and mount the
resolver via `ReadPlanHook`. On each build the hook installs the channel read
and registers the document read behind Core's grant gate. A read-only
member can ask its operator for access in conversation. The operator
grants the specific tool through Meta. Core checks live grants after
restart and on every call. The destination still checks the data binding.

## Share a result between two members

Try the [launch desk Blueprint](team-of-two/briefing.json). The researcher
reads a channel. The editor reads a release calendar and compares its dates
with the researcher's summary. The two members have different service tools.

When a saved Guide design is waiting for service setup, select **Review
tools and exports**, then **Review team JSON** beside **Save tool plan**.
With the [local launcher](distribution.md#open-on-this-computer),
**Set up this colony** opens the review directly. You can still save
files under manual exports. In Advanced,
use **Prepare the destination host**. Check **Workflow data sharing** and
open each step's instructions before saving. Each step receives all inputs
from the person starting the workflow. A dependency passes the previous
step's full output to the next member, even if that member cannot query the
original service. A summary can repeat private data. Review these transfers
separately from service access and peer connections.

Each step names one fixed member. Use plain prompts without double braces.
Forge adds the inputs and dependency outputs to the native workflow.
Saving the file starts no work and creates no schedule.
[Run the briefing](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#run-a-two-member-briefing)
on a host that supports portable workflows. Older hosts reject these files.
On the interactive host you can also
[set a daily time](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#set-a-daily-time)
after checking the inputs and the destination. The host must be running
when work is due. Scheduling a draft and review gives no one permission
to publish it.

## What the file contains

Both versions have six fields.

| Field | Meaning |
| --- | --- |
| `schema_version` | Integer `1` for reads or `2` for teams with build proposals |
| `definition_toml` | Native Meta definition with project ID, inline instructions, provider, model and a read-only profile for each initial member and any declared workflows |
| `roster` | Fixed `DurableAgentSpec` rows with exact identities, profiles, display names and labels |
| `edges` | Resolved peer pairs with endpoints `a` and `b` |
| `entrypoint` | Initial member identity, here `researcher:main` |
| `requirements` | The [service declaration](README.md) for that project, including `needs` and `may_request` |

The host validates the definition, roster, edges and requirements together.
For this example it must resolve `messages.history` on `launch-channel` for
`researcher:main` before that member starts. A later request for
`documents.read` on `project-documents` requires operator review. Transferring
the file grants neither read. The host checks the current account and access
on each use and resolves them again on restore. Peer edges describe the
desired topology. The read-only policy still governs tool calls.

## Supported plans

Every class must have fixed members. Version 1 requires `tools.read_only`
for every class. Version 2 requires at least one optional `build.publish`
write with `review` set to `operator`. A class without the read-only flag
must declare this request for every one of its members. Forge always
emits read-only runtime profiles. All startup requirements and all other
optional requests must be reads. The embedded service declaration still
uses version 1.

Review **Build publication requests** separately from **Requested reads**.
The [studio walkthrough](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#review-a-game-build-locally)
shows how an operator can approve one private HTML file. For a workflow
proposal, assign a different member to respond directly to the producer’s
output. On the destination host, inspect the completed producer step with
`/status RUN_ID STEP_ID`. Use the command it offers to review the exact
HTML and all direct responses from other members. A response never
authorizes delivery. Public delivery and service checks remain separate.

Native memory may be enabled or disabled. The host must support each selected
provider and model. Version 1 supports local Mac and Linux plans with the
default model authentication mode and read-only service operations.

The exporter refuses cloud targets, setup helpers, profile-only classes,
managed model bindings, MCP connections, knowledge services, workspace
tools, notes, built-ins, shell access, WorkGraph, schedules and native tool
bundles. It handles Blueprint data only. Application callbacks, credentials,
operator decisions and live runtime state stay outside the file. Existing
Forge deployment packages continue to reject unresolved service requirements.
