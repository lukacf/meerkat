# Changelog

All notable changes to Meerkat Connect are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/).

## Documentation erratum - 2026-11-12

This clarifies documentation for released Connect 0.9.14; it is not a new
runtime change. The peer-delivery entries in the 0.9.11 **Known limitations**
section, carried forward in the changelog distributed with 0.9.14, describe
reply and Recorder refusals too categorically. Those historical entries and
the released tags are unchanged.

In Connect 0.9.14's selected member composition, the receiver's standing
selection permits messages and replies to the actual sender (not requests),
and writes to its own Recorder. Requests and sends to other peers are outside
that selection. A same-process governed delivery also narrows each operation
by the sending work's current grants for its target: an operation without that
target coverage is refused. Coverage is necessary, not a guarantee of success.
This does not assert that any particular governed reply or Recorder write has
been qualified at runtime.

A delivery without a governed origin still uses the receiver's standing
selection; it does not gain unrestricted authority. A network delivery carries
no governed origin, and Connect must resolve its sender in the receiving
member's local mob roster or refuse it. This describes Connect's selected
composition, not a general rule for all Core hosts or a qualification of
cross-network deployment.

The current [host composition](https://docs.rkat.ai/connect/guides/host-composition)
and [access-control](https://docs.rkat.ai/connect/reference/access-control)
guides give the conditional wording for Connect 0.9.14.

## [Unreleased]

### Added

- Channel adapters can record an outcome for each attachment and explain
  a rejection in the original conversation even when no agent runs.
- The Python toolkit can bind an authenticated upload or an authorized
  provider reference to the original conversation, hand off a specific
  revision and return a file privately. If a send may have succeeded,
  the host can reconcile its receipt before risking a duplicate.

### Changed

- A Connect session that names no model takes the default of the OpenAI
  route its realm serves it on, as Core's sessions do from 0.9.23: on an
  OpenAI API key route `gpt-6.3-astra`, Core's OpenAI default from that
  release; on a GitHub Copilot route, a ChatGPT sign-in route or Azure
  OpenAI `gpt-6-astra`. Every model resolution of Connect reads the realm
  the session is stored and built in, not the reserved `global` realm.
  Setup beside a chosen Copilot route of another provider writes
  `gpt-6-astra` into the OpenAI route it creates. A model chosen in setup,
  a configured model and the `default_model` of a binding the request names
  are read first, as before.

### Fixed

- A member recorded on an earlier runtime builds on a later one. An
  installed host checks every member it builds against the tool surface it
  recorded for that member: when the member's application was completed, or,
  for a member admitted later, when it was first built. A runtime that mounts
  one native tool more than that record names built a member the host
  refused (`prepared tool has no selected installed-artifact association`
  for an installed member; a dynamically admitted member was refused at its
  next wake), so an upgrade of the runtime could stop every member of an
  installed application until the application was completed again. The
  installed host now tells the runtime which native tools its record names,
  and the member is built without the runtime's other native tools: a
  native tool a later runtime adds is absent for that member, and it gets
  the tool when its application is completed again (a member admitted on
  the later runtime records it at its first build). A tool the host itself
  supplies is never left out. A member whose record holds a native tool's
  name for a tool of another kind is refused as before.

  The deferred catalog's two control tools (`tool_catalog_search`,
  `tool_catalog_load`) are the runtime's own, composed for a member whenever
  its catalog is exact, and the host no longer asks its record for them: a
  member recorded before its runtime composed them is built and is offered
  them, where it was refused before. They are known by name and by the
  control tools' own source together; a tool registered under one of the
  two names from any other source is judged as every other tool. For a
  dynamically admitted member the recorded list and the built list are
  compared without the two. `request_tool_grant` is not among them and is
  still required in the record of a member that mounts it: the runtime
  mounts it for a member exactly where Core 0.9.19 did (where the member's
  build installs a tool grant gate), so a record made on Core 0.9.19
  already names it wherever it is mounted. Apart from this the host's
  checks are unchanged. One of them runs the other way and is not opened by any of
  this: for a dynamically admitted member the tools its class's own factory
  supplies, recorded for the member, have to be among the
  built tools; that list holds the application's tools for the class and
  none of the runtime's.

  To know: a member built without native tools its profile mounts logs one
  warning (target `meerkat::tools::left_out`) with its session and the names
  left out. The member's system prompt still describes every comms tool its
  profile mounts, and a skill that describes a native tool (`memory-retrieval`
  for `memory_search`) stays listed for a member built without that tool. A
  catalog entry that could not be called when the record was made, and so is
  not in it, is still refused once the member's catalog is exact.

### Security

- `cookie` is updated from 0.18.2 to 0.18.3 for RUSTSEC-2026-0594.
  `meerkat-connect` depends on `cookie` directly and now requires exactly
  0.18.3; it is also taken through the `cookies` feature of `reqwest` and
  through `cookie_store`. Of the workspace's packages only
  `meerkat-connect` asks for it; a Cargo build of any other package alone
  does not hold `cookie`. A build that unifies features across the
  workspace does: a whole-workspace Cargo build and the Bazel graph build
  one `reqwest` with the `cookies` feature, so `cookie` is linked wherever
  `reqwest` is, as before this change and with the same features of
  `cookie`. By RUSTSEC-2026-0594, private (encrypted) cookies were sealed
  with a nonce drawn from `rand`'s thread-local generator, which continues
  from the same buffered bytes on both sides of a `fork()`, so private
  cookies sealed after a fork in two such processes under one key can
  share a nonce; 0.18.3 obtains nonces directly from the operating system.
  Connect does not use private cookies: no Connect crate names
  `PrivateJar`, `cookie` is resolved with the features `percent-encode` and
  `percent-encoding` alone
  (`cargo tree --workspace --all-features -i cookie`), and its entry in
  `Cargo.lock` depends on `percent-encoding`, `time` and `version_check`
  only, with no AES-GCM or `rand` crate. What Connect calls is
  `Cookie::parse`, `Cookie::build` and the `SameSite` and expiry
  attributes (`src/forge.rs`, `src/paired_host.rs`,
  `src/paired_host_device.rs`).

- `serde_json` is updated from 1.0.154 to 1.0.157 for RUSTSEC-2026-0649 and
  RUSTSEC-2026-0650 (Core's changelog has the detail). Connect's crates take
  `serde_json` through the workspace requirement, which is now 1.0.157.

## [0.9.17] - 2026-11-18

### Breaking

- `meerkat-connect` started without `--state-root`, with `--realm X` or with "new" and a name in its terminal picker: the realm is now looked for under every ancestor's state root, as `rkat` looks for it (see Meerkat's changelog for this release: Breaking, "Where a realm is looked for", and Upgrade, "Before you upgrade, find realms that exist twice"). A realm X that exists under a farther ancestor's root, a home-level root included, is taken from there, where X was made or used in the user-global root; in the picker this happens after "new" and without a word. X under two state roots on the path refuses the start: `resolve selected realm: realm 'X' exists under more than one candidate state root: ...`, exit status 1. A `.rkat` entry on the path that cannot be examined refuses the start before any prompt (`resolve selected realm: ...` or `resolve realm inventory roots: ...`, exit status 1). Application setup, the gateway's stdio binding and the Python and TypeScript toolkits name their state root and are not affected. Before you upgrade, run the finding command of that Upgrade note for the directory you start `meerkat-connect` in. (Read from the source; not run.)

## [0.9.16] - 2026-11-16

### Fixed

- A profile used for agents hosted by Connect's native host may list
  `ask_user` in `tools.deny`. In 0.9.15 the build of such an agent was
  refused with the deny
  (`profile '<name>' denies tool 'ask_user', which is in none of its tool vocabularies`):
  the native host decides its members' tool surface itself, so they are
  given no stock `ask_user`, and the deny named a tool no part of their
  build knew. Meerkat Meta now knows the stock name on every member build
  (see the Meta changelog), so a profile shared with a Meta gateway, where
  the deny is the documented way to keep the tool from a member, no longer
  meets that refusal. What was run: rows on a Meta host that decides its
  members' tool surface as the native host does (it installs a member
  registration hook), where a member on a denying profile builds and is
  not offered the tool. It was not run through Connect's native host. For
  the native host the rest is read from the source: its registration
  judges the tools a member's build holds and the ones it offers, and
  reads neither the build's tool policy nor a profile's deny list, and a
  deny of a name that no tool of the member has changes neither of those
  lists, so the host is asked to decide the same surface as without the
  deny. Its agents are still not offered the tool, with the deny or
  without it. Affected: 0.9.15 only (0.9.14 has no stock `ask_user`).

