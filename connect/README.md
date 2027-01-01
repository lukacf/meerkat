# Meerkat Connect

An agent can discover a tool during a task, propose it for review and
continue with the approved operation in the same session. Use Connect on
its own or link it into a host. Forge uses Connect when you design and
operate a team.

| What you want to do | Where to start |
| --- | --- |
| Give an agent a missing tool | [Connect agent](#give-a-running-agent-a-missing-tool) |
| Describe a team and open it in Meta Console | [Forge](#deploy-a-local-team-with-forge) |
| Add Connect to a Rust host | [Library and examples](crates/meerkat-connect/README.md) |
| Use the original Connect 0.9.16 catalog and setup CLI | [Original release instructions](#original-connect-release) |

## Choose a Connect and Forge build

For Core and Meta 0.9.44 or later, look for `colony-v<version>` in
[Meerkat releases](https://github.com/lukacf/meerkat/releases). Match the
exact version and commit of Core `v<version>` and Meta `meta-v<version>`.
Earlier standalone `connect-v` packages and Forge application ZIPs used their own versions.

Use only a target listed on the matching release. Save all three files for
that target, substituting the numeric version without `v` and the target
from the [platform table](../meta/installer/release/colony/README.md#choose-a-download).

- `meerkat-connect-forge-{version}-{target}.tar.gz`
- `meerkat-connect-forge-{version}-{target}.tar.gz.sha256`
- `meerkat-connect-forge-{version}-{target}-index.json`

Follow [Verify and unpack](../meta/installer/release/colony/README.md#verify-and-unpack)
at the selected tag. Use the included private installer on Windows x64.
If the release or your target is missing, you can
[build from source](../meta/installer/COLONY.md#prepare-the-checkout)
on Linux or macOS using a clean Git checkout of the matching Core tag.

## Give a running agent a missing tool

[Try the Excel writer](https://docs.rkat.ai/connect/quickstart#give-one-agent-a-tool)
with the native Connect agent from the [companion build](#choose-a-connect-and-forge-build).

An agent can ask for a connector even when its session started with no
MCP servers. The host can offer public research,
review proposed software and add an approved operation to that same agent.
[Ask for a live departure board in Excel](crates/meerkat-connect/examples/connect_agent/README.md#check-a-live-departure-board-against-a-spreadsheet)
to try registry discovery and compare the workbook with a single live
read. The [Slack-to-Excel exercise](crates/meerkat-connect/PROVISIONING.md)
uses two local servers and a real workbook. Use [`meerkat-connect agent`](crates/meerkat-connect/examples/connect_agent/README.md)
to run the agent in a terminal or link the optional library into your own
host. You can [reuse reviewed installations](crates/meerkat-connect/examples/connect_agent/README.md#keep-installed-tools-for-another-session)
in another session with fresh access requests. An embedding host needs neither Forge nor a Connect executable.

## Deploy a local team with Forge

From the [matching build](#choose-a-connect-and-forge-build), install the
**Meerkat Forge** shortcut using the instructions for your platform.
Packaged Forge requires CPython 3.12 for the same CPU as the download.
Open the shortcut on a private desktop.

1. **Describe** a manual workflow. Ask for a researcher and an editor to
   turn a pasted project update into a brief that preserves the original
   link. Request an optional documentation read for the researcher only.
2. **Refine** the plan. If the read is required at startup, choose
   **Ask Guide to make optional**. Check **Optional requests for operator
   review** before selecting **Use this plan**.
3. Choose **Connect services or manage colony**. Set up the team's model
   access separately from the Guide, then choose **Review team and services**.
   Skip the optional read to use the pasted text alone. To configure it,
   choose **Help me find a service** and describe the public service without
   credentials or private names. Verify the publisher, endpoint, operation
   and inputs before approving setup.
4. Choose **Deploy** to authorize the local host to start the team in the
   background. Wait for confirmation, then choose **Open in Meta Console**.
5. In Forge, use **My deployments** → **Manage colony**. For a configured
   optional read, sign in if needed under **Service access** and grant the
   researcher access separately. Under **Run a workflow once**, enter the
   update. Choose **Review one-time run**, check who receives it and choose
   **Run once**. Use **View results** to check each member's output.

**Daily schedules** lets you repeat the workflow with the same inputs.
Scheduling does not renew grants. Closing Forge leaves the team running.
Choose **Stop colony**, review pending work and choose **Confirm stop**
to stop the host.

### Host and terminal options

The [Rust library](crates/meerkat-connect/README.md) lets a host offer
specific read tools and use Core for grants. A Forge team can travel as
a reviewed JSON file. The destination supplies the local data, model
configuration and operator. The running team needs no Forge process.
After confirming a daily workflow, the operator can
[run it in the background](crates/meerkat-connect/examples/portable_team/README.md#run-without-a-terminal)
with `/background` and close Forge. Core keeps the schedule and Meta keeps the team.
A Rust host can [load the same reviewed destination files](crates/meerkat-connect/README.md#use-the-operators-destination-files-in-a-rust-host)
and apply its own caller checks without running a Connect binary.
A Rust host can also [bind an optional read to a reviewed HTTP MCP server](crates/meerkat-connect/README.md#let-a-team-request-a-reviewed-http-read).
Core handles sign-in, grants, server startup and revocation.

The [Live arcade example](../meta/installer/examples/capability-requirements/live-studio/README.md)
shows a game studio with separate workflows for new games and revisions.
Connect reads a changing report of aggregate visits. The producer gets the
selected version's source and the playtester reviews the revision.

Start with the [portable team example](crates/meerkat-connect/examples/portable_team/README.md).
Use `--check` to inspect the team without calling a model. With reviewed
inputs, use `--interactive` to talk to members and manage their optional
reads. You can [use a local excerpt alongside a reviewed HTTP read](crates/meerkat-connect/examples/portable_team/README.md#use-a-document-from-an-http-service)
and sign in through the host browser. You can also
[add a missing read after the team asks](crates/meerkat-connect/examples/portable_team/README.md#add-a-read-after-the-team-asks-for-it)
and keep the same conversation. On Unix, a member can suggest a public
lookup for one of its missing reads. With `open --find-reads MODEL`, use
[`/connect N`](crates/meerkat-connect/examples/portable_team/README.md#find-a-read-for-a-running-member)
to review the question, find a hosted service and configure the read.
If you have only a description of the need, use
[`/discover`](crates/meerkat-connect/examples/portable_team/README.md#find-a-service-from-a-public-need)
to have Finder suggest registry keywords before you choose a server.
The host restores approved routes on restart without calling the finder.
For manual setup, `/prepare-read`
guides you through setup and `/add-read` accepts an already reviewed file.
After confirmation, the host rebuilds the idle team. Grant access separately.
Let a selected member
[find a hosted recipe](crates/meerkat-connect/examples/portable_team/README.md#find-a-hosted-recipe)
and propose it in a reply. The operator can review the endpoint and
restrict the read to one exact set of public arguments. The
[guided setup](crates/meerkat-connect/examples/portable_team/README.md#prepare-a-missing-read-with-guided-setup)
can create the destination file from that team's missing reads.
The portable team example covers read-only teams. The original Connect
0.9.16 packages below use a separate setup workflow.

## Install and use

For `meerkat-connect agent`, Forge and the colony host,
[choose a matching build](#choose-a-connect-and-forge-build).
The earlier `connect-v` packages below have their own setup and version requirements.

### Original Connect release

Connect 0.9.16 is released for Linux x86_64 with glibc 2.39: its two programs
need glibc 2.39 symbols (read from the released binaries). Both answered
`--version` on a glibc 2.39 host; no other host was run. No macOS arm64
products are part of this release.
Choose a published `connect-vX.Y.Z` tag from [Connect releases](https://github.com/lukacf/meerkat/releases?q=connect-v).
At that tag, read `workspace.package.version` in the root `Cargo.toml` to find
which Core release to install for `rkat`; do not default to the newest Core.
For application hosting, use the Meta version
required by the selected wheel's `native-host` extra and the gateway from the
same Connect release. Connect 0.9.16, for example, shipped with Core and Meta
0.9.16 from one commit. Connect supplies its own Python, Node/npm, integration
library and setup resources.

Set `CONNECT_VERSION` to the numeric part of the published tag you chose.
Check that its assets include the CLI archive and checksum for your platform:

```sh
: "${CONNECT_VERSION:?Set CONNECT_VERSION from the published Connect tag}"
platform=linux-x86_64
archive="meerkat-connect-${CONNECT_VERSION}-$platform.tar.gz"
release="https://github.com/lukacf/meerkat/releases/download/connect-v${CONNECT_VERSION}"
curl -fLO "$release/$archive"
curl -fLO "$release/$archive.sha256"
sha256sum -c "$archive.sha256"
```

Only after the checksum passes, extract the archive and use its binaries:

```sh
tar -xpf "$archive"
export PATH="$PWD/meerkat-connect-$platform/bin:$PATH"
```

Keep the extracted directory together. Then, from the project directory where
you want to use the integration:

```sh
meerkat-connect --realm work
```

Complete model setup if prompted and ask:

> Add an integration that reads Hacker News and give the normal agent read-only access.

Review the selected software and access. Complete sign-in or key entry in the
protected controls if the service needs an account. Once setup finishes, enter
`/quit`, then run a fresh ordinary agent from that same project directory:

```sh
rkat --realm work run --wait-for-mcp --mcp-auth stored \
  "Read the three leading Hacker News stories and summarize them."
```

Use the same realm and project context for both commands. See the
[quickstart](docs/site/quickstart.mdx) for custom roots and the integrated Console.
Core and `rkat` do not depend on Connect; Connect is a separate setup tool.

## Use Connect in an application

An application with the integrated Connect Console can delegate setup from the
original agent, present installation and authentication controls, and return to
the original task in the same conversation. The application supplies login and
a persistent host. The gateway archive and Rust, JSON-RPC, Python and TypeScript
interfaces support this composition; the gateway alone does not install an app.

Connect 0.9.16 ships the complete CLI archive and the gateway archive, for ordinary CLI and
Console setup. Connect 0.9.16 does not support
in-place updates that change an application's tool policy, definition,
instructions or runtime; Forge's Stage refuses them, so keep the existing
installation and state. This limit is read from the 0.9.16 source, where the
refusal and its tests are unchanged since 0.9.14; it was not run against the
released archives. Shared multi-caller setup is an unqualified opt-in,
available only when an application starts the gateway with
`--private-workflow-launch`; ordinary CLI and Console setup stay single-caller.
Do not install over an existing installation to update it.
Development work and its remaining checks are tracked in
[follow-up work](docs/releases/follow-up.md).

Service connectors and agent frontends have different roles. A frontend also
requires the application to own participant identity, audience, routing and
reply delivery. See [host composition](docs/site/guides/host-composition.mdx).

For the development provider-only host API, see the
[Python](sdk/python/PROVIDER-SETUP.md) and
[TypeScript](sdk/typescript/PROVIDER-SETUP.md) guides. Their source-only examples
use a dedicated protected child pipe before any agent session; they do not
qualify the published release or a deployed provider flow.

## Scope

- The Connect 0.9.16 library contains 100 integration identities. That release
  has Linux products only and excludes Playwright. Support covers the declared operations and
  setup profiles; the counts do not claim live authentication with every provider.
- Agents can research integrations outside the catalog and propose supported
  packages. Installation, credentials and access are validated before use.
- Broad frontend/custom-host migration, remote deployment and universal provider
  onboarding remain [follow-up work](docs/releases/follow-up.md).
- REST and an outer MCP Connect entry point are deferred. MCP servers used as
  integrations are included.

See [Connect release notes](https://github.com/lukacf/meerkat/releases?q=connect-v) for platform assets and compatibility,
[BUILDING.md](BUILDING.md) to build from source, and
[source provenance](SOURCE-PROVENANCE.md) for upstream attribution and catalog
identity. The [documentation source](docs/site) contains the full contracts.
