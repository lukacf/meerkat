# Give a running agent a missing tool

A person asks for the numbers from a Slack channel in an Excel workbook.
The agent can already reason about that request. Its runtime has no Slack
or Excel tools. Connect gives the agent a way to obtain both without
leaving the conversation.

## Run with a configured model

The [`meerkat-connect agent` command](examples/connect_agent/README.md) starts one agent
with an empty MCP router. Bring reviewed recipes for on-demand installation
or [review a release](examples/connect_agent/README.md#prepare-a-suggested-release)
from the agent's research without writing a recipe. The host uses
Core's model factory, native decisions, grant checks and live router.
The [local Excel writer](examples/workbook/README.md) accepts a table from
any approved source. With `--node` and `--slack-app` the agent can
[propose both tools](examples/connect_agent/README.md#ask-for-a-slack-report)
before you select a destination or channel. Neither public search nor a
prebuilt recipe is required for those proposals.

Use the [live workbook check](examples/connect_agent/README.md#check-a-real-model)
to verify the agent can discover both tools and produce the expected cells
from fresh input on the configured provider. Record which provider and
model handled the call. Add `--reopen-model "$SECOND_MODEL"` to exercise
new requests against retained installations after closing the first session.
The [live discovery check](examples/connect_agent/README.md#start-with-an-empty-catalog)
separately starts with no recipes. The host can suggest a public reference
for the agent to verify. The agent sends public
searches to Exa through the standalone host's opt-in `--exa-search` route.
Treat scripted model runs as protocol checks.

## Check the protocol offline

From the workspace root on Linux or macOS, use Python 3 and Node 22.2 or
later. Set `CONNECT_FIXTURE_NODE` to an absolute Node path if necessary.

```sh
./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features remote-mcpb --lib --test connected_read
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

The [acquisition exercise](tests/connected_read/acquisition.rs) takes that
proposal through installation using a local mirror. The installer process
exits and the test removes the mirror. The host verifies the retained
installation, tries to attach before access is granted, then issues the
native approval. The original agent reads the channel through its new
tool. A separate loopback TLS test exercises the handoff from a pinned
HTTPS download into staging. These tests need no public network access.

The [empty-catalog terminal exercise](examples/connect_agent/prepare_acceptance.py)
uses two complete bundle leads. It rejects a mismatched pin, cancels a
software review, checks that the catalog stays empty and then accepts both
selections. It modifies an archive after review and verifies that installation
stops before any grant or launch. With the original bytes restored it
removes the mirror names, stages from the held files and checks the XLSX.

## From research to a reviewable release

A host with `remote-mcpb` can use
[`acquisition::preview`](src/provisioning/acquisition/preview.rs) to review
one Node MCPB release and one operation. Keep the original proposal intact.

- When the proposal includes a `bundle`, verify the URL, release and input
  schema independently. Pass the proposal and a trusted archive digest to
  `Release::checked`.
- When the agent provided only a citation and operation, leave `bundle`
  and `public_read` absent. The host can supply an independently verified
  `BundleLead` with the archive URL, SHA-256 and public input schema via
  `Release::from_citation`. This cannot replace an existing bundle or
  turn a fixed public read into a software installation.
- Call `fetch` only if the host authorizes this network request, or open a
  local mirror. Never follow the citation as an installation command.
- On a blocking worker call `inspect` with the file. Review the input schema
  in `Preview::evidence()`, inventory, manifest, public settings and platform
  requirements. The same Toolkit
  launch rules apply during preview and staging. Review the actual software
  and the proposed operation's behavior independently.
- Call `Preview::draft` with the host's verified publisher and license,
  public configuration, effect, tool alias and requested duration. Review
  the complete selection and keep its bytes and digest together under host
  control. No process, grant or catalog entry results from creating a draft.
- Only after software acceptance, use `ReviewedBundle::from_review` with
  that digest, those bytes and the original proposal. Publish the offer
  under the normal session catalog. Keep the file for later `stage` or use
  `install` for a separate verified download. Access still goes through
  Core. A changed schema at attachment stops the host before another turn.

## Offer a local build

For software built and reviewed locally, supply `ReviewedBundle::from_recipe`
with an independently pinned host recipe. Keep a public HTTPS `source`
citation. Set `archive_url` to the canonical local file URL of the built
archive, with a filename equal to its SHA-256 followed by `.mcpb`. The URL
records provenance only. Connect never opens the recipe path as an archive
or uses it as a download target. The host supplies an open archive to
`stage`, or selects a directory with `--mirror` in the terminal. Toolkit
verifies the bytes against the reviewed digest. Existing installations can
reopen from a verified receipt after removal of the original archive.
Public bundle proposals continue to require HTTPS.

## Embed it

```toml
[dependencies]
meerkat-connect = { path = "connect/crates/meerkat-connect", default-features = false, features = ["remote-mcpb"] }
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
   `AgentFactory::with_mcp_adapter_composer`. The [terminal host](tests/connected_read/live_add.rs)
   keeps Core's original dispatcher.
3. The agent calls `find_connector` with a short service name or keywords.
   With `connector-research`, hosts can supply `with_public_search` and
   `with_proposals` independently. Explicit `public_search: true` permits a
   search on a miss only where host policy permits it. Send only public
   terms. Governed sessions need their native search authority. Treat
   returned text, citations and `propose_connector` fields as untrusted.
   The host owns deduplication by session, run and call. A proposal carries
   no installation command and creates no grant. An optional
   `public_read` proposes a resource ID, purpose ID and exact public
   arguments for a hosted read without an account. It cannot accompany
   a bundle. A host can present this as a draft after independently
   selecting the endpoint and inspecting the operation. Validate the
   arguments with `PublicInspection::check_arguments` and show the full
   scope for review. See the [public read walkthrough](examples/connect_agent/README.md#use-an-actual-public-service).
   If the raw operation name is missing, the host can confirm an
   independently verified account-free HTTPS endpoint and call
   `PublicInventory::discover`. The transport closes before the host
   gets the snapshot. Review `operations()` before sharing names with
   a model. Require one fresh proposal and consume that same snapshot
   with `select` to get the `PublicInspection`. A name or a citation
   never establishes the effect or permits a call.
   The remaining steps cover installation of a software bundle.
4. The host reviews a provider, its release and the access it needs. With
   `remote-mcpb`, keep the unmodified proposal and a host-authored
   [recipe](src/provisioning/recipe.rs) together as an
   `acquisition::Selection`. Verify the publisher, archive SHA-256,
   entrypoint, public settings, input schema, effect over **all** arguments
   and license. Retain the reviewed JSON and its independent SHA-256 pin.
   Never accept a self-reported digest or a model's assertion of approval.
5. Pass the saved selection, review pin and original proposal to
   `ReviewedBundle::from_review`. Call `install` on the result for HTTPS,
   or `stage` on a blocking worker for a local mirror. Install uses the
   reviewed archive URL. A citation is only evidence. Connect refuses
   redirects, ambiguous URLs, nonpublic addresses and changed bytes.
   Keep a private, empty 0700 root per attempt and a trusted Node executable
   under exclusive host control. Reconcile failures before retrying.
6. Publish `installation.offer()` in the host catalog. The agent asks for
   the candidate ID with `request_connector`. Core owns the decision, grant,
   expiry and revocation. Wait for the tool to appear before using it.
7. After separate process launch approval, call `installation.attach`
   between turns under exclusive session and router control. Supply
   `live::LiveSession` with the current bindings, exact router and
   `|| agent.tool_catalog_view()`, the native decision and the observed
   Node version. The helper verifies the staged tree and active grant, asks Core to start the
   gated server and checks its published operation and input schema.
   On cancellation or an unconfirmed outcome inspect the router before
   resuming. Keep server and tool identities stable until old grants and
   pending decisions have retired. The host owns removal and shutdown.

For recovery retain `installation.staged().evidence()` with the review
under host custody, outside the installation directory. Repeat
`from_review` and use `reopen` on a blocking worker to verify the tree in
place. No archive download or prior process is needed. The host still has
to check access and launch policy before attachment. Hosts already holding
pinned package, activation and configuration documents can use the
lower-level `local-mcpb` staging and recovery APIs and `local-live`
attachment without enabling HTTPS acquisition.

For one portable record of a local installation, call
`ReviewedBundle::receipt` with the installation. Store the returned bytes
outside the staged tree and retain their SHA-256 independently. The record
includes the reviewed recipe, offer ID and Toolkit evidence. On a blocking
worker, call `ReviewedBundle::reopen_receipt` with those bytes, the trusted
digest, the installation root and the trusted Node path. A fresh session
still needs its own grant. The [terminal host](examples/connect_agent/README.md#keep-installed-tools-for-another-session)
also handles entry locking, library selection and incomplete shutdown.
Exercise it with two real model sessions on the configured provider.
Both models can be the same. The operator harness approves only the Slack
simulation and local writer it built for this exercise.

```sh
python3 -B connect/crates/meerkat-connect/examples/connect_agent/live_workbook.py \
  /absolute/path/to/meerkat-connect --config "$MODEL_CONFIG" \
  --model "$MODEL" --builtin-writer --reopen-model "$SECOND_MODEL"
```

This local path supports one explicitly mapped operation per
self-contained Node MCPB with public arguments and no account. It refuses
governed attachment. Governed realms must use their native installation and
attachment controls. Stock realm hosts may need to reopen after installation.

### Collect registry recommendations

With `remote-mcpb`, give each standalone session its own
`provisioning::research::registry::Registry`. Mount it with
`ConnectorTools::with_registry_search`. Add
`with_registry_recommendations` with a `RegistryRecommendationSink` to
let the agent recommend observed servers and packages for inspection.
Both options are required. Before revealing private details, call
`Registry::finish` to block new registry searches. This leaves earlier
listings available for review. Close Exa separately with `Exa::finish`
if enabled. Requests already in flight can still complete on either route.

The sink receives the registry’s exact listing, the agent’s public need
and rationale, and the session, run and call IDs. Deduplicate those IDs
across all suggestion kinds. Check `PackageListing::conflicts_with`
against the latest `Registry::packages()` before showing a recommendation.
A later search can reveal conflicting checksums for the same URL.
Treat the listing and recommendation as unverified. Keep publisher checks,
software approval, launch and access decisions separate.

### Import an npm stdio server

On Linux and macOS, `remote-mcpb` also enables
[`provisioning::npm`](src/provisioning/npm.rs). Use `Registry::lookup_with_npm`
for package leads. Check `NpmListing::conflicts_with` against the complete
session’s `npm_packages()`. Treat both the registry record and the agent’s
recommendation as unverified.

1. After the operator approves contacting `registry.npmjs.org`, call
   `npm::fetch::acquire(&listing.package, &listing.package_version)`. The
   registry sees the package and dependency requests. Connect resolves
   supported ranges, checks SHA-512 integrity and builds a local MCPB with
   the exact lock and files. It runs neither npm nor package scripts.
   For offline inspection, pass a v3 package lock and each unique tarball
   to `npm::inspect` on a blocking worker.
2. Present `bundle.review()`, `bundle.files()` and `bundle.minimum_node()`.
   Verify the publisher and all code independently. The registry’s hashes
   identify bytes. The label `local-npm-import` identifies the importer.
   Keep the review and the operator’s approved archive SHA-256 separately.
3. Pass that pin to `bundle.approve`. Only after independent launch approval,
   prepare the returned archive in a disposable private directory and call
   `list_once` with a trusted Node runtime. **This runs unsandboxed code**
   with the host user’s file and network access. Keep the returned file and
   operation schemas. Dispose of the listing tree.
4. Use `NpmReview::recipe` with the selected operation, observed schema and
   host settings. Preserve a citation-only proposal with the same source
   and operation. Review the selection, then use the retained file with
   `ReviewedBundle::stage`. Continue through the normal launch and Core
   access checks above. A later fetch can resolve a different dependency
   tree and requires a new review.

Choose a public package with one JavaScript bin, no arguments, settings
or credentials, and a Node version compatible with 22 or later. This
importer accepts at most 254 package placements and 128 MiB of tarballs
before and after decompression, subject to the MCPB file and path limits.
It omits optional-only dependencies during resolution. Unsupported ranges,
install scripts, native builds, links, bundled modules, shrinkwrap files and
platform-specific requirements can prevent import. A successful import
does not establish MCP compatibility or prove a read is safe.

#### Check a real registry selection without launching it

Choose a search term you can disclose to the public MCP Registry and an
exact npm package and version you approve downloading with its dependencies.
Set `CONNECT_TEST_MCP_KEYWORD`, `CONNECT_TEST_NPM_PACKAGE` and
`CONNECT_TEST_NPM_VERSION` in the test environment. From the repository root,
run the following opt-in check.

```sh
./scripts/repo-cargo test -p meerkat-connect --locked --no-default-features \
  --features remote-mcpb --lib live_npm_registry_selection -- --ignored --nocapture
```

The test checks for a matching current listing and inspects the locked
archive in a temporary file. It prints counts and digests for comparison.
It stops before approval, tool listing or installation. Review the code
and publisher separately before allowing any launch.

### Make host setup options discoverable

With `connector-research`, register a proposal sink using `with_proposals`.
Then add public setup metadata with `with_local_setup`. For example,
use `workbook::setup()?` for a host able to run the embedded writer or
`SlackApp::setup` on a reviewed registration. Keep the account, secrets,
channel and destination out of this metadata. A local miss can return
`local_setup` with a provider, citation, operation, server and description.
The agent still needs to propose the setup. The host can recognize a
plain proposal using `LocalSetup::matches_proposal` and check
`LocalSetup::available` against the latest catalog. Treat every field
of the proposal as untrusted. Construct the candidate independently.
Only the resulting candidate has an ID for a Core access request.

When registration is missing, register the public search executor before
adding a setup with `requires_registration` set. For example, use
`slack::research_lead()` in place of the registered Slack setup. Matching
local searches then show `research_leads`. These supply a starting point
for research and are excluded from the recorded search results. Only an
explicit public search calls the executor.

A proposal sink can return a host-owned public citation from
`review_reference` when a suggestion names a known operation but cites
the wrong source. The original suggestion and its evidence stay intact.
The agent can check that reference against live public results and send a
new suggestion. The terminal enables this for Slack when Exa is configured.

### Offer a local Excel writer

With `remote-mcpb` on Linux or macOS, call
`provisioning::workbook::package(output, mirror)` to get a recipe and
inert archive bytes from the [embedded sources](examples/workbook/README.md).
Use a host-owned private temporary mirror and an existing private output
directory owned by the same user. Supply both canonical absolute paths
from trusted host controls. Expose only the offer to the model.

Store the bytes as `<archive_digest>.mcpb` in the mirror. Review the
recipe and archive digest, including the fixed destination. Use the
normal reviewed bundle, installation, Core grant and launch flow above.
The server can write one `report.xlsx` if the name is free. A retained
installation still targets that directory after the mirror is removed.

## Discover and attach a public read

The [live public read](examples/connect_agent/README.md#use-an-actual-public-service)
exercises one continuous session from research through the first call.
For a suggestion with a recognized citation and exact operation, call
`http::PublicReadProfile::find`. The first built-in profile covers Microsoft
Learn documentation search. Display its endpoint, operation and expected
definition digest. After operator confirmation, call `profile.inspect(server)`.
It contacts only the endpoint in the profile and refuses a changed definition
before returning the inspection. A match does not prove the agent consulted
the source. The operator still chooses the arguments and reviews access.

For your own standalone host, use `HttpRoutes::build` as below. Given
an independently verified public endpoint and operation, call
`http::PublicInspection::inspect`. Display the provider description, tool
audience and input schema for review. Once you confirm the read-only
scope, call `reviewed_read` with a unique published name, resource,
purpose, public description and fixed arguments. This checks the arguments
and pins the definition in the offer. Register it before publication.

After a matching request and operator approval, execute the Core grant
and call `routes.attach` between turns. The dedicated router permits OAuth
lookups only for explicitly selected accounts. Public reads have no
account. They cannot be opened through the account descriptor or passed
to an account-based team host. If attachment is unconfirmed, stop and
shut down the router before allowing another turn. A server can change
behavior without changing its tool definition. Verify the service itself.

## Give the same agent an account-backed read

Enable `agent-host` to combine local installations and HTTP reads in one
new standalone session. See the [interactive walkthrough](examples/connect_agent/README.md#add-a-hosted-read-during-the-conversation)
for the descriptor and operator actions.

1. Call `http_routes::HttpRoutes::build` with session-owned bindings, a
   Core OAuth resolver, the grant gate for unconfigured MCP servers and
   no initial servers. Retain the returned agent and routes together.
   Use `routes.router()` for both transports. The factory installs the
   call policy once. Keep existing realm policies on their native hosts.
2. Between turns, verify the service, subject, read effect and provider
   permissions. Construct `http::HttpOffer::reviewed` from the operator's
   exact bytes and digest. Register it with `routes.register` before
   publishing its offer. Keep the same Arc for attachment. The server
   name stays bound to that review for the session.
3. After a request, use Core's host auth service to confirm the designated
   account. Get the operator's connection decision, execute the native
   grant and call `routes.attach` with the original live session. The
   grant covers the operation. The router's `FixedHttpRead` checks its
   exact public arguments before each call. Sign-in alone grants no tool.
4. Retire grants and shut down the router on exit. The example uses an
   ephemeral account store. Signing out locally ends the session.

For colony use see [team HTTP reads](README.md#let-a-team-request-a-reviewed-http-read).
The local exercises do not establish live Slack sign-in or production Excel
service support.

### Embed Slack account review

On Linux and macOS, `agent-host` includes
[`provisioning::slack::SlackApp`](src/provisioning/slack.rs). A host
can use the same profile without the terminal or Forge. See the
[Slack walkthrough](examples/connect_agent/README.md#review-a-slack-channel)
for the registration format and limits.

* Verify the operator's metadata with `SlackApp::reviewed` and its independent
  digest. Wrap the app in an `Arc`. Compose `app.account_strategy(ordinary)`
  into the session's `HostAuthService` with `with_mcp_account_strategy`
  before constructing its MCP resolver. The ordinary strategy handles
  unrelated issuers.
* To [register after discovery](examples/connect_agent/README.md#add-the-app-during-review),
  create a session-local `Arc<OnceLock<SlackRegistration>>`. Give a clone
  to `SlackApp::deferred_account_strategy(slot, ordinary)` before creating
  the resolver. Slack account checks fail until the slot is filled.
  Between turns, review the registration and proposed read together.
  Set the slot once with `SlackRegistration::from(app)` on acceptance
  and keep the same Core authority and resolver throughout. To bind host
  settings to the same decision, use `SlackRegistration<T>`. The terminal
  stores the private file location in that record. Only the host reads
  those settings. The account strategy uses the immutable reviewed app.
* Use `app.offer(channel, limit)` for the operator's selection. End public
  research before publishing the offer. The terminal calls `Exa::finish`
  between turns. Review and register the offer as above.
* After login confirmation call `app.install` on that same auth service
  with the selected read's identity and a closure supplying a
  `McpOAuthClientSecret`. Core owns the client profile and browser flow.
  The strategy checks the user via [Slack's auth.test](https://docs.slack.dev/reference/methods/auth.test/),
  including the app ID when reported. Core checks the observed workspace
  and user against the expected account. Continue with the separate
  native grant and attachment only after successful verification.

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
build. Version 2 of the [portable team](tests/fixtures/portable/studio.json)
carries the proposal separately from session reads. The
[local operator](examples/portable_team/README.md#review-a-game-build-locally)
can review and save one HTML build privately. This leaves public uploads
and the ordinary Forge deployment checks unresolved.