- Release tooling: the request that adds a file to a Connect release now
  states the length of the file. The upload host refuses a request without
  one ("Bad Content-Length"). The candidate tool of 0.9.10 through 0.9.15
  sends the earlier request, and so does the release upload tool, which
  exists since 0.9.15 and uploads through it. An empty file is now refused
  before any request is made. The installed product is unchanged.

- Package README: the install line is corrected. The README inside the
  published `@rkat/toolkit` 0.9.15 package says "Install the tagged 0.9.0
  release" and gives an address in the former standalone repository that
  does not exist (it answers 404); the Python SDK's `HOME_ASSISTANT.md`
  gives the same for the wheel. The published `@rkat/toolkit` 0.9.15 package
  keeps that line; the Python guide is a repository file and is in no
  published 0.9.15 package. From 0.9.16 both name no fixed release and point
  to the SDK page; install as that page says.

## [0.9.15] - 2026-11-15

### Fixed

- On macOS, a prompt whose input is a socket failed with "Operation not
  supported on socket"; it now treats that answer like a pipe or socket with
  nothing to discard.

### Security

- `rustix` is updated from 1.1.5 to 1.1.6 for RUSTSEC-2026-0486. Releases
  through 0.9.14 build with 1.1.5. `meerkat-connect` and `toolkit-package`
  depend on `rustix` directly and now require exactly 1.1.6; it is also
  taken through `cap-std`, `tempfile`, Meerkat Core and Meerkat Meta, and
  `xattr` through `tar`. Meerkat Core and Meerkat Meta, which Connect
  builds on, now require rustix 1.1.6 or later. The advisory is about the
  `getxattr` and `listxattr` functions of `rustix::fs` (with their `l` and
  `f` forms), which mark bytes they never wrote as initialized when they
  are given a zero-length buffer. No Connect crate calls them. Of the
  crates Connect builds with only `xattr` does, and `tar`, the one crate
  that uses `xattr`, calls it only to set attributes while unpacking, so
  Connect's own use is not known to be affected. The library kits built
  through 0.9.14 hold tools built with `rustix` 1.1.5; the kits are rebuilt
  at the next Connect release.

