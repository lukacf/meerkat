# Meerkat Connect

## Verify with a real model

Use [standalone acquisition](examples/connect_agent/README.md) to exercise
a provider turn, a real public connector and an operator grant. For the
destination path, [run the colony check](examples/portable_team/README.md#check-a-public-read-with-a-real-model).
It verifies a real Finder turn, a member tool result and a restart. Both
require explicit provider settings and external calls. Scripted fixtures
below test protocol details only.

## Embed Connect in a Rust host

From the workspace root, use this dependency for `meerkat_connect::embedded`.

```toml
[dependencies]
meerkat-connect = { path = "connect/crates/meerkat-connect", default-features = false }
```

The host keeps its own session and dispatcher. The base library uses Core
and the Toolkit read adapters. It leaves out Meerkat Runtime, Toolkit's
setup catalog and store, the terminal, Meta and Forge. To check the
normal and build dependencies of the supported configurations, run
`python3 connect/scripts/check-embedded-dependencies.py`. Inspect the
base dependency graph with
`./scripts/repo-cargo tree --locked -p meerkat-connect --no-default-features -e normal,build`.
The crate's development dependencies include native host fixtures for tests.

The [`meerkat-connect agent` command](examples/connect_agent/README.md) lets
a single agent acquire tools in a terminal. Use `agent-host` for an
embedding host or `agent-cli` for the terminal with default features off.
Both leave out Meta and Forge. With `--registry-search` the agent can
[find a hosted MCP server](examples/connect_agent/README.md#discover-a-hosted-server)
in the public directory for operator inspection. With a trusted Node executable, try
[`/workbook`](examples/workbook/README.md) to offer an Excel writer
mid-conversation without preparing a separate recipe.

The default `cli` feature enables the agent terminal and `setup`. The
`setup` feature includes the native conversation, Forge support and the Unix
host adapter. The `console` feature adds the application gateway and also
enables `setup`.

### Provision a tool for the current agent

See [provisioning](PROVISIONING.md) to let a standalone agent discover
software outside its runtime, submit a proposal for review, request access
and use a newly attached local server. No team definition is required.

### Find a missing integration

Check the member's permitted Core catalog first, including deferred tools.
To offer discovery beyond that catalog, compose `RecipeTools::new()` into
the same dispatcher chain. It exposes `list_integration_recipes` and
`read_integration_recipe` with default features off. Both read the bundled
public inventory. They cannot inspect private accounts, install anything
or promise a member access. Offer this inventory only to members who need it.

With `mcp-host`, use `RecipeTools::hosted_reads()?` for a narrower inventory.
It offers complete retained bundles whose strategies all describe hosted,
account-bound, read-only HTTP MCP services. The operator can compare a
proposal to `hosted_read::candidates()?` and call `HostedReadPin::resolve`
to get the endpoint from the reviewed bundle. Match the package identity,
strategy and `library_digest`. The package digest alone omits the MCP
configuration. The host must still verify the live service and operation.

For operator-assisted setup, use `hosted_read::HostedSuggestions::new`
with the project, the missing optional reads from the current plan and
the set of members allowed to discover recipes. Install only the dispatcher
returned by `for_member` for the trusted member identity. This works with
`mcp-host` alone. A portable Meta team prepares the same choices for you
in `PreparedMetaTeam::hosted_suggestions`.

An exact recipe read can return `review_options` for that member's missing
reads. The member can quote a reference in a reply. Use `lookup` on the
current host's choices to display the scope and recipe for review.
References are public, deterministic suggestions. They contain no proof
of authorship or approval and create no pending work. See the
[operator walkthrough](examples/portable_team/README.md#find-a-hosted-recipe).

### Install a scoped read in a session

Use a `PreparedRead` when the host can already supply one operation on one
resource. Its adapter owns the account, live binding revision, caller checks
and final data access. Pin the revision again at the point of use.

```rust
use meerkat_connect::embedded::{EmbeddedConnect, PreparedRead, RegistrationError};
use meerkat_core::{SessionId, service::SessionBuildOptions};
use std::sync::Arc;

fn install_history(
    session: SessionId,
    build: &mut SessionBuildOptions,
    history: Arc<dyn PreparedRead>,
) -> Result<(), RegistrationError> {
    EmbeddedConnect::new(session, "messages.history", "launch", history)?.install(build)
}
```

This is a required read. Use a read plan below for optional access.
Install once per session build before Core composes the catalog. The
adapter supplies a stable name and schema. A changed or withdrawn revision
closes that binding even if the model saw the old tool in its prompt.
Reserve distinct tool names across the host, including other dispatchers.
Keep each granted name bound to one account, resource, operation and purpose
for as long as any session, decision or grant can refer to it.

### Who decides what

| Fact | Owner |
| --- | --- |
| Requested team, member and service requirements | Forge's portable declaration |
| Deployed roster, member and session | Meta's runtime |
| Scoped operation, tool definition and live data binding | Destination adapter |
| Catalog visibility, held decisions, grants, expiry, revocation and call admission | Core |
| Configured MCP startup and transport | Core factory and MCP router |
| Selected artifact bytes and generation | Destination team selector |

Connect maps declared operations to trusted adapters and passes gated names
to Core in the same build. A selected artifact, recovered transcript or
available provider never serves as approval. An operator can withdraw a
record at the provider independently of revoking a grant in Core.

### When to model a lifecycle

Embedded Connect has no separate approval machine. After a restart, ask
Core for the current decision and grant. A transcript can still say
“approved” after the operator has revoked access. A local copy of that
decision would give the host two answers to the same question.

[Team selection](#select-a-version-and-recover-it-after-restart) needs
one conditional write. Even a rollback advances the revision, so an old
writer cannot win simply because the original digest is active again.
The selector has no work to resume between choosing a file and starting
the team. The host owns startup.

Revisit this boundary if Connect takes responsibility for completing a
multi-step operation across crashes. For example, an installer may need
to recover after an external install succeeded but before it recorded
the result. First check whether an existing owner can handle recovery.
If Connect owns a new lifecycle, specify its transitions once, generate
the Rust kernel and TLA+ from that definition, and check interrupted
effects, duplicate requests and concurrent recovery with TLC.

### Ask for a read on an existing MCP connection

If Core already makes the tool available, use it directly, including through
deferred discovery. When the host has mounted a provider but gates the
server, it can offer `request_connected_read` to a session allowed to submit
durable decisions. A request writes a proposal. A strictly read-only team
needs the host to handle requests outside its read-only turn.

1. Choose a provider operation whose **entire input space** is confined to
   the intended account and resource. Only the host can mark it read-only.
   A grant covers a published tool on a server, including every argument
   the provider accepts. Never map a channel alias to a search across a
   whole workspace.
2. Use the session's runtime surface for the trusted router, process its
   initial connection notifications and review its exact catalog. Map an
   operation and resource to one published name, purpose and requested
   duration. Rebuild the mapping after a router refresh. Retire pending
   decisions and live grants before replacing a server or reusing a name.
3. Construct `McpReadRequests::new(&bindings, router.clone(), reads)?` for
   a session, or `McpReadRequests::for_member` with the build's trusted member
   and live incarnation. Compose it alongside the same router. Configure the
   runtime's grant decision host and the build's `GrantGatedTools` for that
   server. The request never starts or configures a server.
4. The model supplies only `operation` and `resource`. Core returns a decision
   ID, deadline and actual proposed lifetime. A joined request keeps its
   original lifetime. An issued decision records what happened. Current
   visibility, policy and admission still govern each ordinary named call.

The [stdio test](tests/connected_read.rs) starts a local fixture, asks for
one read, approves it through Core, checks the single server call and revokes
the grant. It also tests an ungated server and a stale router snapshot.

### Request a configured server before it starts

For a stable operation the host has already reviewed and configured,
use `McpReadRequests::configured(&bindings, reads)?`. Configure the same
server on the build and gate it with `GrantGatedTools::with_mcp_server`.
The host must know the operation and its entire argument scope before
making this mapping. Never use this constructor to bypass a failed check
of a live catalog.

Connect translates the chosen operation and resource to Core's
`ToolGrantTarget::McpServer` with one published tool name. The ordinary
`request_tool_grant` tool accepts names and families. A bare name would lose
the server constraint. The scoped request uses Core's same
`SessionToolGrants::request_grant` and returns its decision phase and IDs.
Core decides whether to join a pending request.

A configured server left unattached at build time starts under a live grant
at the **next build**. For an already attached server, Core can update
access at a turn boundary. Connect never starts a process or changes a live
attachment. A host using governed live attachments keeps its own existing
attachment path.

Run the [local provider tests](tests/connected_read.rs) with
`./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features --features setup --test connected_read`.
They need Python 3 at `/usr/bin/python3` or an absolute `CONNECT_FIXTURE_PYTHON`.
The fixture uses an explicitly trusted test host and a scripted model.
The configured-server test serializes the session and reopens Core's
SQLite stores while the request is pending, between approval and issuance,
after issuance and after revocation. It verifies that the pending request
joins the original decision and that only one grant and one read occur.

### Request an account-bound HTTP read before login

With default features off, enable `mcp-host` for
[`FixedHttpRead`](src/fixed_http_read.rs). Use a dedicated host factory
and a server whose operator has reviewed a single read.
The descriptor must select the expected OAuth account, permit exactly that
raw operation and give it one explicit published name. The service must
limit the result to the intended scope given the exact reviewed arguments.

By default the operation must accept `{}`. For a resource selected by
public fields, bind the complete object before registering the read.

```rust
let document = document.with_public_arguments(serde_json::from_value(
    serde_json::json!({"method":"get", "owner":"example-org", "repo":"trail-map", "issue_number":42})
)?);
```

The destination must keep these values fixed for the lifetime of the
mapping, including pending decisions and restored grants. The member and
its model may see them before approval. Keep private data out.

1. Construct `FixedHttpRead::reviewed` from the trusted destination config,
   service access, purpose and requested lifetime. Extend the session's
   gates with `read.gate()` on every build. Register `read.request()`
   through `McpReadRequests::configured` before adding the server.
2. On a matching held decision, use Core's `HostAuthService` with
   `read.identity()` to check account status. When needed, offer login on
   the operator channel and verify the selected account there. Login alone
   cannot issue the pending grant.
3. After Core approval, supply the same configuration from `read.server()`
   and the host's OAuth resolver on the next session build. Use the read
   as its MCP call context provider. It checks the descriptor, operation
   and exact argument keys, types and values before transport. It refuses other destinations,
   so never replace a provider that owns other policies.

The [HTTP test](tests/connected_read/onboarding.rs) exercises a local
OAuth callback, a scoped call and native revocation while the account
stays connected. The [process-loss test](tests/connected_read/restart.rs)
kills successive local hosts between committed steps of the stdio flow.

Run the two host suites independently from the repository root on Unix.
The connected-read fixtures use loopback and a local Python interpreter.

```sh
./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features mcp-host --test connected_read
./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony
```

### Resolve a team’s service requirements

For a Rust host that already has a reviewed application, pass its portable
service declaration to `ReadPlan::parse(expected_project, bytes)` once.
Forge’s `compile_requirements` writes this JSON. The host owns the expected
project, the roster, the member identities and the service accounts. A
declaration cannot supply any of those bindings. A Python package target
without this resolver still rejects plans with unresolved requirements.

Implement `ReadResolver` over the host’s local adapter registry. Verify the
purpose, effect, resource, member and actual account at resolution. Use
`plan.for_member(session_id, member_id, &resolver)` for each member build.
Leave the tool chain unchanged for `Ok(None)` and stop that build on errors.
This resolver supports reads only.

- For `needs`, return a live approved adapter from `required`. Its named
  tool is available from the first catalog, subject to Core filters.
- For `may_request`, supply an eligible adapter from `operator_reviewed`.
  Install the result with `reads.install(build)?` just as for required reads.
  Standalone installation extends Core's `grant_gated_tools`. For a member
  the native profile must already gate each name. A session-only gate would
  hide the tool without giving the operator a grant target.
  Configure Core's grant host for any session that accepts requests.
  When permitted by policy, a member uses Core's `request_tool_grant` by
  name. On a strictly read-only turn the operator can use the host's
  grant surface. The named tool stays gated until a live grant covers it.

On resume, resolve the same plan again. Core recovers decisions and grants.
Connect stores no local proposal journal or approval result.

### Supply a host-owned record

If the host already has a reviewed excerpt of a document or channel,
`SnapshotCatalog` implements `ReadResolver` for that data. It accepts only
zero-argument reads. No path, query, network address or account can be
selected through a tool call. Supply only the content the member may see.

```rust
use meerkat_connect::embedded::{Id, ServiceAccess, SnapshotCatalog, SnapshotScope};
use meerkat_core::ToolDispatchContext;
use std::num::NonZeroU64;

fn destination(
    excerpt: serde_json::Value,
    revision: NonZeroU64,
    eligible: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
) -> Result<(SnapshotCatalog, SnapshotScope), Box<dyn std::error::Error>> {
    let mut catalog = SnapshotCatalog::default();
    let document = SnapshotScope {
        project: Id::new("launch-brief")?,
        member: Id::new("researcher:main")?,
        access: ServiceAccess {
            operation: Id::new("documents.read")?,
            resource: Id::new("project-documents")?,
        },
        purpose: Id::new("decision-context")?,
        operator_reviewed: true,
    };
    catalog.insert(document.clone(), "launch_decision", "Read the launch decision",
        revision, excerpt, eligible)?;
    Ok((catalog, document))
}
```

The host supplies the scope from its own policy. Before starting a session,
iterate `team.plan.requirements()?` and report rows for which
`catalog.contains(&row)` is false. The example above still lacks the
startup channel. Register that excerpt separately with `operator_reviewed:
false` only if the host authorizes startup access. Inventory matching alone
does not imply readiness. The runtime still checks names, caller eligibility
and any required operator decision.

Wrap the catalog in an `Arc` and pass a clone to `ReadPlanHook::new`. Keep
the original handle. Calling `catalog.revoke(&document)` permanently withdraws
the record from all its sessions. Revocation cannot retract an entered read
or prior transcript. Fence older builds and use a new catalog with a new
revision when replacing data or authority. Use a custom `PreparedRead` for
a live query against a changing service.

The [portable team test](tests/mobkit_setup_member/portable_team.rs) supplies
both records and checks that a restart cannot grant optional access.

### Run a portable team on Meta

The optional [`meerkat-colony` host](examples/portable_team/README.md) runs
a Forge export with no custom Rust code. Build it from the workspace root
with `colony-host`, which includes `meta-host`. This build needs no
development dependencies. No release binary is published.

```sh
./scripts/repo-cargo build --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony
```

Use `--interactive` for chat and operator review, or drive Meta’s native
JSON-RPC over trusted local stdio.

For repeat deployments, `portable::destination::StartupCatalog` can
[suggest exact live reads](examples/portable_team/README.md#reuse-live-reads-during-setup)
for a new team from a private, independently reviewed destination.
Revalidate the new destination and obtain authorization for the new members.

Use `default-features = false, features = ["meta-host"]` on the dependency
above to add Meta's session hook without building Connect's setup adapter,
terminal or gateway. A standard Rust host can read a reviewed `team.json`
exported by Forge. No Python process participates in the running team.

1. Verify the entire artifact against the destination's approved digest.
   This includes instructions, provider and model choices. Load the same
   artifact on restart. Project name matching alone cannot validate it.
2. Parse the original bytes for the approved project. Supply destination
   adapters for teams declaring reads. A team without
   reads can use `team.into_meta_builder(None)?`.
3. Complete the returned Meta builder with the host's model provider,
   continuity and module configuration. Send the first message to the
   returned entrypoint.

```rust
use meerkat_connect::portable::{PortableTeam, host::HostReads};

let team = PortableTeam::parse("launch-brief", approved_bytes)?;
let reads = HostReads::new(resolver);
let (builder, entrypoint) = team.into_meta_builder(Some(reads))?;
```

The builder installs a fixed roster, symmetric peer links and the session
hook. Keep those settings in place. The hook checks the runtime-assigned
member, profile and realm at each build. A missing required operation stops
that member's build.

#### Use the operator's destination files in a Rust host

For a workflow, call `team.workflows()?` before handing the team to Meta.
Each [reviewed workflow](src/portable/workflow.rs) exposes its fixed steps,
members and transfers. Compare `matches_definition` against the runtime's
current definition before launching. Pass `request(params)` as the parameters
of one `meta/run_flow` call. This binds each role to its exact roster member.
All steps receive the activation object. Each declared dependency shares
its entire output, including any information a member copied from a read.

Use `admitted` on Meta's result to obtain the run ID. An unverified reply
requires checking the native ledger before retrying. Pass that ID and the
`meta/flow_status` result to `status` to check the recorded workflow, role
targets and native state. See the [two-member run](tests/portable_http/flow.rs)
or [try it locally](examples/portable_team/README.md#run-a-two-member-briefing).
The host needs no Forge process or independent workflow scheduler.
The interactive host can [run a reviewed workflow daily](examples/portable_team/README.md#set-a-daily-time).
Core owns the calendar. Each occurrence uses its delivery key to start
one Meta run with the reviewed role targets. The operator approves the
schedule separately from any release. The [studio example](examples/portable_team/README.md#review-a-game-build-locally)
lets that operator inspect and save a private HTML proposal from the
original completed workflow, together with feedback from a different
member displayed during review. Only the HTML goes into the release file.

With `meta-host`, the same library reads the [base destination](examples/portable_team/launch-brief.history.json)
and [additional reads](examples/portable_team/launch-brief.decision.json)
used by the operator. The host supplies the approved bytes and a check
for each local excerpt. For example, a host serving one session can
restrict every excerpt to that session.

```rust
use meerkat_connect::portable::{PortableTeam, destination::DestinationReads};

let team = PortableTeam::parse("launch-brief", approved_team)?;
let destination = DestinationReads::parse(
    &team,
    Some(reviewed_history),
    [reviewed_decision],
    move |_scope, caller| caller.origin_session_id() == Some(&allowed_session),
)?;
let reads = destination.host_reads(None)?;
let prepared = team.prepare_meta(Some(reads))?;
```

The three inputs here are byte slices and `allowed_session` is a
`meerkat_core::SessionId` obtained by the host. For a team with several
sessions, check the supplied scope and dispatch context against the
host's current policy. The callback runs when the record is used.
Keep it fast and free of side effects. To withdraw a local record, use
`destination.snapshots().revoke(&scope)`. Core still checks the member's
session and any required grants.

For refreshing reports, use `DestinationReads::parse_with_reports` or
`LocalDeployment::with_reports` and supply a `ReportSource`. The default
constructors refuse report bindings. The host reader checks the location,
scope and age of each report and must return only data fit for the member.
The [Unix example](examples/portable_team/README.md#give-a-member-a-fresh-local-report)
uses a private file. Other embedded hosts can use `SnapshotCatalog::insert_live`
to read fresh values directly from their own scoped data source. The
revision identifies the approved source and scope. A change of source
requires a new review. Caller policy is checked before and after loading.
Withdrawal suppresses an outstanding result.

For an [HTTP destination](examples/portable_team/launch-brief.destination.json),
pass `Some(resolver)` to `host_reads`. Use the same Core MCP resolver the
operator uses for this project's realm. The local excerpt check only
applies to snapshots. Both HTTP paths use native MCP policy. Optional
reads require a Core grant. The destination's explicit `startup_http_reads`
authorize required reads for the deployment without a separate grant.
Check every `startup_servers()` account with Core's `HostAuthService`
and call `verify_startup_http(resolver, &egress).await` on the destination
before starting Meta. Supply the runtime's resolver and egress policy.
The probe checks that each service lists the operation. It cannot ensure
a future member connection or invocation succeeds.
Keep `http_reads()` private to the host because its routes include account
identity. Use `hosted_recipes()` and `prepared.optional_reads` for review.

The parser checks the project and every supplied scope. The
`prepare_meta` step checks the roster, profiles and grant targets. To
start with just the history, supply `[]` for additional files and pass
`reads.allow_unconfigured_optional()` to the preparation step. Inspect
`prepared.unconfigured_reads` for what still needs setup.

Verify the team and every destination file against independent review.
Keep the same base and ordered additions on restart. Parsing and preparing
are in-memory operations. An existing team also needs its selected
generation, pinned inputs and Meta definition checked before resuming.
For a persistent host, use the same startup path as the operator below.

#### Start or resume a local team from Rust

With `meta-host` enabled, [LocalDeployment](src/portable/local.rs) accepts
an approved team, an optional base destination and an ordered list of
approved additions. It permits missing optional reads. Required reads
must resolve before the first selection. This example uses only local
snapshots and the host's existing access check.

```rust
use meerkat_connect::portable::local::{LocalDeployment, ReviewedFile, Start};

let deployment = LocalDeployment::new(
    "launch-brief",
    ReviewedFile::new(team_bytes, &approved_team)?,
    Some(ReviewedFile::new(history_bytes, &approved_history)?),
    [ReviewedFile::new(decision_bytes, &approved_decision)?],
    permits_snapshot,
)?;
let local = deployment.prepare(state_root, Start::Open, |_| {
    Err("this host does not serve HTTP reads".into())
}).await?;
let runtime = local.prepared.builder.meerkat_config(config).build().await?;
```

Supply the three digests from independent review. Use a private
`state_root` and keep the files outside Forge. For an HTTP destination,
the resolver factory receives `None` for preflight. It receives the
canonical generation directory only after Meta acquires the claim.
Use the same host realm in both cases. Keep the live account service for
operator actions. The [host implementation](src/colony/main.rs) shows
how to connect it. Preserve the prepared builder's storage and session
hooks. Build it once, and wait for a clean shutdown before restarting.

To add one file to a running team, retain `local.selection`, review the
new file and Meta epoch, stop the idle team and provide the complete
ordered inputs with `Start::Append { epoch, expected: Some(&selection) }`.
The update receipt comes from Meta. Adding a route grants no access.
After an interruption retain the same files, inspect the current epoch
and follow the [recovery procedure](examples/portable_team/README.md#restart-and-recovery).
An old file cannot be dropped or silently replaced.

For a different team design, stop all hosts before switching selections.
Use `deployment.open_selection_store(state_root)?` and
`TeamSelector::new(&store, "local", "launch-brief")?` for the existing
destination. A switch or rollback creates a new generation. Supply its
reviewed files again. Meta enforces one host per generation. The
application must serialize switches between generations.

#### Keep optional names stable

For local optional reads the destination supplies `ReadResolver::reviewed_tool_name`
before the member exists. The builder adds these names to the native
member profiles. The read plan binds each name to its exact scope.
Every fresh or resumed build checks the adapter's published name against
that binding and the member's gate. Swapping two names on one member
fails even when the set of gated tools stays the same.

Use `team.prepare_meta(Some(reads))?` to get the builder, entrypoint and
`optional_reads` together. Display that mapping to operators. Query Meta
for current grants. Keep mappings stable across boots while a decision or
grant can survive. The in-memory check covers one prepared plan.

By default an optional read without an adapter name fails preparation.
Use `HostReads::new(resolver).allow_unconfigured_optional()` to start with
those reads listed in `prepared.unconfigured_reads`. The member can ask
for them in a reply. They have no tool or grant target. Required reads
still have to resolve. Prepare the original team again with the added
adapters. For a persistent team, compare the proposed `prepared.definition`
to the current definition and use Meta's native declaration procedure.
The [local host](examples/portable_team/README.md#add-a-read-after-the-team-asks-for-it)
shows how to keep earlier bindings stable while adding a scope.

A custom host installing `ReadPlanHook` directly must declare the gate on
the profile itself. Call `plan.with_reviewed_names(resolver)?` before
installing the hook to check each scope at registration. With an unbound
plan the host owns the mapping and the hook checks gate membership.

Portable v1 profiles are read-only. Filing a durable grant request writes
a decision, so these profiles hide `request_tool_grant` through the native
tool policy. Each member gets its own optional operations, resources and
purposes with guidance to ask the operator in a reply. This creates no
pending decision. The operator can match the attributed request against
the [checked destination report](examples/portable_team/README.md) and
grant the named tool through Meta. Chat cannot open a gate. An ordinary
host that permits durable requests can still offer Core's request tool.

For each configured optional read, the member receives a short review
line derived from its own identity, operation, resource and purpose.
An interactive host can highlight the corresponding `optional_reads`
entry by comparing the final line of a complete, attributed reply to
`ReviewedRead::review_line()` for that member. Only use this as a display
hint. The local list provides the tool and destination details. Always
query current access through Meta. After setup, Meta delivers the updated
instructions in the same conversation.

#### Handle a proposed build

For portable version 2, `team.publication_requests()` and the
`publication_requests` field of `PreparedMetaTeam` describe which members
can ask an operator to review a build. No write enters the session read
plan. Check the proposals before accepting a team. If you support them,
bind each review to the original member session, tracked turn, exact
destination and immutable artifact. Meta owns the approval decision.
The [local host](examples/portable_team/README.md#review-a-game-build-locally)
stores the decision before writing one private HTML file. A raw JSON-RPC
session does not implement this delivery step.

#### Review one service write in a running colony

A portable version 3 team can declare a service write under `may_request`
with `effect: write` and `review: operator`. Check the member, operation,
resource and purpose in `team.write_requests()`. The member keeps its
read-only profile. A completed workflow step can propose a call. Only the
destination host can run it, and each call needs a separate decision.

1. Open **Service writes** in the running colony's browser controls.
   Choose the service for a declared write. Use an approved public service,
   a new public HTTPS MCP endpoint, or the member's own configured optional
   account service. For an account service, first confirm sign-in under
   **Service access**.
2. Check the publisher, address and raw MCP operation independently.
   Type `inspect` followed by a space and the domain. Choose **Inspect write
   destination** to contact the service and list its tools. Check the
   account, operation and input schema before **Save write destination**.
   Saving pins that definition for this scope. It sends no write.
3. Run the workflow and refresh the controls. The host checks the final
   line of a completed, attributed step against the member's declaration.
   The list shows up to 32 matching proposals. The oldest pending requests
   come first. Any remaining slots show recent decisions. Refresh after
   each decision to see more. An incomplete list can also mean the host
   could not verify a run.

   For example, a workflow step might finish with this line.

   ```text
   Propose write {"operation":"issues.create","resource":"tracker","purpose":"record-bug","arguments":{"title":"Fix duplicate receipt"}}
   ```

4. Choose **Review proposed write**. Verify the run, step, member, account,
   exact endpoint, raw operation and **every argument**, including recipients
   and any embedded data. Service descriptions and member output are untrusted.
   Confirm the checkbox and choose **Approve one write** only if the full
   request is intended. **Cancel** leaves the proposal pending. To decline
   permanently, choose **Review rejection** and **Reject proposal**.

| Receipt | What to do |
| --- | --- |
| Acknowledged | The service returned a non-error MCP response. Verify the actual change at the service. |
| Uncertain | The call may have reached the service. Check there using the recorded request and workflow details before considering a new proposal. |
| Refused | The host or Core stopped the write before dispatch. Review the current deployment and access. |
| Rejected | The operator declined this proposal. No write was sent. |

Keep the deployment's private state directory across restarts. The
[write ledger](src/provisioning/write/ledger.rs) records one durable claim
per originating workflow step. A second approval, a changed proposal or a
restart cannot dispatch that step again. A fresh workflow run has a new
request ID and can produce a second real effect. Never rerun a workflow to
resolve an uncertain write.

For a local protocol check, run the following from the repository root.
The [tests](src/provisioning/write/tests.rs) use a loopback HTTP server
and Core's MCP client. They cover changed definitions, concurrent approval,
grant refusal, a non-error response, an MCP error, a redirect and cancellation after
the service receives the request. No external service or account is needed.

```sh
./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features agent-cli,colony-host --lib provisioning::write
```

#### Let a team request a reviewed HTTP read

A Rust host can bind a `may_request` row to a dedicated HTTP MCP server
using `with_http_read`. For a `needs` row, use `with_startup_http_read`
only after independently authorizing that binding and checking readiness.
Neither API can consume the other kind of declaration.
The [local host](examples/portable_team/README.md#use-a-document-from-an-http-service)
can load a reviewed HTTP destination and handle sign-in. The
[HTTP integration test](tests/portable_http.rs) shows the
same Forge declaration running with a local history and a remote document.

Build a `FixedHttpRead` from the destination's reviewed configuration.
Check the result scope for the exact argument object, which defaults to
`{}`. Keep the arguments, URL, published name, account and scope
fixed while sessions or decisions can refer to them. Forge supplies none
of the connection settings. Use the destination's Core `HostAuthService`
bound to the team's realm for both operator login and the MCP resolver.

```rust
use meerkat_connect::{embedded::Id, portable::{PortableTeam, host::HostReads}};
use std::sync::Arc;

let team = PortableTeam::parse("launch-brief", approved_bytes)?;
let account = Arc::new(auth.mcp_oauth_authority()?);
let reads = HostReads::new(local_resolver).with_http_read(
    Id::new("launch-brief")?,
    Id::new("researcher:main")?,
    document.clone(),
    account.clone(),
);
let prepared = team.prepare_meta(Some(reads))?;
```

Give each HTTP route a distinct server name. Clone the same resolver
`Arc` for every route on one member. An HTTP-only team can supply
`Arc::new(SnapshotCatalog::default())` as its local resolver. The
composition installs the MCP call context provider on the returned builder.
Keep it in place alongside the roster, topology, definition and session hook.

To let a member with a `may_request` entry research a missing service,
use `reads.with_hosted_discovery(Id::new("researcher:main")?)` before
preparing the team. The member can look up a public recipe and suggest it
in a reply. The [operator walkthrough](examples/portable_team/README.md#find-a-hosted-recipe)
shows how to review it and add a destination later.

1. Show the operator the member's requested scope and the matching
   `prepared.optional_reads` entry. Check `document.identity()` through
   the host and handle sign-in privately. Login leaves the grant unchanged.
2. On operator approval, send the entry's identity and `entry.target()`
   to `meta/tool_grants/grant` with the approved duration and reason.
   The target names one server and one published tool. Use the same
   mapping when checking `meta/tool_grants/list`.
3. Follow the receipt. For `at_next_build`, the first delivery to a new
   member can start the server. For a running member, wait until it is
   idle and use `meta/respawn` to rebuild while keeping its session, or
   wait for the next normal rebuild. Connect never interrupts a turn.
4. Revoke the exact grant ID through `meta/tool_grants/revoke`. Core
   checks the grant even if the model remembers the tool name.

The test exercises first delivery, respawn and a fresh runtime reopening
persistent state. It uses a scripted model, a loopback OAuth service and
an in-memory account service that stays alive across the runtime restart.

The [two-member test](tests/mobkit_setup_member/paired.rs) starts the
[launch desk](tests/fixtures/portable/paired.json) and checks the live peer
link. The researcher can read the discussion and the editor can read the
calendar. Each sees only its own read tool.

The [portable team test](tests/mobkit_setup_member/portable_team.rs) runs
the single-member [example](tests/fixtures/portable/team.json) twice with
Meta continuity and a scripted provider. Its strictly read-only profile
can read required data on both boots. Core refuses the optional read
without a grant, including when the member guesses its name. On the
resumed host, the operator grants and revokes the read through Meta's
normal RPC surface. The next turn sees the change in each direction.

### Select a version and recover it after restart

Use [TeamSelector](src/portable/selection.rs) when the destination needs to
pin a team across restarts. Keep immutable team files and approvals at the
destination. The store holds the active and preceding digests, a revision
and an activation ID. It stores no files, approvals or credentials.

```rust
use meerkat_connect::portable::selection::{ContentDigest, TeamSelector};

let selector = TeamSelector::new(&store, realm, "launch-brief")?;
let digest = ContentDigest::parse(approved_sha256)?;
let selected = selector.activate(None, &digest, bytes, &ready).await?;
let (_, team) = selector.recover(selected.revision, &digest, bytes, &ready).await?;
```

Supply a read-only async readiness check over the parsed team. Check every
member, model, connection and review path against destination policy. On
restart load the current revision, independently approved digest and file,
and call `recover` again. The [host test](tests/mobkit_setup_member/portable_team.rs)
uses the returned team for a real Meta build.

For an update pass `Some(reviewed_revision)` to `activate`. For rollback
call `rollback` with the reviewed current revision and the separately approved
previous file and digest. Both operations rerun readiness and advance the
revision. If a write outcome is uncertain, re-read the selection before
taking further action. The host must still stop or fence the old runtime,
apply current permissions and handle a failed startup. Selecting a file
does not switch a running member or restore earlier access.

## Native conversation

This page distinguishes current private source wiring from historical component checks. The standalone product still awaits native and installed-product qualification. Current native composition depends on the selected candidate sources, not merely the older released version numbers in the historical examples below. See the [development status](../../docs/releases/follow-up.md) and [availability](../../docs/site/availability.mdx) for qualification limits.

The historical verification reports, dependency map, product plan and reproducer named below belong to the private development repository and are not included in this source export. Their descriptions retain the original qualification limits. See [source provenance](../../SOURCE-PROVENANCE.md) for the export boundary.

With a coherently assembled private product, run `meerkat-connect` in an interactive terminal, or `meerkat-connect --realm main` for an explicit realm. The source implements this sequence:

1. Choose a stored realm or name a new one. Connect verifies and prepares its supplied resource bundle, then asks for protected setup-helper access. Accepted realm, configuration and grant changes can remain saved if later setup stops.
2. Use the selected model's existing credentials, create its first supported API-key connection, or follow the terminal's configured sign-in/key-entry flow. `--choose-model` opens model setup. Review the setup assistant's model and tools before the conversation opens.
3. Describe the task, for example, "Add tools for reading Hacker News, with read-only access." The agent can use the catalog or research another integration, then request the exact available installation and access reviews. Enter credentials only in the protected controls, never in chat.
4. Read the reported installation, account, configuration and grant outcomes separately. After confirmed setup shutdown and cleanup, the host can finalize the reviewed change and resume this same setup conversation with its actual result. Additional integrations need fresh checks and reviews.

This continuation does not establish successful service use or resume an unrelated exited `rkat` command. Run the business request through an ordinary agent in the selected realm under current native policy; fresh-session use still needs the corresponding acceptance evidence. There is no `rkat connect` command. REST and outer-MCP Connect entry points remain deferred; MCP services used as integrations remain in scope.

Ordinary `meerkat-connect` now lets the agent request the paired host selection after hearing the person's frontend request. No `--paired-host` flag or service/frontend mode menu is required. `paired_host_select_host({})` pauses conversation progress and asks for the running host and a remembered or memory-only pairing choice in the protected terminal. The original native session, provider binding and history remain in place. The model receives a nonsecret selection result and current tool availability; the origin, code, cookie and credential-store choice are not supplied as model arguments or results. Once captured, the host cannot be replaced in that conversation. `--paired-host <origin>` pairs with the selected host before the conversation while retaining the same checked service preparation capability for hybrid setup; host selection is not offered again.

Selection is a mutating human handoff, so the native caller's read-only or narrower policy can refuse it before any prompt or host request. It authorizes no frontend submission, secret creation or cancellation: those retain their separate exact native decisions and uncertainty restrictions. Native configured global/per-tool timeouts are unchanged. When the protected interaction is active, expiry, cancellation or a lost handoff makes the terminal cancel and join the turn and exit without pairing retries; any host enrollment already completed remains host-owned. A confirmed paired client becomes visible only when the still-live native tool call consumes the private terminal handoff. Native aggregate turn limits may still prevent a subsequent model answer.

Ordinary CLI startup locates and prepares the supplied service bundle before model setup, paired host pairing or conversation input. The protected helper review and native setup stage precede `open_native_setup`. Once the conversation opens, `toolkit_prepare_services({})` exposes that retained setup connection; it does not authorize a replacement preparer or bypass install review. The native router owns connection readiness and catalog publication. The older lazy-services report records its historical composition and limits, not the current standalone startup sequence.

The ordinary session offers `list_integration_recipes` and `read_integration_recipe` after native setup opens. List up to 20 compact summaries, optionally using an exact package `name` chosen by the agent. All matching publishers and versions remain in stable identity order; preserve the name, snapshot and cursor when paging. Read a listed identity and digest for its complete provenance, assessments and requirements. The inventory combines the canonical 101 adopted entries and 10 discovery recipes without changing their separate origins, roles, scoped operations, strategies or evidence. It performs no semantic matching, ranking, host request, credential access or execution. Native caller policy still applies; after an uncertain effect, the existing exact-status restriction also refuses these reads.

Recipe metadata is investigation evidence, not a statement that this platform has matching resources, an installed integration, an authenticated account or runtime readiness. The agent can investigate outside the inventory using its available public research tool. If concrete runtime preparation is needed, the actual supplied bundle and its native `setup_catalog`/`setup_catalog_entry` observations remain separate. Rust console hosts can attach the same public `RecipeTools` dispatcher as described below; the six-tool paired host preparation API is unchanged. The shared inert inventory lives in `toolkit-package`; the candidate `toolkit-mobkit` adapter keeps its existing API and delegates to that same owner without becoming a Connect dependency.

For an explicitly selected legacy lazy Rust embedding, create `LazySetup::new(paired_host)`, retain its sole `ServicePreparationPresenter`, apply `session_options` and `LocalApprovals::attach_lazy_setup`, then open it with `ConnectSession::open_lazy_setup`. A composition can be claimed only once. Drive `present_service_preparation` through cancellation and join; do not drop it to stop a running preparer. A trusted embedding host may instead supply `ServicePreparationRequest::attach_prepared` with the existing typed output from its selected verified preparer. Parsing that type alone does not establish provenance. After any failed handoff, retire approval admission, cancel and join the exact input, and close the session. Close awaits the retained native adapter before unregistering. No model-supplied command, account or resource path is accepted.

For explicit frontend-only or already-prepared SDK embedding, `PairedHostFrontend::deferred()` returns the same immutable dispatcher handle and its sole private `HostSelectionPresenter`; `deferred_with_research()` captures research when the original session opens. Compose with `paired_host_frontend_session` for a host-only session, or `PreparedSetupConnection::interactive_session_with_paired_host` for the selected stdio preparation server, then attach the matching `LocalApprovals` gate and open that exact handle through `ConnectSession::open_paired_host`. The embedding terminal exclusively calls `present_host_selection`; a false/error result requires retiring approval admission, cancelling the exact native input and joining completion. Do not move this presenter into remote console consent, helpers, restored sessions or model-selected execution.

Current standalone source supplies checked package installation and separate protected account or supported public-service review through `NativeSetup` and `TerminalConnectors`. Software installation alone does not grant agent access. Native finalization reports its actual persistence and grant outcomes after the setup owner closes. This wiring does not qualify live provider authentication, durable service use, restart recovery or frontend activation.

Run `meerkat-connect` in an interactive terminal to choose a stored native realm, or `meerkat-connect --realm main` to select one explicitly. The picker also accepts `new` to name a realm when stored realms already exist; a name already listed at the same resolved root returns to numbered selection. With no stored realms, the terminal offers to create a named realm. Native storage resolution and inherited configuration loading select the real realm and configured model. `--state-root`, `--context-root`, `--user-config-root` and `--model` are explicit overrides, not required default setup steps.

For connector OAuth, the current native candidate stores credentials below the process's effective OS configuration directory in `meerkat/credentials`, keyed by the selected realm and credential slot. `--state-root`, `--context-root` and `--user-config-root` do not relocate that store, so separate state roots alone do not isolate account tokens. Connect login and finalization use the same native default store as ordinary `rkat` when the effective credential root and realm/slot match. Actual credential-backed use after Connect exits or a normal restart still needs acceptance with matched installed binaries.

Before paired host pairing or the agent conversation, Connect checks native model credential readiness. A ready default proceeds directly. When no ready credential is observed, or when `--choose-model` is supplied, the protected terminal lists existing targets from the selected realm and its native parent chain. The selected owner realm and binding are shown explicitly; selecting an inherited target keeps the conversation in the original realm. `--model` remains authoritative and an incompatible target is rejected. This selection does not rewrite native defaults. Command and other deferred credential sources still resolve during normal native open; a readiness probe does not execute them.

When the selected realm and its parent chain have no configured model binding, the terminal can create the first direct OpenAI, Anthropic or Google API-key connection for the already selected native model. It offers an editable connection name and reviews the provider, model, owner realm and first default connection before saving through that realm's native configuration owner. When the selected model differs from the current ordinary realm default, this separate creation review also shows the old and new default model and saves `agent.model` in the realm's own document. If the model already matches, no model override is added. Ordinary `--model` use and existing-target selection remain invocation-only. Selecting the global realm changes global configuration; selecting another realm preserves parent and global documents. Existing selected-realm profile names or defaults are not replaced, and setup refuses a native preview that would hide unrelated effective realm settings. It then directs the user to configure that connection manually before rerunning Connect.

A native generation conflict requires another review. Other write errors may leave saved configuration and are reconciled without retry. After saving, the native reader must confirm the complete target, write owner, requested model and ordinary model and credential selection with no invocation overrides before protected key input. Those checks repeat after input and after any successful key save before continuation. Cancellation joins an entered configuration or credential write; its saved outcome remains true even when setup stops. This first-target source path and its adversarial controls still require native and installed-product qualification. First-time OAuth, cloud and self-hosted configuration remain separate from this bounded direct API-key path.

Configured browser OAuth targets can sign in or re-authenticate through native `HostAuthService`. The terminal displays a private URL for the user to open in a browser outside agent control. Native owns target validation, PKCE/state, callback validation, token exchange, credential storage and auth lifecycle. No URL, code, token or callback enters model input or conversation history. Ordinary standalone startup uses its already staged native owner for authentication and later `open_native_setup`; saved setup effects may therefore precede sign-in. The explicit legacy `open_lazy_setup` embedding retains its separate factory/persistence behavior.

Cancellation during native callback wait expires that exact flow, then waits for the existing callback waiter to join, potentially until the remainder of its 120-second window. The terminal reports cleanup pending and discards any callback received after cancellation. If credential exchange has already started, Connect awaits its actual result, reports successful credential storage when it occurred, and then stops before pairing or conversation input. It does not undo a completed login, retry an exchange or claim immediate cancellation. A promptly cancellable callback wait remains a native requirement. Browser sign-in and connector-account sign-in are separate capabilities. The configured login checks use isolated local OAuth/provider fixtures, not live account qualification.

For an existing managed-store API-key profile, `--choose-model` offers hidden key entry after explicit review of its owner realm, binding, profile and any shared credential account. This stores or replaces that exact owner's key through the existing native credential transaction; it does not copy inherited credentials, change environment variables or rewrite configuration. Native providers that defer readiness to session open still require this explicit selection. The key never enters conversation input, terminal output or errors. Cancellation before storage starts leaves the credential untouched; once storage starts, Connect awaits its actual result and stops before pairing or conversation input if cancellation was requested. A stored key does not prove provider authorization. Other credential sources and modes retain their native setup paths.

Configured GitHub Copilot account targets can use native device-code sign-in through the same protected target menu. The terminal shows the native verification page and user code for the person to use in their browser; Connect does not open or control it. Native owns the device flow, account identity, expiry, poll lease and credential publication. Connect follows the native interval and cumulative `slow_down` delay, with one request at a time. The device-only HTTP client refuses redirects and applies a 30-second total request timeout and 10-second connect timeout; it does not change native endpoint or TLS validation. A failed request ends the interaction without retry.

Ctrl-C stops scheduling device polls. An already-started native request is retained and awaited; if its result saved credentials, the terminal reports that saved outcome and stops before paired host pairing or conversation input. Native store settlement may outlast the HTTP timeout. The selected device API has no cancellation/revocation operation, so stopping polling does not revoke provider authorization or pretend to retire the native flow. The historical local executable checks cover device login, account persistence and reaching the next protected paired host prompt, then quit before Copilot model materialization. They do not establish live Copilot account or model access.

Ctrl-C during session startup is also retained. The terminal waits for the existing native open, including any credential refresh, then closes a successfully created session before admitting conversation input. An opening failure remains an error; completed credential refresh is preserved. See the cancellation verification for actual CLI checks using a synthetic provider.

Mistyped realm numbers or new names receive an explanation and another prompt. New names and `--realm` follow Meerkat's explicit-name validation; stored realm identities and roots stay exact. `/quit`, EOF or Ctrl+C at realm selection exits before preparation or realm creation. Storage and input failures remain errors.

`ConnectSession::open` uses native effective configuration, persistent stores, reserved admission, the public persistent runtime executor and exact native actor publication slot. `submit` accepts the person's complete text and returns the native admission receipt and `CompletionHandle`. `events` returns native events. Presenters should await the native outcome; output alone is not durable completion. `cancel` consumes the native receipt's input identity through exact-input cancellation, so a delayed cancellation cannot stop a newer turn. Before `close`, callers must cancel any active input and await its completion, including after successful service attachment. `close` then joins terminal teardown of only the exact captured registration and closes the owned service; it is not the active-input canceller. Callers must close the session explicitly; dropping a completion waiter does not cancel its native turn.

`SessionOptions::build` accepts native host-supplied tool dispatchers, declarative MCP servers and policy, so a console can use the same conversation engine. The packaged setup composition accepts only the selected setup server and conjoins its preparation ceiling with the caller's policy. It preserves native catalog loading and dispatch admission. Preparation and explicit job stop are local mutations, not observations. Default builtins and shell are disabled. There is no guessed integration resolver, custom runtime, separate question/approval state, provider credential store or automatic retry. This crate does not claim that saved realm MCP configuration automatically reaches every native consumer. Real Connect effects must supply their own authorization and durable receipts; the prompt cannot grant them.

Product assembly places the executable in `<prefix>/bin` and the matching verified resource closure in `<prefix>/libexec/meerkat-connect`. The build embeds `MEERKAT_CONNECT_RESOURCES_SHA256`; there is no runtime path or digest override. A copied executable without that closure cannot start the ordinary CLI, including with `--paired-host`. Before any bundled code runs, `InstalledResources` verifies the manifest and its entire declared closure, including permissions and confined relative symlinks. Bundled Python runs the supplied starter and retains its canonical MCP command. The protected startup review selects that exact connection for native setup; the agent later requests its available preparation tools. Users do not assemble runtime paths, supervise another server or reconstruct recovery files for this source path. Product-owned installation permissions are the boundary, not OS isolation against replacement of the whole product tree.

Preparatory files and diagnostics stay in an exclusively created private directory below `<state-root>/.meerkat-connect/<realm>/`. The bundled preparer itself does not create the native realm or write its configuration; the subsequent protected native startup review can authorize those persistent changes. A failed or interrupted attempt retains its files without automatic replay. Cancellation sends SIGTERM to the directly owned preparer and awaits its exit; the accepted starter owns descendant cleanup. Synchronous hashing/extraction checkpoints mean this does not promise a fixed total shutdown time or prove every descendant has exited merely because a signal was sent.

The terminal submits ordinary subsequent human messages and shows bounded, provisional assistant text and generic progress from native events while work runs. It does not show reasoning, tool arguments/results or raw provider errors. CompletionHandle remains terminal truth; committed native text is the final fallback when live presentation is incomplete. Ctrl-C is observed before event subscription and native submission as well as during the turn. If submission has already started, the terminal retires local approvals, reports that cleanup is pending, awaits that exact admission result and cancels and joins its identified input before exiting. Dropping the submission future cannot cancel native work; a completed input keeps its actual outcome. The admission cancellation checks cover injected interrupts with real native inputs, not an executable OS-signal reproduction of slow admission. EOF or `/quit` while awaiting input closes the session. Callback-pending, failure and failed finalization are reported as incomplete rather than conversation success. Terminal control bytes in generated output cannot execute terminal escape sequences. Noninteractive stdin is rejected explicitly; native Rust/RPC consumers own their own presenter and typed requires-action handling.

After a failed turn, a new `You:` prompt requires a real terminal input witness and no unresolved-dispatch or shutdown guard. The failed input is never automatically retried. A reviewed service change proceeds only after native quiescent close and host cleanup succeed. Busy close keeps the conversation and review available; `/retry-close` asks the retained owner again after work finishes. An unconfirmed close keeps its owner and review while offering `/retry-close` or `/quit`, without finalizing. Once administration settles, its actual result can return to this same setup conversation, including refusal or partial failure, if reopening succeeds. Reopening uses the original realm, history and reviewed setup descriptor; it does not replay installation or replace missing resources. `/quit` or Ctrl-C ends this invocation, and uncertain targets remain unavailable for automatic retry.

`--paired-host <origin>` selects a paired host directly. Add `--paired-host-memory-only` to pair only for this process without reading or writing the OS credential store; it requires `--paired-host` and uses the same protected code entry. Exiting does not revoke the device enrollment at the paired host. Without this option, the saved-device flow remains the default. At code selection, `request` asks the paired host to deliver a pairing code to its owner through the host's own channel. `terminal` accepts the separate 12-symbol code issued on the selected host's protected terminal, which allows pairing before that channel is available. Both use hidden input outside the agent conversation. A locally malformed code can be corrected in the same hidden prompt, or abandoned with /quit; only a valid-format entry reaches the paired host. Host refusal does not trigger an automatic confirmation retry. Terminal-code pairing requires the host feature to be enabled and the owner to issue a code; Connect does not enable the feature or automatically switch methods after a refusal. A confirmed device cookie can be remembered in the current OS user's credential store for that exact origin. A later invocation offers to reuse it only after the paired host accepts a current inventory request; the original absolute expiry is preserved. macOS uses an explicitly selected user Keychain credential. Linux uses the existing unlocked default Secret Service collection over an encrypted session, without unlocking or creating a collection or prompting. Missing or expired credentials lead to an explicit code request. Locked or unavailable storage offers deliberate memory-only pairing or exit, with no plaintext fallback. A refused or unreachable host does not delete the saved record or automatically request another code. Local forget requires a subsequent exact-entry absence check and does not revoke the paired host enrollment. Save or forget failures remain unconfirmed, with no retry or rollback claim. Blocking store calls are owned and joined, including cancellation or drop; an OS call can delay exit. Only the confirmed device cookie is saved, never the short-lived pair cookie or the full cookie jar. The setup agent can read current frontend inventory and check a target-free candidate through the same captured-origin client. Inventory offers actual extension/channel/ingress facts, secret presence and declared provider group IDs; sender identities are informational. With `sender_identity` routing the paired host routes each message to its sender's own agent, with no destination-agent selector. Provider group discovery and direct edits to sender/group declarations remain unavailable; new-package proposals may include intended approved groups for host review. Secret presence spans all listed modes; candidate receipts own the chosen mode's prerequisites. Neither inventory nor successful compilation installs or activates a frontend. This is local client composition against host-owned pairing and frontend contracts, including the later terminal-code and env/vault formats; it does not establish a shipped product or live Toolkit pairing. An isolated GNOME 46.1 backend on Linux ARM64 passes the saved-credential checks, including daemon-restart persistence. This uses synthetic records; actual desktop Keychain/Secret Service behavior, reboot and interactive prompts remain separately unqualified. The stored credential remains the paired host's bearer cookie; local storage does not improve a host's trusted-LAN HTTP confidentiality or change host network eligibility.

Direct paired host setup also retains the host's reviewable change and offers submission for operator review. The terminal displays its captured host, configuration base and exact host-rendered diff, with control and direction characters visibly escaped. A fresh native approval releases only that retained submission. The model supplies its digest, not an editable change or an approval. The client sends the original change bytes to the same captured host once, without redirects or retries. A recorded request does not mean the host applied it. A known rejection permits a new candidate and fresh approval. A lost response or server error leaves submission uncertain and permits only status readback; `prepared` and `not_found` remain unresolved and never cause another POST. If the native turn then fails, the CLI reports that failure and offers a new human input only when its exact completion witness records the input as consumed or abandoned and an exact status target remains. Native admission decides whether the same session can accept that new request. A requeued attempt, missing terminal witness, cancellation, callback, failed finalization or runtime termination does not enable this path. No status call or retry starts automatically. Reads never settle the uncertain effect or restore approval, and exiting still reports its unresolved outcome. Existing native host hooks retain their own policy and authority; the frontend approval does not authorize hook effects, descendants or other execution surfaces.

Newer paired hosts may include a `review_url` when they retain a valid prepared draft. Connect accepts only the exact relative review path for that change digest on the captured host; older hosts may omit it. For channel and new-extension proposals, the interactive dispatcher queues the actual validated path with its captured origin only after retaining the change. It removes the path from the model result and reports `review_presentation: queued` or `unavailable`, never `displayed`. After native completion joins, the CLI's normal output drain presents that particular draft's kind, digest and full link. A separate one-slot review queue preserves an earlier notice when another draft is prepared; it never silently replaces it or labels it current. Missing links are not reconstructed. Output failure does not undo preparation or grant submission authority. The low-level client and preparation-only console projection retain their existing optional relative-path contract.

Connect does not navigate the review link, authenticate a browser or submit its form. The paired host rechecks the draft's current status and owns browser admission and human confirmation independently of terminal approval. A status GET may return `prepared`, the exact stored change and the host's `base_current` observation. That readback neither restores a submit-capable change nor grants approval, even on the client that originally prepared it. It is not evidence of submission, activation or frontend readiness.

The person can ask to see a change's review link again during the same conversation. An explicit `paired_host_frontend_status` call with `show_review: true` first performs the existing fresh host read. A matching prepared-draft or request-status observation can queue its previously validated, privately retained path, including after submission, failure or a later attempt. The same paired host page provides the current review and activation status; display grants no retry, secret replacement or activation authority. Stale drafts remain reviewable, and the host's `base_current` observation is unchanged. This can recover a notice that lost the one-slot queue without repeating preparation. Missing paths, fresh sessions, not-found, rejected-access and unconfirmed observations cannot recover a link. Ordinary status reads keep their existing result and do not redisplay anything. The uncertainty gate refuses `show_review: true` after a lost submission while continuing to allow ordinary exact status reads. No read replaces the original prepared change or restores submission authority. The preparation-only console has no private presenter and reports `unavailable` if asked to redisplay.

The same prepare tool also accepts a closed `new_extension` alternative for an absent frontend package, against the paired host's new-extension contract. It names the distribution, version, repository, tag, commit and intended ingress/groups. The paired host owns source eligibility and package facts. The protected terminal displays the captured proposal and host summary before requesting its build and review workflow. The client retains and submits the original host object once. New request stages can be read after starting a fresh authenticated session, without restoring submission authority. Current capture requires the host's canonical input spelling; an equivalent but normalized proposal is refused for a corrected preparation, without local PEP normalization or automatic submission.

The inventory client accepts the paired host's closed legacy, environment and vault presence formats. Vault rows retain the reported generation and `live` or `committed_not_live` binding state. Their names identify the host's secret binding; legacy and environment rows identify environment variable names and cannot be used to infer a vault binding. A process resolving a vault value is not proof of provider authentication, frontend admission or delivery.

The direct setup agent can read `toolkit_frontend_catalog({})` for the existing bundled frontend records, including hybrid packages with service roles. It receives unchanged identities, digests, origins, strategies, source links and evidence references. The agent chooses what fits the request. Catalog access performs no host request or installation, grants no source access, and passes the same caller/session checks as other reads. An uncertain submission still restricts the session to status readback. Oversized results are refused whole rather than silently selecting a subset.

Direct frontend setup now offers an ordinary `web_search` tool. `PairedHostFrontend::with_research` and `ConnectSession::open_paired_host` bind it to the same factory-selected native provider/auth client, using the native event-isolated fork and search executor. Main conversation provider-native search remains disabled, so research passes the caller's tool policy and the existing local dispatch admission. An uncertain submission still permits only status readback. Native model fallback remains available for conversation setup; research reports unavailable when that fallback configuration prevents a single-client binding. Unsupported models or disabled search do not trigger another provider or credential resolver. Explicit conflicting embedding overrides are refused.

Search results retain public citations and observed search events. They are untrusted evidence, not an exact URL reader, private Git access or verified package pins. Query/context and result sizes are bounded. The native executor caps each search answer at 2,048 output tokens; its usage is not included in the parent turn's token accounting. Native duration limits and cancellation still apply. The parent tool-call budget counts ordinary research invocations; a provider can perform multiple native searches within one invocation. The session releases its capture on close, failed open or drop; dropping a session does not itself prove native turn cancellation.

The ordinary CLI conversation also offers `read_public_document({"url":"https://..."})` for an agent-chosen public source. It returns the complete UTF-8 document, media type, byte count and SHA-256 within a 128 KiB body and 30-second read bound. Queries and valid HTTPS ports are preserved; fragments mean a whole-document read. The reader resolves once, refuses empty, mixed or nonpublic address sets, then pins the admitted socket addresses while retaining hostname TLS verification. Each read uses a fresh client without account credentials, cookies, proxies, redirects, retries or compression. Redirect refusal may include an unresolved, unfetched URL for a separate explicit read. Dropping the read prevents later HTTP and closes entered request ownership; it cannot revoke an already entered operating-system DNS job. Native caller policy and uncertain-submission admission still apply. The reader itself neither starts a service runtime nor requires paired host pairing. This is public source evidence, not private Git access, installation or verified package pins. It does not add a combined console composition.

Reader tests separate private hermetic TLS transport checks from ordinary CLI admission and refusal. Test-only CA and loopback targets are unavailable to production callers. A successful read through the production public constructor requires separate public-network qualification; synthetic model fixtures do not establish it.

The agent can use `paired_host_frontend_source_tags` and `paired_host_frontend_source_inspect` to obtain exact source pins from the selected host. Inspection accepts an optional canonical `package_path` for a nested package; omission retains the root package. The host returns either channel placeholders or role placeholders and its advertised role selections. Preserve the pinned proposal and choose only the matching channel fields or advertised roles, daemon mode, ordered facades and corresponding voice map. Tags are bounded to 500; inspection has a 120-second client wait and a separate 256 KiB response cap. A timeout does not cancel host work. The paired host owns source eligibility, private Git credentials, role contracts and pin revalidation. Preparation and applied status do not establish daemon or live frontend readiness.

For Rust callers, `FrontendNewExtensionRequest` and `FrontendSourceDraft` now use a `configuration` enum in place of their public `channel` field. Channel JSON retains its existing shape and omitted package paths remain omitted. `FrontendSourceInspection::with_channel` returns `Result`, refusing a role-owned draft; `with_roles` accepts one advertised selection and its corresponding map. `inspect_frontend_source(repo, tag)` retains root behavior; `inspect_frontend_package` adds an optional typed path.

The direct setup agent can create, read and cancel the paired host extension-secret intents. Creation and cancellation require a fresh native terminal decision for the exact ledger binding or built candidate and selected host. The agent receives the host-issued intent ID and nonsecret status. It never receives the entry URL, device cookie or secret value. Invalid requests are refused before a decision is requested. A lost create response supplies no recoverable ID; a lost cancellation permits only status readback for that same intent. Neither permits automatic replay.

After native completion has joined, the terminal displays the private entry link before returning to conversation input. The browser pairs with the paired host independently; the paired host owns credential entry and owner confirmation. The one-slot secret-entry queue is independent of draft reviews and reports `queued` or `unavailable`, never `displayed`. Failed presentation does not undo a recorded creation. An explicit request can redisplay the entry link through status readback while the intent is awaiting entry. Exiting Connect does not cancel an intent. Embedders taking `PairedHostFrontend::take_secret_entry_presenter` must join native completion before draining either kind of notice. The secret composition report records the bounded client and executable verification.

A new-package request still does not establish verified acquisition. The paired host's own release operator owns building and deployment. Host-reported `applied` and secret-name presence do not establish authentication, admitted input or reply delivery. Full live CLI and integrated console frontend setup remain required product outcomes.

## Retained SDK compositions and historical evidence

The following embedding examples and dated checks retain their original scope. They do not qualify the current standalone executable or make its supplied resources optional.

An existing Rust Meta host can offer bundled recipe discovery through ordinary console agent chat using public `RecipeTools::new()` or `RecipeTools::default()`. `RECIPE_TOOLS` lists its two exact native tool names. This is the same paged inventory and exact-record reader used by the CLI, including service, frontend and hybrid metadata. It needs no paired host client, paired account, supplied service resources or MCP server. The host supplies native admission and execution policy; directly calling the dispatcher is not a caller-policy check. No session, runtime, approval service or credential owner is created.

The application selects the runtime/realm and attaches the dispatcher through its existing customizer. The example binds it to an exact durable setup identity and keeps console send/history access under the host's authentication and ABAC rules. Public recipes do not inherently require a dedicated account or member; this exact-identity composition demonstrates the host's chosen boundary. `AgentBuildContext` contains the identity, not a realm field; realm selection belongs to the containing host runtime.

Enable the optional `console` Cargo feature to use `meerkat_connect::console`. It adds the Meta integration at the workspace version; the default standalone CLI does not enable it. `ConsoleSetupCustomizer` implements native `AgentCustomizer`, and `ConsoleResearchHook` implements the real native `SessionHook`. They create no runtime, server, roster or credential owner.

Construct a recipe customizer once for the host-selected identity and delegate from the host's existing implementation:

```rust
use meerkat_connect::console::ConsoleSetupCustomizer;
use meerkat_mobkit::identity_first::AgentCustomizer;

let setup = ConsoleSetupCustomizer::recipes(setup_identity.clone());

// In the host's existing AgentCustomizer::customize_build:
setup.customize_build(context, spec, draft).await?;
```

The component requires both native context and roster identity to match. It refuses an existing local tool overlay, preserves all other draft fields and appends canonical investigation instructions. The host may append its own instructions separately. It does not select or replace the member's profile.

A host without an existing customizer can register `Arc::new(setup)` with `UnifiedRuntimeBuilder::agent_customizer`. That native setter replaces a single slot, so do not use it to overwrite another customizer. When delegating, preserve the host's other build behavior and `after_create` callbacks. Runtime/realm selection, roster, profile, persistence and authenticated console routes remain host-owned.

For the bounded setup composition, use a native profile with builtins, shell, memory, WorkGraph, mob, schedules and image generation disabled, with no MCP servers or global external tool provider. Set `comms = true`, which native mob identity construction requires, `read_only = true`, and `deny = ["send_message", "reply_to_peer", "send_request", "send_response"]`. Denied comms tools remain listed by the native dispatcher but cannot execute; peers may be readable. On a runtime that has the comms tool `send_status`, that tool is not in this deny list and stays callable: it reads only sends the member itself made, so for this member, whose sends are denied, it answers `not_recorded` and contacts nobody. A host that wants it denied as well adds the name only on a runtime that knows it; an earlier runtime refuses a deny name it does not know. The compaction handover tool `memory_handover` is offered as well: a profile's `memory` switch does not decide it, because it is the session's own handover at compaction and keeps no store and has no effect outside that session. Do not wire peer edges for this member. Toolkit's submission, secret, research and helper tools are not offered. These explicit profile restrictions avoid relying on inherited child visibility as an authorization boundary.

For selected-host frontend preparation, create `preparation = PairedHostPreparationTools::new(paired_client)?` and use `ConsoleSetupCustomizer::paired_host_preparation(setup_identity, &preparation)` instead of the recipe constructor. It retains the preparation dispatcher's Arc and appends `PAIRED_HOST_PREPARATION_INSTRUCTIONS`; the caller keeps its handle. The paired host dispatcher retains its six tools: frontend catalog, selected-host inventory, source tags, source inspection, candidate preparation and change-request status. Its internal native allowlist and the containing member's restrictions both remain in force. The application obtains its own already-paired client and binds that account to one exact durable setup identity. Console viewers must be authorized to use that account and read its transcript. A shared profile or globally registered bundle is not that account boundary; do not attach the paired dispatcher to general-purpose members, children or model-selected profiles. A frontend role still needs a compatible persistent application host and its routing contract; a hybrid recipe does not make service readiness imply frontend readiness.

On MobKit 0.8.47, combining `RecipeTools` and `PairedHostPreparationTools` with `DynamicToolComposite` through the identity customizer was blocked: the first recipe read was refused with `tool_unavailable`, because the identity wrapper did not forward the composite's plan resolution. Meta 0.9.0 corrected that. The combined composition has not been run again since; `ConsoleSetupCustomizer` offers the two constructors separately, and a combined host recipe is not qualified. The reproducer patch and the failed receipt of the 0.8.47 attempt are among the private development records named at the top of this file; they are not in this repository. Toolkit does not replace the identity owner or bypass its execution-plan check.

The public frontend catalog and the paired host definitions carry native `Callback` provenance from their materializing components, `meerkat-connect:frontend-catalog` and `meerkat-connect:paired-host-frontend`. These source IDs let native filters identify the tools; they do not identify or authorize a host account. The captured client cannot be replaced within this dispatcher. When reconstructing a member, the application must reauthorize the intended captured host/account and viewer scope; an unchanged source ID or persisted filter does not authorize substituting another account. No credentials or credential-derived identifiers enter the tool provenance.

The person selects the setup member in the existing console, describes what they want and asks follow-up questions in the same native conversation. The separately qualified recipe member investigates catalog metadata; the paired frontend member inspects and prepares a frontend candidate. Preparation is not installation. These are explicit host compositions; the host must adopt the customizer and profile. They were first checked on MobKit 0.8.47 and Meerkat 0.8.51, and the console fixture now runs them against the workspace's Meta and Core. Their combination was blocked on MobKit 0.8.47 and has not been qualified since. This does not automatically update a host's application, mount a dedicated Connect panel or authorize submission, credential entry, installation or activation.

The executable composition fixture in `tests/mobkit_setup_member.rs` exercises the stock authenticated JSON-RPC console route, cursor paging and full Gmail record, native transcript and literal follow-up, another viewer/member, refused effects and joined runtime teardown. Its recipe scenario uses no paired host client or service resources; the existing frontend scenario uses a synthetic paired host. Model and OIDC fixtures are synthetic, so this is not live host, visual console or privileged browser consent qualification. There is no new daemon or TypeScript/RPC session bridge, and the Rust dispatcher is in-process: a remote SDK customizer cannot transport its executable closure by serializing the draft.

The same Rust host can enable outside-catalog public research using the released native search owner. On Meerkat 0.8.51, this route requires an explicitly selected member model whose native catalog says `supports_web_search = false`, such as `gpt-5.3-codex`, with the provider's search enabled. The released factory skips search registration when builtin, shell and image-generation construction are all disabled. The bounded host composition below explicitly opens builtin construction for the selected member, then uses native visibility and execution allowlists to expose only recipe reads, search and the existing denied comms names. Filesystem, task and other builtin tools remain hidden and execution-denied. The profile's read-only and deny declarations remain in force:

```rust
use meerkat_connect::console::ConsoleResearchHook;
use meerkat_mobkit::SessionHook;

let research = ConsoleResearchHook::new(selected_member_binding, member_auth);

// In the host's existing real SessionHook::before_create:
research.before_create(request).await?;
```

Construct `selected_member_binding` from the host's exact mob ID, profile role and `meerkat_mobkit::member_comms_id::roster_member_id_for_identity(setup_identity.as_str()).to_string()`. Supply `member_auth` as the explicitly authorized native `AuthBindingRef` for that member. The hook refuses conflicting auth or an existing initial filter before changing the request. It preserves the chosen model, realm and external tools, and conjoins its execution allowlist with any prior launch policy. Both exact native allowlists accompany the builtin/search construction override; the profile's declared execution restrictions remain in force. Other members need their own explicit host selection if they must use a different route from the realm default.

If the host has no existing session hook, it can register `Arc::new(research)` through `UnifiedRuntimeBuilder::session_hook`. Otherwise delegate from its existing real hook and retain its other callbacks; the native setter replaces the slot. Do not use `identity_first::SessionHookCustomizerAdapter`: its synthetic request does not carry these `build` mutations into native creation.

This recipe/search component excludes the paired host preparation tools. Adding their names to a separate filter does not make the combined composition: that was blocked on MobKit 0.8.47 by the identity wrapper, which Meta 0.9.0 corrected, and it has not been run again since. The separate frontend constructor retains its six-name ceiling and the member's read-only policy. Submission and secret tools remain excluded even though their definitions also identify the materializing paired host component.

Authorize and configure the helper route explicitly before offering research. The native helper uses the active provider's registry-default search-capable model and a binding selected independently of the member's explicit auth binding, so the account may differ. Set an explicitly authorized `realm.<realm>.default_binding` for research, using native backend/auth profiles, separately from the member's `build.auth_binding` above. `Config.agent.auth_binding` does not supply that per-member build choice in this Meta composition. The mob realm is derived by `meerkat_core::mob_realm_id(mob_id)`. Ensure the helper model, credential account and endpoint are work-authorized and explain that route to the person; unavailable explicit search fails closed. This uses the same native factory, persistence and runtime auth lease, without a Toolkit provider client or credential store.

This released alternative does not enable search for a restricted member whose model already advertises native search. Keep that model unchanged unless the person or host explicitly selects a supported alternative. Each helper invocation has a 2,048 output-token cap, but the provider may perform multiple native searches within that invocation. Helper usage is not added to the parent member's token accounting; neither invocation count nor the parent token limit is a combined search-cost budget. Cancellation and teardown remain native operations. Search evidence is investigation, not package trust, installation, integration authentication or frontend activation.

The console fixture uses these public components in its three existing stock-console scenarios. Its research scenario retains the separate recipe/search composition without the paired host. It checks the exact visible tool set, native search events and citations, distinct member/helper credential routes, literal follow-up, outsider and other-member refusal, denied comms and hidden task calls, exact-run cancellation and joined runtime/server shutdown. The combined attempt that failed on MobKit 0.8.47 is not part of the active test file and is not treated as combined acceptance. These synthetic fixtures use no injected search executor, service bootstrap or live account. Hosts must adopt the supported Rust composition; it does not add remote credential entry, protected effect approval, activation or automatic application rollout.

Run the feature-enabled Rust console target with `./scripts/repo-cargo test -p meerkat-connect --features console --test mobkit_setup_member`. The target requires `console`; default builds keep the optional integration disabled. This checks source composition, not a deployed console or completed frontend installation.

The historical 2026-10-07 executable check copies `meerkat-connect` into a prefix without service resources and drives isolated PTYs with fresh native state. The memory-only path corrects an invalid realm name, pairs with a synthetic loopback host, then uses normal released self-hosted configuration and HTTP model transport for inventory, preparation, protected approval, one exact submission and status readback. A wrong approval ID cannot submit. `/quit` settles the process; an early exit makes no host/model request or native realm manifest. All three CLI tests and the full package run pass (104 passed, two intentional ignores). These are synthetic account/provider fixtures, without model injection, OS store access or service MCP startup. They do not establish real-provider guidance, live paired host use, new frontend acquisition, message delivery or distribution acceptance.

Session history is stored by Meerkat. Current same-invocation continuation follows the native finalization path described above; starting Connect again creates a new setup conversation. Automatic process-restart continuation and old-effect replay are not provided. Saved realm configuration and grants persist only as their actual native outcomes report, and remain separate from usable attachment or successful service calls. Frontends require a compatible enduring application host; this CLI is not that host. Meerkat and `rkat` have no dependency on this crate.

Focused tests use the real native session/runtime and disk stores with a deterministic model fixture. They cover literal two-turn messages, readback after orderly store reopen, other-realm isolation, active-turn cancellation with no replay, mismatched build realm rejection, and delayed native model-transport cleanup that must be joined past the ordinary unregister caller grace. Resource tests reject changed payloads, special permission bits, unknown children, malformed manifests and escaping/cyclic links before execution.

`tests/packaged_setup.rs` is an explicitly ignored product-composition acceptance test. Compile it with the product's manifest digest, copy its executable into the assembled product's `bin` directory, and run `--ignored --exact installed_product_native_catalog_preparation_and_help --nocapture` outside the checkout with PATH naming an empty absolute directory. It uses the actual packaged setup MCP server and canonical installers, with a deterministic native model supplying concrete test calls. It checks the 100-plus catalog, Services inspection preparation, Gmail help, real adapter errors, native installation refusal, a narrower caller denial and exact-input cancellation without duplicate preparation. The trace and preparation files are retained. This is not terminal/TTY, live provider, account, installed connector, process-death or frontend qualification.

Developers on an Apple Silicon Mac with the repository's Rust toolchain, offline dependencies and pinned resource archive can run the two actual supplied-prefix terminal scenarios with one command from the repository root:

```sh
python3 scripts/qualify-connect-cli.py --destination /absolute/fresh/private/directory
```

The destination's parent must exist and be canonical, and the destination must be new and outside the checkout. The command uses the normal `repo-cargo` lane and declared profiles, selects the CLI and test executables from Cargo JSON, then runs deferred and preselected paired host setup sequentially with synthetic loopback provider/host fixtures and the real supplied service library. It retains private logs, exact source/artifact/resource hashes, terminal restoration and process observations under `evidence/`. A failed build, scenario or cleanup prevents a passing result; the command never retries. Coordinate it with other Cargo work. Cleanup signals only the entered harness or Cargo process group; any remaining fixture process is reported as failure for operator inspection. Keep the original Cargo artifacts in place because the harness checks its compiled-in CLI path; relocated harnesses and Linux are not supported by this command.

This checks the two original-session metadata/preparation conversations, protected synthetic pairing/submission and normal exit. It does not qualify live accounts, service installation, frontend activation or active-worker shutdown. `packaged_setup` is built only to retain the assembler's existing candidate identity; this command does not execute that test, produce its acceptance or a shutdown review, assemble a product, or change the assembler's gates. Its narrow result is developer evidence, not distribution acceptance.
