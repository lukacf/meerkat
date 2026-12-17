# Give a running agent a missing tool

A person asks for the numbers from a Slack channel in an Excel workbook.
The agent can already reason about that request. Its runtime has no Slack
or Excel tools. Connect gives the agent a way to obtain both without
leaving the conversation.

## Exercise the path locally

From the workspace root on Linux or macOS, use Python 3 and Node 22.2 or
later. Set `CONNECT_FIXTURE_NODE` to an absolute Node path if necessary.

```sh
./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features local-live,connector-research --test connected_read
```

The [workbook exercise](tests/connected_read/workbook.rs) uses a scripted
model and two local services packaged from [fixture source](tests/provisioning/fixtures).
Core starts one agent with an empty MCP router. The agent discovers
two candidates and asks for two grants. The test host acts as the operator.
Each approved operation starts on its own stdio server. The same agent
reads the three messages and passes their numbers to a workbook writer.
The test opens the resulting XLSX and checks 12, 18, 24 and the sum 54.
No Slack account, Excel installation or external model is involved.

The [research exercise](tests/connected_read/research_offer.rs) starts
with an empty software catalog too. A simulated public search supplies a
lead. The host receives a proposal, independently reviews the software
and updates the catalog. The agent can then request the current candidate.
An old candidate ID cannot request a changed selection.

## Embed it

```toml
[dependencies]
meerkat-connect = { path = "connect/crates/meerkat-connect", default-features = false, features = ["local-live", "connector-research"] }
```

Start with the session's permitted tool catalog, including deferred tools.
When a capability is missing, use the following interfaces in
`meerkat_connect::provisioning`.

1. With `mcp-host`, construct `ConnectorTools::new(&bindings, current_catalog)`
   once for a standalone session. The callback returns a fresh `Catalog` of
   host-reviewed offers. The host binds each offer to a validated activation
   digest, server, raw operation, published name, effect, description and
   duration. Keep account and resource restrictions at the provider. A Core
   grant covers every argument of the published tool.
2. Mount the dispatcher alongside Core's MCP router. For a first server,
   use `GrantGatedTools::default().with_unconfigured_mcp_servers()` in the
   build. Capture a weak reference to the session adapter via
   `AgentFactory::with_mcp_adapter_composer`. The [example host](tests/connected_read/live_add.rs)
   keeps Core's original dispatcher.
3. The agent calls `find_connector` with a short service name or keywords.
   With `connector-research`, hosts can supply `with_public_search` and
   `with_proposals` independently. Explicit `public_search: true` permits a
   search on a miss only where host policy permits it. Send only public
   terms. Governed sessions need their native search authority. Treat
   returned text, citations and `propose_connector` fields as untrusted.
   The host owns deduplication by session, run and call. A proposal carries
   no installation command and creates no grant.
4. The host verifies the source, software, account needs and policy, then
   publishes a reviewed offer. Hosts decide how to obtain and retain the
   exact bytes. This library does not download arbitrary search results.
   The agent calls `request_connector` with the candidate ID. Core owns
   the request, decision, grant, expiry and revocation. A request receipt
   describes a decision. Wait for the published tool before using it.
5. With `local-mcpb`, use `mcpb::stage` on a blocking worker. Supply three
   independently retained document pins, the archive, a trusted Node
   executable and an empty private directory. Keep exclusive custody of
   the directory and executable through use. Retain failed attempts for
   inspection. Process launch requires a separate host software decision.
6. With `local-live`, call `live::attach` between turns under the host's
   exclusive session and router control. Supply a `live::LiveSession` with the current bindings,
   exact router and `|| agent.tool_catalog_view()` for the combined catalog.
   Include the decision, offer, staged package and checked Node version. The
   helper verifies the staged tree and active grant, asks Core to start the
   gated server and checks its published operation and input schema.
   On cancellation or an unconfirmed outcome inspect the router before
   resuming. Keep server and tool identities stable until old grants and
   pending decisions have retired. The host owns removal and shutdown.

This first local path supports one explicitly mapped operation per
self-contained Node MCPB with public arguments and no account. It refuses
governed attachment. Governed realms must use their native installation and
attachment controls. Stock realm hosts may need to reopen after installation.
The [hosted read path](README.md#let-a-team-request-a-reviewed-http-read)
handles a different case with account-bound access. Neither exercise
establishes live Slack sign-in or production Excel service support.

## When a colony needs tools

An individual agent can use Connect without Forge. A Forge destination can
also look up software for a team before its members exist. Parse the exact
[compiled requirements](../../../meta/installer/examples/capability-requirements/README.md)
with `embedded::ReadPlan::parse` and the destination's expected project.
Use `Catalog::plan` with the host's mapping from each full requirement to a
candidate ID. Check the roster and resource against destination policy.
Keep the two results separate.

* A startup requirement needs a working, authorized binding before that
  member starts. A candidate alone cannot satisfy it.
* A later request stays optional and needs an operator decision. Seeing a
  candidate gives the member no new permission.

The [studio fixture](tests/provisioning/studio.json) comes from a guided
conversation in Forge. The producer needs a read of the ideas repository
and may later ask for a release upload. A read adapter cannot publish the
build. The existing read-only team importer continues to refuse this mixed
plan. The ordinary Forge deployment path still holds unresolved service
checks. Discovery cannot clear that hold.