### Known limitations

- Agents hosted by Connect's native host are not offered Meta's `ask_user`
  tool in 0.9.15, as in 0.9.14: a host that decides its members' tool
  surface itself is given no stock `ask_user`. A member of a host's own Meta
  runtime is offered it, as every member of a Meta runtime is from 0.9.15;
  that includes the members built with the stock Console's setup customizer
  (the preparation member and a recipe member). To keep the tool from such a
  member, list it in the profile's `tools.deny` (`deny = ["ask_user"]`).

- A profile used for agents hosted by Connect's native host must not list
  `ask_user` in `tools.deny`. Those agents are not offered the tool, and
  with the deny their build is refused
  (`… denies tool 'ask_user', which is in none of its tool vocabularies`;
  by a run on this release's code). This matters for a profile shared with a
  Meta gateway, where the deny is the documented way to keep the tool from a
  member.

## [0.9.14] - 2026-11-11

Meerkat Connect 0.9.14 is part of Meerkat 0.9.14 (Core 0.9.14, Meta 0.9.14
and Connect 0.9.14, released together): GitHub release `connect-v0.9.14`, a
full release that is never the repository's latest.

`@rkat/toolkit` accepts its optional peers `@rkat/sdk` and `@rkat/meta-sdk`
from 0.9.14, and its source builds and tests run against the SDKs of the
same commit. See Changed.

### Changed

- `@rkat/toolkit` accepts its optional peers `@rkat/sdk` and `@rkat/meta-sdk`
  from 0.9.14 below 0.10.0 (`>=0.9.14 <0.10.0`; it accepted them from 0.9.10):
  the package is built and tested with the SDKs of its own release, and each
  release moves the floor to its version; a release that reaches the ceiling
  also moves the ceiling, to the next minor release on the 0.x line (at
  0.10.0 the peers become `>=0.10.0 <0.11.0`). Its development dependencies link
  `@rkat/sdk` and `@rkat/meta-sdk` from the same checkout instead of
  installing the published 0.9.10 packages, so source builds and tests run
  against the SDKs of the same commit; build the repository's
  `sdks/typescript` and `meta/sdk/typescript` first (see BUILDING.md).

## [0.9.13] - 2026-11-11

Meerkat Connect 0.9.13 is part of Meerkat 0.9.13 (Core 0.9.13, Meta 0.9.13
and Connect 0.9.13, released together): GitHub release `connect-v0.9.13`, a
full release that is never the repository's latest.

Connect 0.9.13 holds every change of Connect 0.9.12, which was not released
because the `meerkat-meta` 0.9.12 crate it builds against was never
published.

First-run setup on a Linux prefix packaged from Connect's resources no
longer ends `owner_refused`, and native services attach under sustained
heavy CPU load. See Fixed.

The next host settles an access decision a lost host left pending, so a
fresh approval of the same request is accepted and issues its grant once.
See Fixed and Upgrade notes.

### Changed

- Connect releases are full GitHub releases, no longer prereleases. A
  Connect release is still never the repository's latest: Core's release
  stays latest. The `connect-v0.9.10` and `connect-v0.9.11` releases were
  changed to match.

### Fixed

- `toolkit_installed_service_candidates` no longer returns run after run of
  pages with no candidate. A list call now reads on from its cursor until
  its page holds a candidate or the list ends, and starts no new read after
  20 seconds; a page that stops there without a candidate carries
  `scan_incomplete: true` and a notice to call again with `next`, so it no
  longer looks like the end of the list. Reading the list also no longer
  lengthens it: the package owner's readback keeps its private files in a
  `readback-` directory beside the setup attempts, where the list does not
  look.

- The shared setup owner names each peer whose close failed: one stderr
  line per peer, `local_setup_connection_diagnostic phase=peer_close
  peer=<n> exception=<class> errno=<code>`, in the closed categories of its
  other peer diagnostics and never with exception text or paths. Before, a
  failed peer close left no trace of the peer or of what failed.

- The shared setup owner removes its private sockets and their directory in
  `/tmp` even when a peer's close fails, still each only while it is the
  socket the owner bound. A removal it refuses or that fails no longer
  replaces the failure the owner reports: that failure is raised with the
  removal's failure as its context. Before, a failed peer close left the
  sockets behind.

- Resource packaging pins the Linux library Connect 0.9.11 ships,
  `toolkit-library-20261109-connect-ad31c1fd`, in
  `scripts/package-connect-resources.py` and the product's
  `release-manifest.json`, and the starter exported with it is the Linux
  default starter. They pinned
  `toolkit-library-20261009-installed-entry-recovery`, whose bootstrap
  refuses `--enable-public-github-research`, an argument product
  preparation always forwards, so every first-run setup on a Linux prefix
  packaged from those pins ended `owner_refused` at the bootstrap.

- Under sustained heavy CPU load, attaching a native service no longer
  stalls before all of its members are attached. A readiness check's 250 ms
  budget now bounds only its waits for the member and the optional read of
  a failure's detail; its currentness checks run outside the budget and
  still refuse what they refused before. A member that is ready is seen
  ready even while one currentness check takes longer than the whole
  budget, so the members after it are attached. The 0.9.11 known limitation
  no longer applies.

- After a host loss, or a close that ran out of its 30-second join bound, an
  access decision whose native issuance was still pending no longer stays
  pending. The next host settles it when it starts, from what the native grant
  owner recorded, and issues nothing itself: a decision whose grant the owner
  recorded is settled as issued, and one it recorded no grant for ends as not
  issued, so a fresh approval of the same request, or an exact retry of the
  decision, is accepted and issues its grant once even when its evidence,
  approving parent or computed deadline differ, while a request with different
  content is refused as a conflict. The 0.9.11 known limitation no longer
  applies.

### Security

- The bundled SQLite is 3.54.1 (RUSTSEC-2026-0459): Connect builds with
  rusqlite 0.41.1 and libsqlite3-sys 0.39.1. SQLite before 3.54.0 can
  return uninitialized page-cache memory to ordinary queries when it opens
  a database together with a write-ahead log of a different page size.
  Stored values keep their encoding.

### Upgrade notes

- Downgrade: an access decision the next host ended as not issued records the
  issuance state `not_issued`. A Connect without this change answers a
  conflict when that decision is applied or read again; other decisions are
  unaffected.

## [0.9.12] - 2026-11-10

Connect 0.9.12 was not released: the tag `connect-v0.9.12` has no GitHub
release and no packages, because the `meerkat-meta` 0.9.12 crate it is built
with was never published. Its changes are listed under 0.9.13.

## [0.9.11] - 2026-11-09

Meerkat Connect 0.9.11 is part of Meerkat 0.9.11 (Core 0.9.11, Meta 0.9.11
and Connect 0.9.11, released together): GitHub release `connect-v0.9.11`, a
release that is never the repository's latest.

### Changed

- Application setup refuses a definition whose profile names
  `auth_binding` (the profile key Meerkat 0.9.11 adds), in TOML or native
  form, and refuses a retained setup whose definition names one when it is
  read again: which binding a member's credentials come from is the
  operator's choice, not the application definition's.

- A reply, message or request that a member's governed work sends to another
  member in the same process now runs under the sending work's requester.
  Connect binds the receiving work with the sending member as its ingress
  actor and every work of the sending work as a contributor, as Core 0.9.11
  requires, and each operation of the receiving work is narrowed by the
  sending work's current grants for that target. Host-triggered deliveries,
  deliveries from members that run no governed work and deliveries over a
  network are bound as before, under the receiving member's own standing
  grants.

- Connect refuses, before it records anything, a governed delivery it cannot
  bind so: one whose sending work is in another realm or ingress domain, or
  whose origin names another agent than the member that delivered it
  (`origin_unverifiable`); one whose sending work has a host-policy or
  service-mandate original (`sender_basis_unbounded`); one whose sending work
  names more than 64 works (`contributor_bound_exceeded`). The delivery ends
  rejected.

- Every Toolkit binder answers Meta's typed bind contract: definite refusals
  are typed (`denied`, `closed`, `unavailable`; the two capture doors answer
  `withheld`). The shared original binder and the helper submission and
  preparation answer "not now" at a held source collection only before their
  attempt's first durable write; past it they keep their shipped outcome. The
  helper preparation's own wait-and-bind-again loop is removed: Meta's send
  loop waits outside the identity's lock.
- The peer ingress binder answers a delivery whose binding is pending as
  pending instead of waiting for it inside its bind, and records the peer
  source record as its attempt's first durable effect. Where the shared
  original binder still waits in place inside a bind in this release (its
  checks after a first durable write, its custody recovery enrollment), a
  peer bind waits there too.
- A binder's input check answers "not now" only inside a governed bind,
  before its attempt's first durable write; called outside one it keeps its
  shipped outcome.
- A workflow launch waits out its binder's "not now" answers only within its
  dispatch's deadline (its request deadline or its remaining tool time,
  whichever ends first, within Core's owner-change bound), as every other
  wait of the launch.
- A setup acquisition's admission that reads its original's source facts in
  conflict (contention: another writer's change in flight) waits it out
  through Core's owner-change waiter, within its deadline and the dispatch's
  remaining tool time, and reads again; a conflict that outlasts the wait is
  answered as unavailable (retryable). It was answered as `access_denied`
  ("not allowed by policy"), although no policy refused it.
- A Find's work step answers contention as unavailable (retryable), never as
  `access_denied`: an owner change its helper's first binding check meets
  (another original's first binding, for example) is waited out through
  Core's owner-change waiter and the bind made again, and one that outlasts
  the wait is unavailable. The workflow call gate, plan staging and the
  setup report tool answer a conflict in a source's facts as unavailable too.
  Each answered `access_denied`.

- `@rkat/toolkit` accepts any `@rkat/sdk` and `@rkat/meta-sdk` from 0.9.10
  up to, but not including, 0.10.0 as optional peers (`>=0.9.10 <0.10.0`;
  each was one exact version), so it installs next to the 0.9.11 SDKs
  without a peer conflict. Its development dependencies and lock keep the
  published SDK versions it is built and tested against.

### Fixed

- Service finalization reads its retained documents (the receipt, the MCP
  document, the selected configuration and the selected service inputs) only
  from a regular file of at most 1 MiB. A symbolic link, a FIFO or another
  special file at that path is now refused before any read, so finalization
  no longer waits on a FIFO that has no writer.

- Setup: after a reviewed setup conversation closed, the setup that
  continued in the same process could reopen the realm with its governed
  work and configured MCP connections unavailable, or have the realm's
  grant owner refused when the setup finalized, while tasks of the closed
  conversation were still ending. The close now hands the realm's grant
  owner back, so the finalization and the continuation restore it at once.
  An installed host's close hands its own grant owner and its originals
  store back the same way, as its last step, once every task of the host
  that can still use them has finished: the host's admitted work and its
  presenters are joined first (within 30 seconds), so work admitted before
  the close completes instead of being refused, and a host reopened in the
  same process opens both at once instead of being refused while tasks of
  the closed host are still ending. After a host loss the close hands both
  back as soon as it settles, and work still running then fails.
  `SqliteStore::release_custody` (in `toolkit-store`) ends a store's
  physical custody for every clone, after any operation already running on
  it, and unlocks its owner file before closing it; `SqliteStore::custody`
  is that custody's handle. `NativeHostLifetime::bind_native_grant_custody`
  and `NativeHostLifetime::bind_native_store_custody` (in `meerkat-toolkit`)
  name the grant owner and the store a host's close releases, and
  `PrivateHostLifetimeControl::release_native_custody` is that release.

### Security

- `zip` is updated from 2.4.2 to 9.0.4 for RUSTSEC-2026-0367,
  RUSTSEC-2026-0368, RUSTSEC-2026-0369 and RUSTSEC-2026-0429. They affect
  `zip`'s archive extraction functions, which Connect never calls: it reads
  MCPB bundles with its own bounded ZIP32 reader. `zip` is linked only
  through `toolkit-package`'s `local-artifacts` feature, which
  `toolkit-mcpb-install` uses; `meerkat-connect` and `toolkit_gateway` do
  not link it.

### Upgrade notes

- Downgrade: the source row of a governed peer delivery records the sending
  work's requester, agent and works. A Connect without this change refuses to
  open a source store that holds such a row. Rows written before the upgrade
  are unchanged and read as before.

### Known limitations

- After a host loss, or a close that ran out of its 30-second join bound, an
  access decision whose native issuance was still pending stays pending: the
  next host does not settle it, and a fresh approval of the same proposal is
  refused as a conflict. Make a new proposal for that access instead.

- A member's work cannot answer a reply, message or request that another
  member's governed work sent it in the same process. Each operation of the
  work that such a delivery starts must also be allowed by the sending
  work's grants, and a member's standing grants allow only replies to that
  member's own sender and writes to its own Recorder. So the receiving work
  runs its model, but Core refuses its replies, its other peer sends and its
  Recorder writes. Work started by a message the host sends to a member is
  not limited this way.

- Only in-process deliveries carry the sending work. A delivery over a network
  is bound under the receiving member's own standing grants.

- Under sustained heavy CPU load, attaching a native service can stall
  before all of its members are attached. Each readiness check spends its
  250 ms budget on a currentness check before it waits for the member, so
  while that check alone takes longer than the budget, the member is not
  seen as ready and the members after it are not attached until a later
  check fits within the budget. This behavior is not new in 0.9.11.

## [0.9.10] - 2026-11-05

Meerkat Connect 0.9.10 is part of Meerkat 0.9.10 (Core 0.9.10, Meta 0.9.10
and Connect 0.9.10, released together) and the first Connect release from
this repository: GitHub release `connect-v0.9.10`, a release that is never
the repository's latest. Connect 0.9.0 and 0.9.4 and the Linux component
prereleases 0.9.5 and 0.9.6 were released from `lukacf/meerkat-connect`;
there are no Connect releases numbered 0.9.7 to 0.9.9.

### Breaking

- Connect's paired-host contract no longer names one host product. Every
  option, tool, field and stored name that carried that product's name now
  says `paired-host` or `paired_host`: among them the `--paired-host` and
  `--paired-host-memory-only` options, the `paired_host_*` tools and pairing
  fields, the pairing cookies (`paired_host_pair`, `paired_host_device`), the
  prepared-change digest prefix (`paired-host-change-v1:sha256:`), the device
  credential's OS keyring service id
  (`ai.rkat.meerkat-connect.paired-host-device.v1`) and item label ("Meerkat
  Connect paired host device"), and the Python SDK's live-image extra and
  module (`paired-host-live`, `meerkat_toolkit.frontend.paired_host_live`). A
  host, device or script that uses the earlier names needs the steps in
  Upgrade notes.

### Changed

- Connect builds in the single Cargo workspace of the Meerkat repository.
  Its six crates are members of the root workspace: they inherit its
  `rust-version` (1.97.0; the standalone Connect workspace declared 1.94.0)
  and take Core and Meta at the workspace's exact pins, and the standalone
  `connect/Cargo.toml` and `native-candidate/` workspaces are gone. Build and
  test from the repository root, for example
  `./scripts/repo-cargo build -p meerkat-connect`.

- The bundled discovery catalog (revision `discovery-2026-10-28.1`) no longer
  carries one paired host's device extension recipe, and its Telegram recipe
  is a generic bot frontend that points at the Python SDK's public frontend
  modules instead of one host's extension package. It holds 9 discovery
  recipes; together with the integration library it ships with, the catalog
  holds 110 records.

- A Find whose setup helper submission native admission refuses because an
  authorization change landed under it now rebinds after each settled wait
  within the owner-change bound, instead of once. Every rebind keeps the same
  input and rechecks the source, the admitted helper and its selection. The
  Find answers `retry_safe` (nothing admitted) only when the changes outlast
  that bound; a fresh Find of the same run then replays the helper input.

### Fixed

- Setup: when a setup check answered again for a validation it had already
  accepted, with something that is not a valid proposal (for example a file
  list that names both a declaration and an activation document), the check
  was refused but the selection made from the earlier proposal stayed in
  force. Such an answer now withdraws the earlier proposal, as a changed
  answer already did, so a selection made from it no longer applies.

- The files Connect keeps through Meerkat's file approval store (its
  approval store and `native-decisions.json`) are created owner-only
  (`0600`) on Unix whatever the process umask, so Connect's private-file
  checks no longer refuse a store created under the common 022 or 002
  umask. A store file an earlier version left readable by others becomes
  private on its next commit (Core's `FileApprovalStore` fix in Core
  0.9.10).

- Provider setup and first-target setup read a realm's model targets as
  Meerkat resolves them, so a realm whose GitHub Copilot account is
  configured once, by a `[realm.<realm>.copilot]` section, lists the
  account's routes (`copilot_openai`, `copilot_anthropic` and
  `copilot_gemini`) as configured targets, and first-target setup is refused
  next to the section. For a model whose provider family Meerkat knows
  locally (a catalog model or a `[models.<id>]` entry), the lists of
  existing targets, in the terminal and in the private-pipe setup
  conversation's provider prompt, offer only the targets a session for that
  model runs on, and the chosen target's details show the route that
  session runs on; for a model only the Copilot account lists, see Known
  limitations. Before, such a realm looked unconfigured there, and the lists
  offered each Copilot route for a model of one provider family: choosing
  `copilot_openai` for an Anthropic model ran the session on
  `copilot_anthropic`.

- A Find whose own entry meets an authorization change that another task is
  making no longer fails as `operation_refused` with kind
  `reprepare_required`. The Find entry waits out the concurrent change within
  the attempt's owner-change bound and then enters once, spending its review
  once. A change that outlasts the bound is still refused as
  `reprepare_required`, before anything ran. At review tier R2 such a change
  settles the Find as `review_unsatisfied` (`context_changed`) instead, by
  design: nothing runs under a decision that was not reviewed.

- Setup calls no longer fail at once when they meet an authorization change
  that another task is making: a setup helper's report, a reviewed install,
  `setup_state`, `setup_stop`, a shared setup's entry reservation and a
  setup workflow's call. Each waits for the change within the owner-change
  bound and checks again. A call that holds a reserved entry or a prepared
  review releases it first and starts that step over, checking everything
  afresh. A change that outlasts the bound is still refused as
  `operation_refused` with kind `reprepare_required`. A setup workflow's
  call no longer reports that refusal as access denied.

- A setup call refused that way before any of its work ran now says so:
  the refusal carries `tool_invoked: false`, so the call can be retried
  safely. This also covers a reviewed install that meets such a change just
  before it is sent, which is still refused at once. A refusal after part
  of the call ran still says nothing about whether it ran.

- A reviewed install refused that way at its shared setup step, after its
  review but before anything was sent, can now be retried. The install is
  recorded as failed rather than uncertain, and its checked installation
  stays available, so a fresh install of it asks for its own review. A
  refusal without `tool_invoked: false` still leaves the install uncertain
  and refuses its retry.

- A selected setup task's call (for example a reviewed install's shared
  setup step, a shared setup's check, join or stop, a setup helper's
  report, an account or public-service request, or a software review) no
  longer waits for as long as another task holds an authorization change
  while its task is prepared. The preparation now ends at the owner-change
  bound, including its reads of the setup store that wait behind a write
  held up by that change. If the change is still in progress then, the
  call is refused as `operation_refused` with kind `reprepare_required`
  and `tool_invoked: false`, before any of its work ran, so it can be
  retried; otherwise it answers temporarily unavailable.

- A Find no longer fails as temporarily unavailable (`tool_unavailable`)
  when it reads its setup helper's admission while another original's
  first binding is changing the shared authorization. The read waits out
  that change within the owner-change bound and is made again. With no
  change in progress the refusal still answers at once.

- A Find no longer fails as temporarily unavailable (`tool_unavailable`)
  when its setup helper's admission, grants or source binding meet another
  owner's brief hold on the shared source state, or a change of the shared
  authorization in progress. The checks made before each of those steps,
  and the reads made after them, wait that out within the owner-change
  bound; no step is made twice. A hold that outlasts the bound still
  answers `tool_unavailable`, and nothing the Find already did is made
  again.

- A Find is no longer refused as not allowed by policy (`access_denied`)
  when another original's setup helper changes the shared authorization
  while the Find retains or recovers its own helper's source. That change
  is waited out within the owner-change bound and the helper's grant
  resolved again; a change that outlasts the bound answers
  `tool_unavailable`, and only a real refusal is a denial.

- A Find no longer fails as temporarily unavailable (`tool_unavailable`)
  when its setup helper's source binding is checked and published, or its
  bound source recovered, or its helper observed, during another owner's
  brief hold on the shared source state. The check or the publication
  waits that out within the owner-change bound; the binding is never
  written twice, and a hold that outlasts the bound still answers
  `tool_unavailable`.

- A Find no longer fails as temporarily unavailable (`tool_unavailable`)
  when another owner's brief hold on the shared source state meets its
  setup helper's admission right after its create (or the create's
  replay), its helper's observation right after its read, its grant
  issuance before or after the grant intent is written, its first source
  binding write, its helper's preparation or submission, or a
  contributor's admitted-source read (also in a selected setup task's
  result source). Each step waits that hold out within the owner-change
  bound, and the grant issuance also waits for another writer of the
  source state; nothing the Find already did is made again. A hold that
  outlasts the bound still answers `tool_unavailable`, except at the
  submission's check before it binds again after an authorization change:
  there it ends the Find as `retry_safe` (nothing admitted), as a change
  that outlasts the bound does.

- A Find no longer fails as temporarily unavailable (`tool_unavailable`)
  while another original's Find is writing the shared source state. Its
  setup helper admission waits for that write within the owner-change bound;
  a write that outlasts the bound is still refused as temporarily
  unavailable, with nothing admitted.

- A shared setup helper is no longer refused as unavailable policy while
  another task briefly holds its original's in-memory source state. Native
  reads of that state now wait for such a short hold, within the bound
  Meerkat uses for owner changes, and still refuse at once when the state is
  poisoned, stopped or withdrawn.

- Cancelling an original's operations, a follow-up of a shared setup and a
  setup helper's recovery step no longer fail as unavailable while another
  task briefly holds the original's source state or writes it. They wait for
  that holder, within the same bound, and never while an authorization
  change is in progress; a holder that outlasts the bound is still refused as
  unavailable.

- A setup result delivered back to its original through a retained resume no
  longer stays pending when another task briefly holds the original's source
  state at that moment. The resume waits for that holder within the same
  bound.

- A shared setup check whose call meets an authorization change in progress
  right after the check ran now waits for the change and checks again,
  instead of being refused. Only the authorization check repeats; the check,
  its join and its release run once. A change that outlasts the bound is
  still refused as `operation_refused` with kind `reprepare_required`, and
  the refusal does not say whether the check ran (`tool_invoked` stays
  unknown).

- A service task check that meets an authorization change still in progress
  now waits for the change and checks again, instead of refusing the call as
  access denied. Only the check repeats; the task is prepared once. A change
  that outlasts the bound is refused as `operation_refused` with kind
  `reprepare_required`: the call needs a fresh, current authorization. The
  refusal does not say whether the call's work already ran (`tool_invoked`
  stays unknown), so a retry follows the caller's own operation, idempotency
  and settlement rules, never a blind replay of the whole call. A real denial
  is still refused at once.

### Upgrade notes

- Build Connect with Rust 1.97.0 or newer, from the repository root. An
  application that embeds Connect's crates pins Core and Meta at `=0.9.10`,
  the versions Connect 0.9.10 is built with.

- Connect's SDKs are release assets, not registry packages: the Python SDK
  `meerkat-toolkit` 0.9.10, whose `native-host` extra requires
  `meerkat-meta==0.9.10`, and the TypeScript package `@rkat/toolkit` 0.9.10,
  whose development and optional peer dependencies are `@rkat/sdk` 0.9.10
  and `@rkat/meta-sdk` 0.9.10. Install them from the `connect-v0.9.10`
  release.

- Move paired hosts, devices and scripts to the new paired-host names: pair
  each device again (its stored credential sits under the earlier keyring
  service id, and the earlier pairing cookies are not read), prepare again
  any change prepared before the upgrade (its digest prefix differs), install
  the `paired-host-live` extra in place of the earlier one, and update host
  and agent configuration that names the earlier options, tools or fields.

- Going back to a Connect built on Core 0.9.8 or older (Connect 0.9.0 to
  0.9.6) can be refused. Connect 0.9.10, on Core 0.9.10, can write sessions
  at session envelope 5 and mob journals at mob event schema 10, which Core
  0.9.8 and older refuse (see Core's and Meta's Upgrade notes). Before such a
  rollback, run
  `rkat storage doctor` and handle the sessions and mobs it lists under
  `operator-instruction-envelope` and `operator-instruction-mob-events` as
  Core's CHANGELOG describes.

### Known limitations

- For a GitHub Copilot model that only the account lists (absent from
  Meerkat's model catalog and from `[models.<id>]` configuration), the lists
  of existing targets in the terminal and in the private-pipe setup
  conversation still offer every Copilot route of the account: setup makes
  no provider or account-model request, so it cannot tell the model's
  family. When the session starts, it runs on the account's route for the
  protocol the account's model list gives the model, on the same account,
  which can differ from the route chosen in setup.

- Under contention, a first submission, a setup helper's or an original's,
  can be refused while its input is bound for native admission: when it
  meets another submission still in flight in the same namespace, or when a
  setup helper's wait budget runs out. The refusal is retryable and nothing
  runs; a retry after the other submission settles succeeds.

- A Find whose contributing original has an input that is neither admitted
  nor awaiting admission (for example one whose admission failed or that
  was withdrawn) can be refused as not allowed by policy (`access_denied`)
  at its work step, although no policy refused it. This is not fixed in
  this release.

- Under contention, binding an original's or a setup helper's input for
  native admission can wait longer than 2 s for the source's shared state,
  for another write to the same source, or for a recovery round.

- A send refused at its entry checks can leave an internal pending attempt
  until the next send of the same input or a restart; nothing is admitted
  without passing the checks again.
