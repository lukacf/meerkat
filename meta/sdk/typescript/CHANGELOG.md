# Changelog: @rkat/meta-sdk (TypeScript SDK)

## Unreleased

## 0.9.44

### Upgrade

- Use the 0.9.44 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.43

### Upgrade

- Use the 0.9.43 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.42

### Upgrade

- Use the 0.9.42 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.41

### Upgrade

- Use the 0.9.41 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.40

### Upgrade

- Use the 0.9.40 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.39

### Upgrade

- Use the 0.9.39 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.38

### Upgrade

- Use the 0.9.38 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.37

### Upgrade

- Use the 0.9.37 SDK with the matching Meta gateway. The client API is unchanged.

## 0.9.36

### Upgrade

- Use this SDK with the 0.9.36 gateway to pick up the GPT Live playback
  recovery fix. The client API is unchanged.

## 0.9.35

### Upgrade

- Pair this SDK with the 0.9.35 gateway. To keep using a specific
  Anthropic model, supply its ID explicitly. The gateway now selects
  `claude-opus-5-6` when only the provider is specified.

## 0.9.34

### Added

- With a matching 0.9.34 stdio gateway, `runtime.identities` offers
  `instructionOriginReserve`, `instructionOriginComplete` and
  `instructionOriginVerify`. The writing host supplies a private
  archive callback for each call. Existing edits stay unattributed.
- Reserve submits the change. If `pending` is `null`, check the operation
  and archive before considering another save. Complete only after the
  instruction takes effect. Verify checks access for one named reader
  and returns no message text.

### Upgrade

- Existing 0.9.33 clients can keep using ordinary instruction edits.
  To opt in, obtain consent to replace the instruction with one whole
  message, including forks (`includeForks: true`). Save the request ID
  before submitting. After a timeout, compare the archive with
  `await runtime.identities.operation({ requestId })`
  before retrying.

## 0.9.33

### Upgrade

- Pair `@rkat/meta-sdk` with the 0.9.33 gateway. Existing 0.9.32 TypeScript
  clients need no source changes. The optional instruction source
  checks run in the Rust host and require a host-managed archive.

## 0.9.32

### Upgrade

- Pair `@rkat/meta-sdk` with the 0.9.32 gateway. Moving from 0.9.31
  requires no TypeScript SDK API changes.
- To reconnect a stored worker after a restart, save `currentSessionId`
  from `await handle.memberStatus(name)` before retirement. With the same
  mob and persistent state, check that the worker is absent, then call
  `await handle.attachSession(role, name, savedSessionId)`. Pass the
  original profile first.

## 0.9.31

### Upgrade

- Pair `@rkat/meta-sdk` with the 0.9.31 gateway. No SDK API changes
  are required when moving from 0.9.30.
- If upgrading from an earlier version, check hosted GPT Live calls.
  With an execution identity, `liveOpenTyped` defaults to WebRTC
  and rejects other transports. See the 0.9.30 upgrade guide.

## 0.9.30

### Upgrade

- With a 0.9.30 gateway, closing the last blocker can make another item
  ready without changing its revision. Use `await mob.workgraphReady()`
  to check what is ready to claim. On hosts using the optional attention
  ledger, a qualifying close can prompt a new paid turn on an existing
  `pursue` binding. Check for work already underway before resubmitting.
- Back up the store before upgrading an opted-in host. Once it records
  dependency progress on a pursuit, a 0.9.29 gateway cannot resume that
  binding. Restore the pre-upgrade state, declare the restore and reconcile
  the ledger with the host stopped. Keep the separate continuity witness
  current.
- When constructing an `AgentToolsPage`, include `sessionId`. Each
  `AgentToolEntry` now requires `active` and `usable`. Use `null` for
  missing observations. Check the session and the individual tool
  after a change. A running agent can still have its previous tools.

## 0.9.29

### Added

- Set `webrtcCamera: true` on `builder.consoleVoice` or `builder.openaiLive`
  to select GPT Live 1.2 for WebRTC. Voice defaults to 1.1. Console asks
  the caller to choose a camera or screen. Applications with their own
  peer control capture and consent.
- In `ConsoleVoiceGatewayConfig`, set `instantConnect: "automatic"` to
  prepare transport without a webhook. `true` selects signed webhook startup.
  The independent `externalLiveSessionInstructions` option lets
  a trusted application use Console's registration with its own guidance.
  Live handles can identify the previous owner in `superseded`.
- In `OpenAiLiveStdioConfig`, choose
  `playbackPolicy: "provider_managed_unmeasured"` for a speaker without
  exact playback receipts. The default remains `caller_confirmed_snapshots`.

### Breaking

- `AgentMemoryRecordUsage` is now a union. When `usage.status` is
  `"unreadable"` or `"unmeasured"`, `injectedCount`, `explicitRecallCount`
  and `judgedUsefulCount` are `null`. Narrow with
  `usage.status === undefined` before doing arithmetic. Zero remains a
  measured value. `turnInjections` remains available independently.

### Fixed

- When the gateway manages schedules, retries of an archive, unarchive
  or removal report the latest applicable attempt in `schedules`.
  Compare `operationId`, `state` and `specDigest` across attempts.
  A removal count covers only that pass.

## 0.9.28

### Added

- Use `MobHandle.workgraphUnblock` to reopen a manually blocked item
  at its expected revision. Check `workgraphReady` before claiming it.
  Dependencies and time limits still apply.

### Upgrade

- **Stop all WorkGraph writers and back up the whole store before upgrading.**
  Upgrade readers and writers together before resuming work. A 0.9.27 reader
  can show an earlier order as current after the same worker reclaims an item.
  A 0.9.27 writer can erase the new claim revision, leaving that order
  apparently current even after returning to 0.9.28. To roll back, stop
  writers, restore the matching pre-upgrade backup and reconcile later work.

## 0.9.27

### Added

- Use `files(bearerToken)` on the launch mob with an HTTP gateway
  to transfer a file, read a range or share a specific revision. Pin a
  revision on a work order to keep its inputs stable across retries.

### Breaking

- Upgrade all participants before sending a work order with file
  references. Version 0.9.26 cannot read orders containing `terms.files`
  or list a page containing one of these orders.
- Read delivery `status` and `attempts` in place of `delivered`.
  Check an `unconfirmed` result with the adapter before retrying.
  Results from older gateways without explicit receipts are unconfirmed.

## 0.9.26

### Changed

- With a Meta 0.9.26 gateway, the existing `Meta.builder().consoleMcp()`
  option serves the expanded Console MCP tools. In **MCP access**, choose
  permissions and a lifetime for each named personal token. A client with
  **Decide approvals** can act on your behalf within your Console access.
  Existing credentials keep their original tools.

## 0.9.25

### Added

- Use `AgentSpec.presentationGroup` or `AgentSet.presentationGroup` to group
  agents in the Console without changing labels. Read the value on
  `AgentSummary`, `AgentRecord` and `ConsoleIdentityRecord`, or clear it with
  `clearPresentationGroup: true`. The legacy `displayGroup` helper still
  writes the `group` label.

## 0.9.24

### Added

- `AgentSpec.model` requests an override when planning or creating an agent.
  Omit it to inherit the profile's model. See `DirectoryProfile.modelChoices`
  for available IDs and `AgentRecord.modelOverride` for the saved choice.
- The identity directory exposes `DirectoryProfile.cause` on a denial
  and `AgentDirectoryPage.requester` for the caller's role in the policy.
- Call `Meta.builder().consoleMcp()` to serve Console operations over
  Streamable HTTP. Check the gateway's capabilities with `supportsConsoleMcp`
  and use `runtime.consoleMcpUrl` to get the endpoint. Signed-in
  operators can create personal MCP tokens in the Console.

### Changed

- A rule that allows creation under a particular name can make the
  profile selectable. The gateway still checks the submitted name.

## 0.9.23

### Added

- `DecisionPresentation`: what a host showed of a durable decision, as a
  typed value built from a camelCase `DecisionPresentationOptions` (with the
  types `DecisionAudience`, `DecisionApproverAudience`,
  `DecisionReviewerAudience`, `DecisionCanonicalPart` and
  `DecisionPresentationLink`). `MobHandle.decisionsPresent` and
  `DecisionAttestation.presentation` take it beside the record they took
  before; `toDict()` gives the request object in the gateway's snake_case
  names.
  - `DecisionPresentation.fromRendering(rendering, { audience, channelRef,
    messageRef, atMs, link })` builds the presentation of a rendering that
    was shown whole from the answer of `decisionsRendering` (its second
    argument is a `DecisionRenderingShown`). The answer's `subject_digest`,
    `max_part_bytes` and `parts` are carried over as they are, and none of
    the three is taken beside the answer. It adds nothing: an answer that
    holds no part builds a presentation that shows none.
  - The value is checked when it is built, before anything is sent, and
    cannot be changed afterwards. Each fault is a `TypeError` whose message
    begins with the member at fault: a member that is missing, unknown or
    of the wrong type, an integer outside the range the request carries, a
    digest that is not `sha256:` and 64 lowercase hex digits, an empty
    `approverId`, `reviewer`, `channelRef`, `messageRef` or link
    `reference`, and a `maxPartBytes` of `0`.
  - `atMs` stops at `Number.MAX_SAFE_INTEGER` (2^53 - 1): a later time
    cannot be given as a number. That is the bound of a JavaScript number,
    not a rule of the gateway.
  - The gateway decides the rest, as before, and answers with an `RpcError`:
    the length and the characters of a text, the form of a reviewer's
    principal key, and whether the presentation counts for the held decision
    (`data.decision_refusal.kind`).
  - A record is sent as it is, with none of these checks. The calls take
    the typed path for an instance of `DecisionPresentation` only: a
    camelCase object that was not passed through its constructor is a
    record, and the gateway refuses its members.
- `eventLog.memory()` takes `maxEvents`, `maxBytes` and `unbounded`: how
  much the gateway's in-memory event log keeps. The log keeps its newest
  events within both limits; a limit left out has the gateway's default,
  and `unbounded: true` keeps every event and cannot be combined with a
  limit. The options type is exported as `eventLog.MemoryEventLogOptions`,
  and the raw form `eventLog({ storage: "memory", max_events: ... })`
  sends the keys too.
  - The typed declaration sends only what was named: `unbounded: false` sends
    nothing, as leaving it out does.
  - A limit that is not a positive safe integer, an `unbounded` that is not a
    boolean, and `unbounded: true` beside a limit throw when the typed
    declaration is made.
  - The raw form sends its keys as they are written, and the SDK checks none
    of them: `unbounded: false` is sent there, and names the key.
  - A gateway reads the three keys when it lists the `event_log_retention`
    feature capability (`EVENT_LOG_RETENTION`, `supportsEventLogRetention`).
    An earlier gateway ignores them and keeps every event, so a start that
    names one of them against a gateway without the capability rejects
    with `CapabilityUnavailableError` (`data.capability` is
    `"event_log_retention"`, `method` `"meta/init"`) once `meta/init` has
    settled, and the gateway is stopped. A declaration that names none of
    them asks the gateway nothing.
- `queryEvents` throws the gateway's refusal of a cursor (`-32063`) typed:
  `EventLogHistoryTrimmedError` when a row the query could have selected
  was dropped after its `afterSeq`, and `EventLogCursorAheadError` when
  `afterSeq` is past the newest row. Both are an
  `EventLogCursorRefusedError`, an `RpcError`, with `afterSeq`,
  `earliestRetainedSeq`, `latestSeq` and `resumeAfterSeq`, the cursor the
  gateway names to read on with (one below the oldest row kept;
  `undefined` while the log holds no row: send no `afterSeq`). Test with
  `isEventLogCursorRefusedError` and pass `resumeAfterSeq` as the next
  query's `afterSeq`: one branch handles both. A refusal of a kind this SDK
  does not list stays the plain `RpcError`. The guards
  `isEventLogCursorRefusedError`,
  `isEventLogHistoryTrimmedError` and `isEventLogCursorAheadError`, and
  `EVENT_LOG_CURSOR_REFUSED_CODE`, `EVENT_LOG_HISTORY_TRIMMED_KIND` and
  `EVENT_LOG_CURSOR_AHEAD_KIND`, are exported with the three classes.
- `queryEvents` takes a second argument, `QueryEventsOptions`. With
  `{ requireComplete: true }` a query with no `afterSeq` rejects with
  `EventLogHistoryTrimmedError` (`afterSeq` 0) when rows of its selection
  were dropped, where it is otherwise answered the rows the log holds.
  `require_complete` is sent only when it is `true`; a gateway that does
  not know it ignores it. A value that is not a boolean throws a
  `TypeError` and sends nothing.
- See the Meta changelog for what changes for a reader of a gateway's
  event log on an upgrade.
- `MetaBuilder.sessionIdentityConfigRoot(path)`: the root of the members'
  comms key pairs, sent as `runtime_options.session_identity_config_root`.
  With it the gateway keeps each member session's key pair under
  `<path>/.rkat/session_comms_identity` and looks nowhere else; without it
  they stay under the per-user default of the account that runs the gateway,
  as before. The gateway already takes the option, and the Rust builder sets
  it; the TypeScript builder had no setter, so a host could send the key
  only from a hand-built `meta/init` payload. A host that keeps its state
  directory on storage that moves between machines can now keep the key pairs
  with it: a restored member's comms endpoint must match the one its state
  recorded, and a start that does not find the key pairs brings every restored
  member up broken. Turning it on, or changing it, for members whose key pairs
  are elsewhere brings each of them up broken at the next start: copy their
  per-session directories into `<path>/.rkat/session_comms_identity` first. An
  empty path throws. The Python builder has the same method,
  `session_identity_config_root(path)`.
- `AgentSpec.displayGroup` and `AgentSet.displayGroup`: an agent's display
  group, the section the Console lists it in, named by a member of its own
  on a create and on an update. `AgentSet.clearDisplayGroup` takes it off,
  and `AgentRecord.displayGroup` reads it back, absent where the agent has
  none. `displayGroup` writes the label `group`: a host whose access rules
  select agents by that label reads a display group as an access attribute
  too. Apart from that it is display only, and a `console_group` that the
  host's declaration gives an agent wins in the Console. No request member
  is new: the gateway is sent the label, as before.
  - The value is trimmed at its ends (space, tab, line feed, carriage
    return, vertical tab, form feed) and checked before anything is sent: a
    value that is not a text, that is empty then, or that holds a control
    character throws a `TypeError`.
  - The member beside a `labels.group` that names another group throws a
    `TypeError`, as do a set together with a clear, and a set or a clear
    that `labels` or `labelsRemove` contradicts. The same group named twice
    is fine.
  - `labels: { group: ... }` is sent as it is given, with none of these
    checks: the raw label still takes an empty value, and the Console reads
    a `group` that is empty after trimming as no display group, as
    `AgentRecord.displayGroup` does.
  - `DISPLAY_GROUP_LABEL` is the label's name. The Python SDK has the same
    members, `display_group` and `clear_display_group`, with the same rule.
- `rt.listIdentities()`: the roster as the Console lists it
  (`meta/console/list_identities`), one `ConsoleIdentityRecord` per member.
  Each record names the member's current session (`sessionId`), which makes
  the listing the identity to session map. Beside it a record holds
  `identity`, `displayName`, `memberId`, `runtimeKey`, `runtimeMemberId`,
  `visibility`, `addressable`, `health`, `topologyPeers` and `labels`. The
  Python SDK has the call as `list_identities()`; the TypeScript SDK had
  none.
  - The gateway serves the listing on its Console HTTP route alone, and the
    call carries no token. So only a Console the host opened
    (`consoleAuthRequired(false)`) answers it. A Console that requires a
    signed-in caller, which is the default, refuses it, and the call rejects
    with the gateway's error: an `RpcError` (`-32600`, data `kind`
    `unauthenticated`).
  - Before the gateway is started the call rejects with `NotConnectedError`.
    An answer that is no JSON-RPC answer is a `TransportError`, as is a
    route that cannot be reached. A record that names no identity is a
    `ContractMismatchError`.
  - `labels` are display data: under `role` the Console lists the member's
    role in its mob, whatever label named `role` the member carries.
  - The listing is a read model. For a moment after a create an answer can
    predate the agent, or hold only its member's record, without its
    `memberId`; a caller that lists right after a create reads again.
  - The listing is the host's whichever mob is named: the call is on the
    runtime, not on a `MobHandle`.
  - `ConsoleIdentityRecord` and `parseConsoleIdentityRecord` are exported.
- `HostToolCall.dedupeKey`: the dedupe key of a host tool call, on the
  handler's third argument. It is a `ToolCallDedupeKey` (`runId`, `round`,
  `callId`, `callDigest`; on the wire `run_id`, `round`, `call_id`,
  `call_digest`). A run that is resumed after a restart sends a call again
  under the same key; a tool whose effect must not happen twice deduplicates
  on all four members. The member is optional, so an object a host built to
  the interface as it was still type-checks. A call has no `dedupeKey` when
  it was made outside a run's tool round, under a gateway that sends no key,
  and where the key that arrived is not complete: the key never fails a
  call. `ToolCallDedupeKey` and `parseToolCallDedupeKey`, which reads the
  `dedupe_key` object of a `callback/call_tool` request, are exported. A
  handler that takes fewer arguments is called as before.
- Typed model-fallback events: `ModelFallbackSkippedEvent`,
  `ModelFallbackStagedEvent`, `ModelFallbackCommittedEvent` and
  `ModelFallbackTargetFailedEvent` (any of them: `ModelFallbackEvent`) are
  members of the event union, with the guards `isModelFallbackSkipped`,
  `isModelFallbackStaged`, `isModelFallbackCommitted`,
  `isModelFallbackTargetFailed` and `isModelFallbackEvent`, the types
  `ModelFallbackModel`, `ModelFallbackRetry` and `ModelFallbackSkipReason`,
  and the list `MODEL_FALLBACK_SKIP_REASONS`. A skipped event names the
  target and the reason in `data.target`. The SDK delivers the same object
  as before, an unknown event with the wire payload in `data`, so code that
  reads `data` itself is unchanged; a guard answers `false` for a payload
  it cannot type.
- `MobHandle.spawnProfileMember(profile, meerkatId, options?)`: the typed
  call for the member form of `meta/spawn_member`, which spawns a member
  from a profile of the mob's definition that no roster row declares.
  `options` is a `ProfileMemberSpawnOptions` (`initialMessage`,
  `kickoffNotices`); the call answers a `ProfileMemberSpawnResult`
  (`accepted`, and `meerkatId`, the member the gateway seated).
  - `kickoffNotices` is `"wired_peers"` or `"off"` (the type
    `KickoffNotices`; `KICKOFF_NOTICES` holds the two): whether the phases
    of the member's kickoff are told to its wired peers. Left out, the spawn
    states nothing and the peers are told. With `"off"` they are told
    nothing, and nothing else changes: the first message is recorded and run
    as before. A value outside the two throws a `TypeError` before anything
    is sent. A gateway of 0.9.22 or earlier does not read the option: the
    request is served and the notices are sent.
  - The option is per spawn and exists on this method only. A long-term
    agent's kickoff notices are sent as before, and so are those of a member
    `ensureMember()` spawns.
- `RichMemberSnapshot.kickoff`: the member's kickoff state as the gateway
  answers it in `meta/member_status` (`phase`, `error` when the kickoff
  failed, `updated_at`), or `null` for a member that has no kickoff. The
  typed snapshot left it out before; the member is optional in the type, and
  `memberStatus()` always sets it. It is where a host that turned a member's
  kickoff notices off reads the kickoff's outcome.
- `MetaBuilder.onInitProgress(handler)`, with the types `InitProgress` and
  `InitProgressHandler`: a host observes the gateway's startup phases while
  `connect()` waits. The handler is called once for each
  `meta/init_progress` phase the gateway names (`storage`,
  `owner_publication`, `prepare`, `roster`, `register_owners`, `activate`,
  `restore`, `schedules`, `serve`, and `cleanup` before a failed settlement)
  with an `InitProgress` holding `initId` and `phase` as the gateway sent
  them. Calls come in the gateway's order, all before `connect()` resolves
  or rejects.
  - The handler only observes. Its return value is ignored, and what it
    throws, or a promise it returns that rejects, is reported with
    `console.warn` and dropped. The gateway asks for no answer to a progress
    line, so it never waits for the handler itself.
  - Keep it short: a handler that blocks holds up the process's event loop.
    That loop also runs the provider callbacks the gateway makes during
    startup, so one that arrives meanwhile starts only when the handler
    returns, while the gateway's bound on it keeps running. It also notices
    `initDeadline`: a deadline that passes meanwhile is noticed when the
    handler returns, and an init that has settled by then is reported as it
    settled, not as `InitOutcomeUnknownError`.
  - If the wait ends with `InitOutcomeUnknownError`, the error's `lastPhase`
    is the last phase the handler was given.
  - `null` removes it. A config written by hand takes the same value as the
    optional `initProgressHandler`, and `connect()` refuses a value that is
    no function before it starts a gateway.
  - An older gateway that answers `meta/init` once sends no phases, so the
    handler is never called.
- `MetaBuilder.consoleAllowedOrigins(origins)`: the origins of other
  gateways' console pages that this gateway's console answers, sent as
  `runtime_options.console_allowed_origins`. The strings are passed on as
  given and the gateway refuses the launch for a value outside the form
  (at most 32 `http` or `https` origins with no path); a value that is not
  an array, or an entry that is not a non-empty string, throws. Without the
  call, or with an empty list, nothing is sent. Listing an origin lets that
  origin's pages act at this gateway as whoever is signed in here, within
  its rules, and only while access control is on. A gateway older than the
  option refuses the launch as an unsupported runtime option.
  `MetaBuilderConfig.consoleAllowedOrigins` is a new optional member.
- `StatusResult.retryingMembers`, with `RetryingMember` (`memberId`, `kind`):
  the members whose last wake ended for a cause that clears on its own and
  that have not come up since, as `meta/status` names them. Such a member is
  not broken; it serves nothing until a wake of it ends live. The member is
  absent when the gateway names none, and for a gateway that predates the
  field. `kind` is the kind of the failure, never its text
  (`resume_gate_unavailable`, `wake_timed_out`, `build_preparation_refused`;
  `hosting_claim_held` is reserved), and a later gateway may name another
  kind. `StatusResult.retryingMembersError`, optional, is the gateway's text
  when it could not list them: an error text beside an absent list means the
  list is unknown, not empty. The Python SDK has the same two members as
  `retrying_members` and `retrying_members_error`.

### Changed

- `DecisionAttestation.presentation` is typed
  `DecisionPresentation | Record<string, unknown>`. Passing a record is
  unchanged, and nothing changes at run time. Code that reads `presentation`
  back from an attestation it built narrows it first, for example with
  `presentation instanceof DecisionPresentation`: under `strict` the
  compiler refuses the read of a record member without that.

### Fixed

- `workOrderMember(name)`, and an offer whose acceptor is a member's name,
  reach a member whose name is no member id. A member id starts with an
  ASCII letter or `_` and holds ASCII letters, digits, `-` and `_`; a member
  whose name has another shape (a colon, a dot or a non-ASCII letter in it,
  or a digit first) is seated under the id the mob's name rule gives the
  name (`team:alice` under `mk--team_calice`). A 0.9.21 or 0.9.22 gateway
  lowered the name into the member's key as it was written, so an offer by
  the name was answered `authority_not_live` and only the member id was
  admitted. The gateway now reads the name by that rule: the offer is
  admitted, and the member finds the order pending and can accept it. The
  member id is admitted as before, and a name that begins with `mk--` is
  read as a member id. The change is the gateway's; the SDK sends what it
  sent.
- `initDeadline(ms)` no longer fails an init that the gateway settled while
  the process's event loop was busy. The deadline is noticed on that loop.
  Held by blocking work in an I/O callback or what follows one, the loop
  noticed it late, after the settlement line had arrived, and `connect()`
  still rejected with `InitOutcomeUnknownError` and asked the gateway to shut
  down. A settlement that is waiting to be read when the deadline is noticed
  is now reported as it settled, `ready` or `failed`, also when an
  `onInitProgress` handler holds the loop. Work that held the thread from a
  timer callback did not show the old behaviour.

## 0.9.22

### Added

- `RunCompletedEvent` and `TurnCompletedEvent` gain an optional `usage`
  member. On `run_completed` it is the session's total to date, not this
  run's share: a `CumulativeUsage` (`inputTokens`, `outputTokens` and the
  optional `cacheCreationTokens`, `cacheReadTokens` and `reasoningTokens`).
  On `turn_completed` it is that model call's counters: a `TurnUsage`,
  which has the same counters and `accounting`, a `ProviderTokenAccounting`
  (`provider`, `model`, `presentedTokens`, `convention`, `aggregation`).
  The three types are exported.
  - The two usage types are named as on the wire. A `CumulativeUsage` has
    no `accounting`.
  - `usage` is absent when the event carried none, and an optional counter
    is absent when it was not reported: neither is a zero.
  - A supplied usage that does not fit is left out, with one
    `console.warn` for that event; the event keeps its other members. A
    counter above `Number.MAX_SAFE_INTEGER` does not fit: `JSON.parse` has
    already rounded it. The SDK computes nothing.
  - See the Meta changelog for what to add up and what not to.
- `agentMemory({ distiller: {...}, steward: {...} })` takes `guidance` in
  both blocks: a deployment's text, at most 4096 bytes of UTF-8, on what
  belongs in agent memory and what belongs in another system. The builder
  sends the value as written; the gateway checks it at init and refuses a
  text that is longer, empty, no string or holds a marker of its own
  section. See the Meta changelog.
- A review-by time on an agent's memory records: the time after which a
  record is due for a second look. `rememberAgentMemory` takes
  `reviewByMs` (milliseconds since the Unix epoch). `updateAgentMemory`
  takes `reviewByMs` too: a number sets or moves the time, `null` clears
  it, and an update that leaves the member out keeps the time as it is.
  `AgentMemoryRecord` and `AgentMemoryRecordMeta` carry `reviewByMs` where
  the record holds a time, so a recall and a manifest show it, and
  `AgentMemoryUpdateResult` carries it after an update that named one
  (`null` once cleared). The record is written first and its time second:
  where the time could not be stored the write stands, and
  `reviewByNotStored` on `AgentMemoryRecord` and `AgentMemoryUpdateResult`
  says why, with `reviewByNotStoredKind` as its token (`held`,
  `storage_of_a_later_version`, `not_supported`, `refused` or `failed`; a
  token of a newer gateway is kept as it is). A gateway that keeps no
  review-by times ignores the member, and its answer names none of them.
- `handle.listAgentMemoryVerdicts(identity, { realm?, cursor?, limit? })`
  reads the records of an identity that an open usage-audit verdict of the
  memory steward stands against (`meta/agent_memory/verdicts`). It resolves
  an `AgentMemoryVerdictsPage`: `records`, each an
  `AgentMemoryRecordUnderVerdict` (the record whole, its
  `AgentMemoryRecordUsage` and its open `AgentMemoryVerdict`s), and
  `nextCursor`, to pass back as `cursor`. A verdict's `rationale` is
  model-written text over transcripts that can hold untrusted content.
- `handle.keepAgentMemory(identity, recordId, { reason, resolver?, realm? })`
  answers that a record is kept (`meta/agent_memory/keep`), recorded as the
  application's or, with `resolver: "member"`, as the identity's. It
  resolves an `AgentMemoryKeepResult`: `recordId`, `memoryId`, `kept`,
  `settled` and `notApplied`.
  - A keep recorded as the identity's is not applied while what that
    identity writes is held for review: `kept` is `false`, nothing is
    settled and `notApplied` is an `AgentMemoryKeepNotApplied` (`kind`,
    `reason`). The application's keep is always applied.
  - `kind` is `"writes_held"`. The kinds may grow: a `kind` this SDK does
    not know is kept as it came, and its keep was not applied either.
  - An answer that says both `kept` and `notApplied` is refused.
  - The six types are exported, with `ListAgentMemoryVerdictsOptions` and
    `KeepAgentMemoryOptions`.
- The time limit of a host tool call is readable and its cut is typed.
  `MetaRuntime.hostToolCallTimeLimitMs` is the limit the gateway advertised
  (120000 with the stock gateway; `null` from a gateway that advertises
  none). A tool handler's optional third argument is a `HostToolCall`:
  `tool`, `timeLimitMs` (what the call had left when the gateway sent it)
  and `signal`. When the gateway tells the host that it stopped waiting for
  a call (`callback/call_tool/cut`), the SDK aborts `call.signal` with a
  `HostToolCallCutError` (`reason`, `limitMs`, `tool`) and writes no answer,
  not even a late one. The SDK's own 125-second wait for a handler stays as
  the backstop under a gateway that tells of no cut, and aborts the signal
  with the reason `host_completion_deadline`. `HostToolCallCutError`,
  `HOST_TOOL_CALL_CUT_REASONS`, `parseHostToolCallCut` and the types
  `HostToolCall` and `HostToolCallCut` are exported. Every tool handler is
  now called with that third positional argument: a JavaScript handler that
  declares an optional third parameter of its own receives the call there,
  and TypeScript reports the mismatch at compile time.

- `identities.launchPreview()` reads what the next start of the mob would
  do with each agent of the launch's roster, without starting anything
  (`meta/identity/launch_preview`). It resolves a `LaunchPreview`:
  `identities`, one `LaunchPreviewAgent` per agent in name order (`name`,
  `change`, `role`, `session`), and `revision`, the revision of the mob's
  stored definition (`null` for a Console caller that is no administrator
  of the access configuration, and for a mob whose store holds no
  definition). A `LaunchChange` carries `kind` (`create`, `keep`,
  `change_role`, `refused` or `unknown`), `reason` and `detail`, a sentence
  a person can read; a `LaunchRole` carries `stored` and `requested`; a
  `LaunchSession` carries `state` (`resumable`, `fresh`, `unrestorable` or
  `unknown_until_launch`), `reason` and `detail`. The four vocabularies are
  closed and checked against the gateway's own: `LAUNCH_CHANGE_KINDS`,
  `LAUNCH_CHANGE_REASONS`, `LAUNCH_SESSION_STATES` and
  `LAUNCH_SESSION_REASONS`, with the types `LaunchChangeKind`,
  `LaunchChangeReason`, `LaunchSessionState` and `LaunchSessionReason`. The
  preview promises nothing about a later start, and it names the listed
  agents only: a stored agent the roster no longer lists is not in it. The
  call takes no roster. A candidate launch answers it too; it wakes no
  agent and writes nothing.
- `MobHandle.hosts()`, `MobHandle.bindHost(descriptor)` and
  `MobHandle.revokeHost(hostId)` list, bind and revoke the member hosts
  (`rkat mob host`) of a running mob (`meta/mob_hosts/list`,
  `meta/mob_hosts/bind` and `meta/mob_hosts/revoke`), on the handle of the
  launch's mob and on the handle of a named mob. The mob is not recreated
  and its agents keep their sessions. They need a gateway that serves the
  three methods.
  - `hosts()` resolves a `MobHostStatus` for each host a bind was started
    for: `hostId`, `bindPhase` (`"bound"` or `"requested"`), `bound`,
    `materializedMemberCount`, and for a bound host `endpoint`,
    `authorityEpoch`, `capabilities` (a `MobHostCapabilities`) and what the
    mob observed of it (`controlReachability`, `lastSeenMs`,
    `freshnessReason`).
  - `bindHost` takes the object of the binding descriptor file the member
    host wrote and resolves a `MobBindHostResult` (`hostId`, `capabilities`,
    `authorityEpoch`); `hostId` is the `placement` of an agent to be placed
    on the host. `revokeHost` resolves a `MobRevokeHostResult` (`hostId`,
    `releasedMembers`).
  - The descriptor holds the host's one-time bootstrap token. It is sent
    once, in the bind request, and nothing of it is kept or quoted: no
    property, no cache, no log line, no error.
  - What the mob answers rejects with the `RpcError` the gateway answered,
    with the mob's code, data and message: `-32026` with the host named
    when the request made no connection to the host's address, `-32602`
    when the host rejected the bind, `-32028` when the host has since ended
    the binding the mob's entry names. The mob keeps running after each. A
    candidate launch's refusal of a bind or a revoke rejects with
    `AnnouncementRefusedError` (`candidate_launch`).
  - `MobHostOutcomeUncertainError` (an `RpcError`, `-32602` with data
    `kind` `MOB_HOST_OUTCOME_UNCERTAIN_KIND`) is thrown when the host's
    address took a bind or a revoke and no usable answer came: the outcome
    is not known, and the mob's actor has stopped until the gateway is
    started again. It has `command`, `hostId` and `actorStopped`.
  - The transport waits at least 90 seconds for the answer of a bind and
    150 for that of a revoke. `PersistentTransport.requestTimeoutMs` reads
    the transport's own request timeout.
  - The types `MobHostBindPhase`, `MobHostCapabilities`, `MobHostStatus`,
    `MobBindHostResult` and `MobRevokeHostResult` and their parsers
    (`parseMobHosts`, `parseMobHostStatus`, `parseMobHostCapabilities`,
    `parseMobBindHostResult`, `parseMobRevokeHostResult`) are exported.
- `DecisionFieldInvalidError`: `gatingAnswer()`, `gatingDismiss()` and
  `gatingAcknowledge()` reject with it when the gateway refuses a request
  for an open question set or alert that is at fault in one field
  (`-32602` with data `kind` `decision_field_invalid`). `field` names the
  field (`DecisionFieldName`, one of `DECISION_FIELD_NAMES`), `questionId`
  the question an `answer` belongs to (`null` for every other field), and
  `reason` the rule the field breaks (`DecisionFieldReason`, one of
  `DECISION_FIELD_REASONS`); `refusal` holds the three, and
  `parseDecisionFieldRefusal(data)` reads them from an error's data.
  Nothing was decided or recorded: correct the field and call again with
  the same `pendingId`. It is an `RpcError` with the same code and message,
  so code that catches `RpcError` is unaffected. Both vocabularies are
  closed and the error is raised only for a field and a rule of them: a
  gateway that names another, and a gateway that does not name fields yet,
  reject with the plain `RpcError` with the gateway's `data` kept. A set or
  an alert that is no longer open names no field and rejects as before.

### Changed

- A stage of `agentMemory` (`distiller`, `steward`, `hygienist`) that is
  given `maxOutputTokens` and `max_output_tokens` with different values is
  refused (`agentMemory <stage> got maxOutputTokens and max_output_tokens
  with different values`). For the steward and the hygienist such a call
  passed until now, and `maxOutputTokens` won without a word; the
  distiller's ceiling was refused under either spelling (see Fixed). The
  same value under both spellings is forwarded.
- The steward and the hygienist forward the output-token ceiling under the
  snake spelling `max_output_tokens` too. That spelling passed the check
  for unknown options and was then left out, so a plain JavaScript caller's
  value was dropped without a word. A caller that wrote it now has it sent:
  the steward runs under that ceiling, and a value the gateway refuses
  (anything but a positive integer) fails `meta/init`. The hygienist is
  parked, so its ceiling travels on its disabled form and nothing reads it.

### Fixed

- `agentMemory({ distiller })` takes the output-token ceiling of the
  distill call, as `maxOutputTokens` or `max_output_tokens`, and forwards
  it as `max_output_tokens`. The builder refused it as an unsupported
  option; the steward and the hygienist already took `maxOutputTokens`.

## 0.9.21

A gateway with the next-run instruction change answers `applies_at_next_run`
for models that accept system instructions only in the leading prefix.
The SDK still accepts `applies_after_compaction` from an older gateway.

### Added

- `identities.tools({ name?, profile? })` reads an agent's tools
  (`meta/identity/tools`): the tools of the agent `name`, of a profile
  alone, or of the agent as it would stand on a profile. It resolves an
  `AgentToolsPage`: `profile`, `specDigest`, `specRevision`, `canChange`
  with `changeRefusal`, `accessConfigured` (`false` where nobody can add a
  tool until the host lists an administrator), `removal` (`not_supported`)
  and `units`, one `AgentToolUnit` per tool family. A unit carries `kind`,
  `id`, `preset`, `override`, `resolved` (`AgentToolResolved`: `state`,
  `lock`), `active` (`AgentToolActive`: `state`, `source`, `asOfMs`),
  `usable` (`AgentToolUsable`: `state`, `reason`), `switchable`
  (`AgentToolSwitchable`: `enable`, `disable`, `reason`: which of the
  family's switches a change by the caller may store), `grants`, `tools`
  (the family's tools the agent's member has mounted) and `entries`, one
  `AgentToolEntry` per tool of the family: `name`, `title`, `description`,
  `profile` (`on`, `off`, `not_known`), `stored` (`add` or `null`) and the
  two `AgentToolChoice` values `add` and `handBack` (`allowed`, `reason`).
  A page's `changeRefusal` is an `AgentToolsChangeRefusal` (`kind`,
  `feature`, `change`). The read wakes no agent and writes nothing.

- `AGENT_TOOL_REASONS` is the closed vocabulary of an `AgentToolChoice`'s
  `reason` (ten tokens), `AgentToolReason` its union and
  `isAgentToolReason` its guard. A reason of a gateway newer than this SDK
  is kept as its token, and the guard is `false` for it.

- The SDK sends no choice of tools. `identities.create` and
  `identities.update` have no member for an agent's stored tools, so an
  update leaves them as they are.

- `IdentityChangePlan.toolsOutcome`: on the plan of a change that also
  changes or carries an agent's tools, what the host's rules for a change
  of tools gave by themselves (`allow`, `require_approval`; advisory, a
  value of a newer gateway is kept as its text). `outcome` is then the
  stricter of the two and `change` stays the class. The member is optional:
  it is absent on a plan with no tools in it and on the plan of an update
  of tools alone, whose `change` is `tools`.

## 0.9.20

### Added

- Alerts: `MobHandle.gatingAlerts()` lists the open alerts agents raised
  with `alert_user` (`meta/gating/alerts`) as `GatingAlert` (`pendingId`,
  `origin`, `text`, `createdAtMs`, `deadlineAtMs`, `subjectDigest`).
  `MobHandle.gatingAcknowledge(pendingId, { approverId, presentedDigest })`
  acknowledges one through `meta/gating/decide` and returns a
  `GatingAlertResult` (`pendingId`, `kind`, `outcome`, `decidedAtMs`,
  `acknowledged`: true only for kind `alert` with outcome `acknowledged`).
  An alert takes no other decision: no call rejects or dismisses one.
  `parseGatingAlert` and `parseGatingAlertResult` are exported.
  `gatingPending()` and `gatingQuestions()` do not list alerts. A gateway
  older than alerts answers method not found.
- Agent memory: `recordId`, the id that names a record across its updates
  (`memoryId` names one version and changes with every update). With a
  gateway of this release and the bundled SQLite store, `AgentMemoryRecord`,
  `AgentMemoryRecordMeta`, `AgentMemoryUpdateResult` and
  `AgentMemoryForgetResult` carry `recordId` (absent when the gateway does
  not answer it). `MobHandle.updateAgentMemory`, `forgetAgentMemory` and
  `recallAgentMemory` take `recordId` in their options: an update edits the
  record's active version and a forget forgets the record, whichever
  version's id is given; a recall reads that one record. Pass `null` as the
  `memoryId` argument to name the record by `recordId` alone; a call that
  names neither rejects before anything is sent. A call that names two
  different records is refused by the gateway (`-32602`, `data.kind`
  `memory_target_mismatch`), which arrives as the SDK's RPC error. Calls
  that pass `memoryId` as before are sent and answered as before.
- `rt.mobs.standing(mobId)` (`meta/mobs/standing`): whether a mob of the
  host is idle, busy, or not known to be either, as a `MobStanding`
  (`mobId`, `standing`, `isIdle`, `knownStanding`, `reason`, `causes`,
  `counts`, `composed`). `isIdle` is true for the word `idle` and for no
  other; an `unknown` names its `causes`. A standing word or a cause this
  SDK does not list is kept as it was sent and is never idle. `composed`
  (`MobStandingComposed`: `ownStanding`, `ownCauses`) is set when the host
  composed the answer over the mobs the mob's members own, and holds what
  the mob said by itself; its causes are not causes of the answer.
  `MOB_UNKNOWN_CAUSES`
  lists `members_not_visible`: the one cause of the answer a Console gives,
  for a loaded mob, a caller who is no administrator of its access
  configuration (`unknown`, no counts). New names: `MobStanding`,
  `MobStandingCounts`, `MobStandingComposed`, `MobStandingWord`,
  `MobStandingReason`,
  `MobUnknownCause`, `parseMobStanding`, `MOB_STANDING`,
  `supportsMobStanding`, and `MOB_STANDINGS`, `MOB_STANDING_REASONS` and
  `MOB_UNKNOWN_CAUSES` with their `..._TOKENS` tuples. The call needs a
  gateway that lists the feature capabilities `hosted_mobs` and
  `mob_standing` (a gateway of this release), as the stdio gateway does
  where it
  serves the hosting calls; without either the call rejects with
  `CapabilityUnavailableError` and sends nothing.
- `WorkGraphTargetsNotRead`: the `targets_not_read` member of a WorkGraph
  write's answer, typed. `workgraphClaim`, `workgraphRelease`,
  `workgraphClose`, `workgraphBlock`, `workgraphAddEvidence` and
  `workgraphEscalatePolicy` return a `WorkGraphItem` whose new optional
  `targetsNotRead` is set when the write committed and the item's finish-by
  target could not be read after it; `workgraphGoalConfirm` and
  `workgraphGoalRequestClose` carry it on `WorkGraphGoalResult`. The item
  then has no `finishBy`, and that does not say it has none: read it with
  `workgraphGet`, and do not repeat the write. A gateway that does not
  answer the member leaves the property absent, and an item that is read
  never carries it. `parseWrittenWorkGraphItem` and
  `parseWorkGraphTargetsNotRead` are exported beside the other readers.
- `MobStanding.membersStanding` (`MobMembersStanding`: `standing`, `isIdle`,
  `causes`, `membersRead`): the standing of the members a Console caller's
  rules show it by the roster's own record, which a caller who is no
  administrator reads beside the mob's word, for a mob that is loaded and
  for one that is not, with the same answer (after a restart of the host,
  for a mob beside the launch mob, only once the mob has been loaded; the
  RPC reference names the limits). `busy` when one of them has
  work of its own, `idle` when each of them was read quiet in turn,
  `unknown` with `causes` when one could not be read. A member of which the
  record does not say who seated it is decided closed, so a caller under a
  deny keyed on a role, a label or an agent is not given its standing. It
  is `null` for the host, for an administrator and for a caller shown no
  member. A word this SDK does not list is kept as it was sent
  and is never idle. New name: `MobMembersStanding`.

- Urgent notices. `MetaRuntime.send(identity, content, { idempotencyKey,
  notice: "urgent" })` makes a keyed send the operator's urgent notice: the
  member's next turn takes it before every other queued input.
  `MobHandle.sendIdentity` takes the same option. A notice needs a key and
  does not combine with `handlingMode: "steer"`; both are refused with
  `TypeError` before any call. `inputFacts(identity, sessionId, inputId)` on
  the runtime and the mob handle reads `meta/input_facts`: an
  `InputFactsResult` whose `facts` is `null` when the session holds no such
  input, and otherwise an `InputFacts` with the two facts `notice` and
  `acknowledged`, each an `InputFact` (`state`, `at`, `raw`). A state this SDK
  does not know is kept as sent, a fact the answer does not carry reads
  `not_known`, and an added member never fails the read. New exports:
  `InputFact`, `InputFacts`, `InputFactsResult`, `parseInputFact` and
  `parseInputFactsResult`. A gateway that does not advertise
  `meta/input_facts` would send a notice as ordinary work, so the notice is
  refused there with `CapabilityUnavailableError` before anything is sent.

### Changed

- `MetaRuntime.onDecisionNotice(handler)`: with a stdio gateway of this
  release the handler is called for an open durable decision without a
  `MobHandle.decisionsList` call: once when the gateway's runtime opens the
  decision, or once when the connection starts for a decision already open.
  A question set a member asked (`kind` `ask_user.questions`) arrives this
  way; read it with `MobHandle.gatingQuestions`. That read returns it on a
  launch with a roster only: on a launch without one a set already in the
  store is still noticed and still listed by `decisionsList`, while
  `gatingQuestions` returns no set and `gatingAnswer` is refused, so such
  a notice is not a readable question. A list still writes its
  own notice, so a host with a handler that also lists is called with
  `held` twice for one decision. A `held` notice that arrives before a
  handler is registered is no longer dropped: the SDK keeps one per
  decision, for the newest 1024 decisions, and calls the handler with them
  when it registers; a `presented` notice is not kept. A host that
  registers no handler sees no change. See Changed and Upgrade notes in
  Meta's changelog.
- `DeferredIdentity.reason` has a new value, `"mob_stopped"`, named in the
  type's union: a candidate launch whose stored mob reads stopped defers
  every identity of its roster with it, since the roster was not weighed
  against a mob the candidate does not lift; the authoritative launch lifts
  the mob and applies the roster. A value the SDK does not know was always
  kept as sent, so a reader of this field is unchanged. See Added and
  Fixed in Meta's changelog.

## 0.9.18

- `PersistedEvent` gains `mobId` and `mobIncarnation` (`string | null`).
  `mobId` is the event's mob when the event is of a mob of the host other
  than the launch mob, or of a mob below such a mob; `mobIncarnation` is
  the incarnation of that mob the event came from, present where `mobId`
  is. `parsePersistedEvent` reads the gateway's `mob_id` and
  `mob_incarnation` and sets `null` where the gateway sends none, so an
  event of the launch mob, of a host of one mob or of an earlier gateway
  reads `null` in both. Code that builds a `PersistedEvent` as an object
  literal adds `mobId: null` and `mobIncarnation: null`.

- `GatingOrigin` keeps `mobId`: the mob the origin's member is in, when it
  is not the gateway's default mob. `parseGatingOrigin` reads the gateway's
  `mob_id` and leaves the field out for a member of the default mob, so an
  origin from an earlier gateway reads as before.

- `MetaRuntime.mob(mobId)` returns the `MobHandle` of a mob of the host
  named by its id: the same class `mobHandle()` returns, with
  `handle.mobId` set. Obtaining it sends nothing. Every call it makes
  carries `mob_id`: in each JSON-RPC request, in the multipart upload, and
  as `?mob_id=` on the two event stream URLs. A `mobId` you pass to a method
  that takes one (the announcement methods, an event query) is sent as
  given. `mobHandle()` is unchanged: its requests name no mob.

- A named handle needs the gateway's `mob_addressing` feature capability
  (`MOB_ADDRESSING`, `supportsMobAddressing`): an earlier gateway would
  ignore `mob_id` and answer for its own mob, so without the capability
  every call rejects with `CapabilityUnavailableError` and nothing else is
  sent. The capability is read once per started gateway; the default handle
  reads it only before an event query that names a mob.

- `MetaRuntime.mobs` (`MobsHandle`): `create(mobConfig)`, `list()` and
  `get(mobId)` call `meta/mobs/create`, `meta/mobs/list` and
  `meta/mobs/get`. They need the `hosted_mobs` feature capability
  (`HOSTED_MOBS`, `supportsHostedMobs`) and ask the gateway on every call:
  the SDK keeps no list of mobs. An entry is a `HostedMob` (`mobId`,
  `default`, `state`, and `provenance`, `failure`, `quarantine`, `revision`
  when sent; `parseHostedMob`; `revision` is what a redefine is made
  against, carried by `get` for a loaded mob and by the entry of a create,
  lifecycle or redefine answer). `HOSTED_MOB_STATES` (`HostedMobState`,
  `HOSTED_MOB_STATE_TOKENS`) is an open list: a state newer than the SDK is
  kept as its text, with `knownState` false.

- `MetaRuntime.mobs` also has `lifecycle(mobId, action)` (`"stop"` or
  `"resume"`), `redefine(mobId, mobConfig, expectedRevision)` and
  `destroy(mobId)` for `meta/mobs/lifecycle`, `meta/mobs/redefine` and
  `meta/mobs/destroy`. They resolve `MobLifecycleResult` (the entry and, for
  a stop, the stop report), `MobRedefineResult` (the entry and a
  `MobRedefineReceipt`) and `MobDestroyResult` (the mob's id and the destroy
  report), read by `parseMobLifecycleResult`, `parseMobRedefineResult` and
  `parseMobDestroyResult`. Each names its mob itself: none has a default,
  and a call that lacks what the wire requires is refused before anything is
  sent, with a `TypeError`. A destroy of the launch's own mob rejects with
  `MobHostingRefusedError` (`default_mob`). An answer of a hosting call that
  the SDK cannot read (no entry, no id, a receipt without a member, a stop
  without its stop report, a report that is not an object) rejects with
  `ContractMismatchError`: the request was sent.

- `MobHostingRefusedError` (`MOB_HOSTING_REFUSED_CODE`, `-32059`) is the one
  refusal error of the hosting calls: `kind`, `mobId`, `retryable`,
  `detail`, `details`, `knownKind`, and the `MobHostingRefusal` as
  `refusal` (`parseMobHostingRefusal`). `MobHostingRefusalKind`,
  `MOB_HOSTING_REFUSAL_KINDS`, `MOB_HOSTING_REFUSAL_KIND_TOKENS` and
  `isMobHostingRefusalKind` are the closed vocabulary (`mob_exists`,
  `invalid_mob_id`, `default_mob`, `mob_not_stopped`, `mob_busy`; only
  `mob_busy` is retryable); a kind newer than the
  SDK is still this error, with `knownKind` false. A mob the host does not
  have stays a plain `RpcError` (`-32602`, data `kind`
  `foreign_mob_target`).

- `SseBridge` takes an optional second constructor argument, the id of the
  mob whose streams it reads. The id is written into `?mob_id=` with every
  reserved character percent-encoded (`! * ' ( )` too), the bytes the Python
  SDK writes.

- The callbacks `customize_build`, `after_create` and `compute_edges` read
  the top-level `mob_id` a host with more than one mob sends:
  `AgentBuildContext.mobId`, `SessionCreatedContext.mobId`, and `mob_id` in
  the context a topology provider is given. Absent when the host names
  none, which is its own mob: the contexts are then whole as they were. A
  `mob_id` that is not text is refused with `ContractMismatchError`.

- Changed for a host with more than one mob: the callback tools a customizer
  registers are kept per mob and identity, not per identity name, so a build
  of a member in one mob no longer releases the tools of the member with the
  same name in another. An SDK older than this keeps the earlier behaviour
  under such a host.

- Changed: `queryEvents` with a `mobId` in its query first reads the
  gateway's `mob_addressing` feature capability, on the handle of the
  launch's own mob too. Against a gateway that does not list it the call
  rejects with `CapabilityUnavailableError` and the query is not sent, where
  from 0.6.0 on it was sent: such a gateway would answer the query without
  an error and for its own mob. A query without a `mobId` is unchanged and
  reads no capability, and so are `queryMobEvents` and `subscribeMobEvents`
  with a `mobId`.

- Compatibility of the mob on the customize callback, both ways. The
  gateway names the member's mob as `mob_id` beside `scope_id` in the params
  of `callback/agent_customizer/customize_build`, its launch mob included,
  and leaves it out for a build that has none. With an earlier gateway
  the callback names no mob: the key is the member name alone, the
  context has no `mobId` property and a host observes no change. An earlier
  SDK ignores `mob_id`: on a gateway that hosts two mobs with
  a member of one name, the second mob's build of that name releases the
  first mob's customizer tools for it until the first mob builds it again
  (a call then fails with `no handler registered for tool`, never with
  another mob's handler); the remedy is this SDK. A `mob_id` that is the
  empty text is a mob of its own, and a `mob_id` inside the context object
  is not read. Nothing is stored, and neither side states the versions of
  the other it accepts, so no version pin moves.

- A mob created under the id of a destroyed mob starts with none of that
  mob's customizer tools. The gateway names the mob's incarnation as
  `mob_incarnation` beside `mob_id` in the params of
  `callback/agent_customizer/customize_build`; a build that names an
  incarnation for the first time, for a mob id that was named by another,
  releases every callback tool kept under that mob id before the
  customizer is asked, whether or not that build registers a tool. A build
  of an incarnation that a later one superseded (handled after the later
  mob's build, or ended after it) releases nothing and registers none; its
  customizer is still asked. The release is made at the later mob's first
  member build, not at its create. Tools of other mobs, and of the builds
  of one incarnation, are kept as before. A `mob_incarnation` that is
  present and is not a non-empty text is refused with
  `ContractMismatchError`. The
  incarnation is not shown to the customizer: no exported type changes.
  With an earlier gateway, which names none, a host observes no change.

- The SDK exposes the existing gateway host-runnable path through
  `MetaBuilder.hostRunnables(names)` and
  `MetaRuntime.onScheduleFire(name, handler)`: TypeScript hosts declare
  deterministic schedule targets and handle their fires, with Python SDK
  dispatch parity. Chainable `MetaBuilder.onScheduleFire(name, handler)`
  installs host-local handlers before `build()` connects, so stored
  schedules can call them during startup. Each runtime copies the handlers;
  runtime replacements survive reconnect without reinstalling builder
  defaults. `build()` refuses builder handlers for undeclared names, naming
  them before any gateway transport starts. Registration may precede
  declaration; declared names without handlers and later runtime
  registration remain allowed. Sync and async handlers receive the raw occurrence; errors fail
  the occurrence attempt, and returning nothing acknowledges completion.
  Includes the exported `ScheduleFireHandler` type and a runnable source
  collector example. With the published Meta 0.9.15 Linux x86_64 gateway,
  the example succeeds, and a stored occurrence due while stopped completes
  on a fresh-process restart with builder registration. A declared runnable without a handler records
  `delivery_failed` / `runtime_rejected`, while an undeclared source-runner
  target records `misfired` / `target_missing` under the default policy
  without an SDK callback. These occurrences are terminal with no next
  retry action and are not delivered later when a handler is registered;
  later interval occurrences remain pending. Older gateways
  have not been checked. This is opt-in access to the existing gateway
  contract; callers, defaults, wire schemas and stored forms are unchanged.
  On upgrade or restart, declare stored schedules' runnable names and
  register their handlers on the builder before `build()` connects.

## 0.9.17

- A request or callback reply written to a gateway whose input is gone (it
  exited, or closed its input) no longer ends the Node program with an
  unhandled `write EPIPE` error: the waiting requests and every later
  request on that gateway process reject with `TransportReaderFailedError`;
  for the waiting requests its `reason` names the failed write. A failed
  read of the gateway's output rejects the same way. So when a gateway
  refuses the start after it has accepted the init request, and exits,
  `MetaBuilder.build()` rejects with the refusal (its own typed
  error: see the next entry). No new error type.
- A gateway start refused after the init request was accepted raises the
  refusal's own typed error (`CompositionProvenanceError`,
  `StorageResolutionError` or the typed RPC error) instead of
  `GatewayStartupCleanupError`; see Breaking in Meta's changelog.
  For this the exported `PersistentTransport` gains the public method
  `initSettledFailed()`, which the runtime calls when the init settles
  `failed`, so that the stop that follows makes no shutdown request. A
  subclass inherits it; a subclass must not define a method of that name
  for another purpose.
- `GatewayStartupCleanupError`'s message names the startup failure it wraps
  by the error's `name` ("gateway startup failed (CompositionProvenanceError)
  and the stop of its gateway transport ..."), or by its `typeof` when it is
  no Error; it still formats nothing of the failure itself.

## 0.9.16

No SDK API changes; released with Meta 0.9.16.

## 0.9.15

- `MetaRuntime.compactMember(identity, { floorTokens, timeoutMs })` calls
  `meta/compact_member`: the member's conversation is compacted now (the
  older turns summarized, the most recent ones kept) in one maintenance
  turn, at the cost of one model turn and two in-place rebuilds of the
  member.
  A `meta/compact_member` call that is admitted rebuilds the identity,
  whether it then compacts, compacts nothing or fails. On a 0.9.15 gateway a
  completed call keeps an identity's listing and management of the mobs it
  created with its own tools (one run; a call that times out, or completes
  without compacting, rebuilds by the same step: read from the source, not
  run), unless the same-session step does not serve its member (see the RPC
  reference); against a gateway on 0.9.9 through 0.9.14 the call costs it
  that, and upgrading does not give it back (see the `meta/compact_member`
  section of the RPC reference). Where the cost applies, have the identity
  destroy a mob it created before the call if it must not be left running
  unmanaged.
  A changed instruction that waits for a compaction (an update answered
  `applies_after_compaction`) takes effect with it. `floorTokens`
  is the member's compaction threshold for that turn (gateway default
  1024): a conversation shorter than it is left as it is, so check the
  result's `compaction_applied`. `timeoutMs` (gateway default 60000) is how
  long the gateway watches the turn; the call waits for the reply for
  `timeoutMs` plus 30 seconds, whatever the transport's request timeout is,
  because the gateway holds the call past its deadline. Resolves to the
  gateway's result object. A failure rejects with the RPC error and its
  `data.kind` (for example `compact_member_busy`,
  `compact_member_timeout`); a `timeoutMs` that is not a finite number of
  at least one millisecond rejects with `RangeError` before any request.
- `MetaRuntime.identities` (`IdentitiesHandle`) calls the long-term agent
  host methods (`meta/identity/*`): `create`, `update`, `archive`,
  `unarchive`, `remove`, `adopt`, `withdraw`, `changesHold`, `list`, `get`,
  `operation`, `directory` and `plan`. Options and answers are camelCase
  (`AgentSpec`, `AgentSet`, `CreateAgents`, `UpdateAgent`, `AgentRef`,
  `AgentPage`, `AgentRecord`, `AgentDirectoryPage`, `IdentityChangePlan`);
  every change takes a `requestId`. A change resolves a union discriminated
  by `outcome` (`done`, `pending_decision`, `pending_preparation`);
  `operation` also resolves `refused` and `unknown`.
- `IdentityRefusedError` (`IDENTITY_REFUSED_CODE`, `-32058`) is the one
  refusal error of those calls: `kind`, `field`, `detail`, `retryable`,
  `details`, `knownKind`, and the `IdentityRefusal` as `refusal`.
  `IdentityRefusalKind`, `IDENTITY_REFUSAL_KINDS` and `isIdentityRefusalKind`
  are the closed vocabulary (58 kinds); the suite fails when it differs from
  the gateway's. One of them is `owns_mobs`: an `archive` or a `remove` of an
  agent that still owns mobs it created is refused, with `details.count`
  (how many)
  and, for the host, `details.mobs` (their ids). `IDENTITY_OUTCOMES`, `INSTRUCTION_OUTCOME_KINDS`,
  `INSTRUCTION_NEXT_SESSION_REASONS` and `AGENT_SEATS` are closed too. A
  value newer than the SDK reaches the caller as its token; an outcome token
  the SDK cannot read throws `ContractMismatchError`.
- `MetaBuilder.identityCreation(policy)` sends the launch policy for changes
  of long-term agents as `runtime_options.identity_creation`, unchanged.
- `AgentSpec` and `AgentSet` take `addressability` (`AgentAddressability`)
  and `runtimeModeOverride` (`AgentRuntimeMode`); `AgentSummary` and
  `AgentRecord` read both back, each `null` when it is the default.
- `AgentOutcome.schedules` and `IdentityChangePlan.schedules`
  (`SchedulesFollowed`, `ScheduleRef`): how the schedules that target an
  agent stand after its archive, unarchive or removal, on the first
  answer of the change, and the list a planned change would answer. A
  replay of the request and an `operation` read state none. The list is
  the host's (the stdio gateway gives it); an answer told without it, as
  an agent and a Console caller without `runtime.admin` are answered,
  reads as an empty `schedules` with its `count` kept.
- `IdentitiesHandle.settlePreparation(name, { requestId })` calls
  `meta/identity/settle_preparation`: the host has prepared an agent whose
  create answered `pending_preparation`.
- `IdentityStatus.rosterListingSuperseded`: `true` when the host's roster
  lists a name whose agent is served from its record.
- `AgentSummary`, `AgentRecord`, `DirectoryPeer` and `IdentityChangePlan`
  read `rosterListingSuperseded` too, on `get`, `list`, `directory` and
  `plan`: an optional member the parsers always set, `false` when the
  gateway leaves it out.
- `IdentityStatus.archived` and `IdentityStatus.preparationPending`: `true`
  while the agent is archived, and while it waits for its host's
  preparation. The gateway writes each only when it is so.
- `MobHandle.wireCrossMob` wires two members of two mobs so that each can
  send the other ordinary peer messages. When both `peerInfo` answers
  carry `dialable_address` (two gateways whose members have socket
  endpoints: `memberCommsTcp()` on both builders), each side is wired by
  the other member's dialable address and its own key (`pubkey_b64`);
  otherwise by the in-process address with no key, which a gateway from
  0.9.15 resolves for a member of its own process and refuses in plain
  words for any other. Through 0.9.14 the helper passed no key and the
  first `wireLocal` was refused. `peerInfo` returns the gateway's new
  `pubkey_b64` and `dialable_address` as they come.
- `MobHandle.wireCrossMob` called again for a pair that is already wired
  with the same endpoints changes nothing. It reads the local member
  once before it wires (`getMember`), and a refused second side no
  longer undoes a first side that was wired before the call. A side that
  is wired to that peer with another endpoint is refused by the gateway
  in plain words (a wire is never replaced): call `unwireLocal` on both
  sides, each with the other member's current `peerInfo`, then wire
  again.

- Limits, now in the `wireCrossMob` and `memberCommsTcp` doc comments: a
  wire between two gateways survives a gateway restart on persistent state
  only when each wired member's `dialable_address` is the same after the
  restart (the default port `0` is for a mob that does not outlive its
  process); the way to wire such a member again (`respawnMember`,
  `unwireLocal` on both sides with current `peerInfo`, `wireCrossMob`);
  with member socket endpoints, one member per gateway today.
- A 0.9.15 client against a 0.9.14 gateway was exercised in one keyless run
  only (the Meta Python SDK's own tests that start a real gateway without a
  provider key, against a gateway built at the 0.9.14 commit); no other
  client and no 0.9.14 runtime was exercised. Of the tests in that run that
  start a real gateway, the five that existed at 0.9.14 and need no provider
  key passed; the failures were in tests new in 0.9.15 (the identity methods
  and cross-mob delivery between gateways) or in tests that need a provider
  key. The methods for agents created at run time (meta/identity) need a
  0.9.15 gateway: upgrade the gateway before the SDKs that call them.
- `MobHandle.gatingQuestions()` lists the open question sets agents asked
  with `ask_user` (`meta/gating/questions`) as `GatingQuestionSet`
  (`GatingQuestion`, `GatingQuestionChoice`). `MobHandle.gatingAnswer(pendingId,
  { approverId, presentedDigest, answers })` answers one and
  `MobHandle.gatingDismiss(pendingId, { approverId, presentedDigest })`
  dismisses one, both through `meta/gating/decide`; they resolve a
  `GatingQuestionSetResult` (`outcome`: `answered` or `dismissed`). An answer
  is a `GatingQuestionAnswer` (a choice, or free text where the question
  allows it); `gatingAnswer` throws without at least one. `gatingPending()`
  does not list question sets.
- The example in the `MetaBuilder` header comment calls
  `.rosterProvider(myRoster)`; it called `.roster(myRoster)`, which the
  TypeScript builder does not have.

## 0.9.14

No SDK API changes; released with Meta 0.9.14.

## 0.9.13

No SDK API changes; released with Meta 0.9.13.

## 0.9.12

- `MetaRuntime.grantTool` resolves the gateway's `applies` beside the
  grant (whether it applies to the member's running build: `now`,
  `not_mounted` or `at_next_build`), and `listToolGrants` the member's
  `gate` (`running` and `next_build`), now that the gateway answers them;
  both are advisory, and the method docs name them. An older gateway leaves
  them out.
- `parseErrorEvent` words a `lifecycle_effect_failed` event whose `cause`
  is `budget_busy` as a side effect that did not run ("the
  compaction_harvest of ... did not run: ...", or "... did not run after N
  failed attempts: ..." when attempts failed before it): the realm's agent
  memory background budget did not admit its run within its wait.
  `context.cause` carries the cause; an event without one reads as before.
- `MobHandle.gatingWithdraw(pendingId, reason?)` calls
  `meta/gating/withdraw` and returns `GatingWithdrawResult`: the host
  withdraws a pending request it minted, with no decision. An escalated
  request is followed to its live successor; `pendingId` names the id
  withdrawn.

## 0.9.11

- `MetaRuntime.grantTool(identity, { tool | family, durationMs |
  expiresAtMs, reason, decisionRef })` (options type `GrantToolOptions`),
  `revokeToolGrant(grantId, { reason })`,
  `listToolGrants(identity, { includeEnded })` and
  `toolGrantAudit(identity, { afterSequence, limit })` call
  `meta/tool_grants/{grant, revoke, list, audit}`: the scoped tool grants of
  the identities a gateway serves. A grant names exactly one of `tool` and
  `family` (a `TypeError` otherwise, nothing sent). A refused request
  rejects with `ToolGrantRequestRefusedError` (`refusal`, `refusalKind`; the
  constants `TOOL_GRANT_REQUEST_REFUSED_KIND` and the closed
  `TOOL_GRANT_REQUEST_REFUSAL_KINDS`).
- `MetaRuntime.realmMcpServers()`,
  `realmMcpInstall(server, { expectedGeneration })`,
  `realmMcpSetSecret(server, env, value)` and
  `realmMcpRemoveSecret(server, env, { removal })` call the stdio gateway's
  `meta/realm_mcp/{servers, install, set_secret, remove_secret}`. A removal
  other than `"current"` or `"obsolete"` is a `TypeError`, nothing sent. The
  outcomes reject with `RealmMcpRefusedError` (`refusal`, `refusalKind`; the
  closed `REALM_MCP_REFUSAL_KINDS`), `RealmMcpUnavailableError` (a
  `CapabilityUnavailableError`) and `RealmMcpOutcomeUnknownError`; a secret
  value appears in none of them.
- `ToolCallRequester`, `RequesterPrincipal` and `parseToolCallRequester`: the
  original requester of the run a callback serves, which the gateway names
  on `callback/call_tool` and `callback/job/start`. A tool handler receives
  it as its optional second argument (`undefined` when the run has none),
  and `DetachedJobContext.requester` is the requester of the run that
  submitted the job. `parseToolCallRequester` reads it as the runtime's
  grammar does, and a malformed value is `undefined`, so a person-scoped
  tool fails closed. A tool that acts in one person's name checks that the
  requester is not `carried` and that its principal's `kind`, `id` and
  `trustDomainId` are its owner's.

- Durable decisions: `MobHandle.decisionsList({kind, phase, approverId,
  requester, after, limit})`, `decisionsGet(decisionId, {includeRequest})`,
  `decisionsRendering(decisionId, {maxPartBytes})`,
  `decisionsPresent(decisionId, presentation)`,
  `decisionsWithdraw(decisionId)` and `decisionsDecide(decisionId,
  {approve, presentedDigest, reason, attestation})` call the gateway's
  `meta/decisions/*` methods; `DecisionAttestation` carries a declared
  ingress's attestation of the person who decided.
  `MetaRuntime.onDecisionNotice(handler)` (a `DecisionNoticeHandler`)
  receives each `meta/decisions/notice`, and
  `MetaBuilder.decisionIngresses([...])` (`DecisionIngressDeclaration`)
  declares the ingresses as `runtime_options.decisions`.
- A decide called while the SDK serves a host tool callback rejects with
  `DecideInsideToolCallbackError` (`DECIDE_INSIDE_TOOL_CALLBACK_KIND`,
  `"decide_inside_tool_callback"`) and sends nothing.

- `MetaRuntime.setInstruction(namespace, key, revision, body, target, {
  contentSha256 })`, `MetaRuntime.revokeInstruction(namespace, key,
  revision)` and `MetaRuntime.instructionStatus({ namespace, key, identity,
  profile, offset, limit })` call `meta/set_instruction`,
  `meta/revoke_instruction` and `meta/instruction_status`: operator
  instructions for the members of the gateway's mob, by slot and revision,
  for every member (`{ kind: "mob" }`), one profile (`{ kind: "profile",
  profile }`) or one identity (`{ kind: "member", identity }`). The results
  are the gateway's, unchanged; a refusal rejects with an RPC error whose
  `data.instruction_set_code` names it.
- `MetaRuntime.activateMemberInstruction` is deprecated in favour of
  `setInstruction` in the docs; it keeps working.

- `parseErrorEvent`: the message of a `lifecycle_effect_failed` event of
  the `compaction_harvest` effect (the harvest of the compactions a retired
  session holds failed) does not say the effect is not run again: its error
  says whether a fallback harvest follows.

## 0.9.10

No SDK API changes; released with Meta 0.9.10.

## 0.9.9

- `WorkGraphEvidenceInput.withdraws` (optional): the ids of earlier evidence
  on the same item that the new ref withdraws. `workGraphEvidenceInputToDict`
  sends it, so `workgraphAddEvidence` can withdraw evidence (goal
  confirmation refuses the field). `WorkGraphEvidenceRef.withdraws` reads it:
  `parseWorkGraphEvidenceRef` always sets it (`[]` when the gateway sends
  none), and the field is optional, so a ref a caller builds still
  type-checks.
- `MetaRuntime.pruneMemberSystemRows(identity, remove, {
  retireSupersededActivationBodies, expectedParentRevision, note })` calls
  `meta/prune_member_system_rows`: it removes the ordinary System rows the
  host names from a member's current session, each by its index and
  content digest as a member history read showed it, without waking the
  member. A refused row rejects with `SystemRowPruneRefusedError` (`index`,
  `cause`; the constants `SYSTEM_ROW_PRUNE_REFUSED_KIND` and the closed
  `SYSTEM_ROW_PRUNE_REFUSAL_CAUSES`), and a stale `expectedParentRevision`
  with `TranscriptRevisionConflictError` (`expected`, `actual`;
  `TRANSCRIPT_REVISION_CONFLICT_KIND`).
- `ErrorCategory.LIFECYCLE_EFFECT_FAILED` and
  `ErrorCategory.LIFECYCLE_PROJECTION_OFF`, with their messages: a lifecycle
  side effect of an identity (`after_create`, an exit interview, a
  distillation) that failed every attempt it was allowed, and an identity
  runtime whose session bridge cannot read what its lifecycle projection
  reads, so no lifecycle side effect runs. Neither is a resolution.

## 0.9.7

- No SDK API changes; released with Meta 0.9.7 on Meerkat 0.9.8.

## 0.9.6

- `MetaBuilder.providerCredentialsRoot(path)` sends
  `runtime_options.provider_credentials_root`: the gateway keeps every agent's
  provider credentials in that directory, an absolute path it opens once at
  init, instead of the process default `<config dir>/meerkat/credentials`,
  which every process of the OS user shares. Sent only when set; an empty
  path throws. `MetaBuilderConfig` gains the optional
  `providerCredentialsRoot`.
- `IdentityBootstrapStatus.deferred` lists the identities a candidate
  (non-authoritative) launch left to the authoritative launch, each a
  `DeferredIdentity` (`identity`, and `reason`, an open union of
  `"first_boot_fresh"`, `"create_member"`, `"move_role"`, `"fresh_session"`
  and `"resume_member"`), parsed by the exported `parseDeferredIdentity`.
  `parseIdentityBootstrapStatus` always sets it (`[]` when the gateway sends
  none), and `counts.deferred` counts them. Deferred identities are not in
  `identities` and count neither as broken nor against `ready`. The field is
  optional, so a status a caller builds still type-checks.
- `ReconcileEdgesReport.applied` is `false` for a candidate launch's dry run
  of `meta/reconcile_edges`, where nothing was wired, unwired or pruned and
  the edge lists name what would be. `parseReconcileEdgesReport` always sets
  it, `true` when the gateway omits it; the field is optional, so a report a
  caller builds still type-checks.
- A candidate launch refuses the methods that would change state with
  `-32047` and `data.kind` `"candidate_launch"`, which the SDK throws as
  `AnnouncementRefusedError` with `kind === "candidate_launch"`, as for any
  `-32047`.
- `IdentityViewState` `"broken"` also covers an identity whose live member
  Core holds Broken: `agentRuntimeId` is then set and there is no
  `wakeRefusal`.
- `MetaBuilder.nativeRealm(realm)` sends `runtime_options.native_realm`, and
  `MetaBuilder.memberAuthBinding(binding)` sends
  `runtime_options.member_auth_binding`: the gateway builds every agent from
  that native realm's effective configuration, and every member with that
  binding, both checked at init. `NativeRealm` (`realmId`, `contextRoot`,
  `stateRoot`, `userConfigRoot`) and `AuthBindingRef` (`realm`, `binding`,
  optional `profile` and `origin`) are their types, with
  `validateNativeRealm`, `nativeRealmToWire`, `parseNativeRealm`,
  `validateAuthBindingRef`, `authBindingRefToWire` and `parseAuthBindingRef`;
  an `origin` other than `"configured"` (`CONFIGURED_AUTH_BINDING_ORIGIN`), an
  empty field or an unknown field throws. Each is sent only when set.
  `MetaBuilderConfig` gains the optional `nativeRealm` and
  `memberAuthBinding`.
- `MetaBuilder.memberRestore(restore)` sends `runtime_options.member_restore`
  (`MemberRestore`: `"on_demand"`, `"on_demand_verified"` or `"eager"`): how
  the mob materializes its seated members at start. Sent only when set; a
  gateway older than this option refuses it.
- `MobHandle.identityWarm(identity)` calls `meta/identity/warm` and resolves to
  `IdentityWarmResult` (`identity`, `sessionId`, `tools`, `recordRevision`,
  `publishedAtMs`), parsed by `parseIdentityWarmResult`.
  `IdentityResolvedToolsResult` gains `toolsSource` (`ResolvedToolsSource`:
  `"live"`, `"recorded"`, `"no_build_recorded"`; a value this SDK does not
  know is kept as its raw string), and `recordRevision` and `publishedAtMs`
  for a recorded answer (`null` otherwise). `recordRevision` counts the
  writes of the identity's tool record; it is not the identity's generation.

## 0.9.5

- Breaking: a tool's output moves from `ToolExecutionCompletedEvent` to
  `ToolResultReceivedEvent`, following the gateway, which sends it once, on
  `tool_result_received`. `ToolResultReceivedEvent` gains `result` and
  `ToolExecutionCompletedEvent` no longer has it. Read a tool's output from
  the result event for the same `id`. An event from an older gateway still
  parses: a completion's `result` is ignored, and a result event without one
  reads `""`. Upgrade the SDK together with the gateway: a 0.9.4 SDK against a
  0.9.5 gateway reads an empty `result` on the completion and loses the
  output.
- Breaking: `MetaBuilderConfig` gains the required field
  `shutdownInFlightDrainMs: number | null`, so a config object written by hand
  for `new MetaRuntime(config)` adds it (`null` sends nothing; `MetaBuilder`
  fills it in).
- Breaking: `MetaRuntime.send` is overloaded, the keyed form (`{
  idempotencyKey }`, resolving a `KeyedSendResult`) last, so
  `ReturnType<MetaRuntime["send"]>` and `Parameters<MetaRuntime["send"]>` name
  the keyed form, and a test double typed as `MetaRuntime["send"]` adds the
  keyed overload.
- `LiveChannelHandle` and `PendingLiveChannelHandle` have an optional
  `advisories`, what the live open went ahead without, present only when the
  gateway reported something. `"staged_prompt_refused"` means a run-start hook
  refused the member's staged create-time prompt, which stays staged for its
  first text turn. An advisory this SDK does not know is kept as the string
  the gateway sent; a field that is not an array of non-empty strings throws
  `TypeError`. `liveChannelHandleToWire` and `pendingLiveChannelHandleToWire`
  write the key only when it is not empty.
- `MobHandle.scheduleTools()` returns `ScheduleToolsResult`, the definitions
  of Meerkat's durable schedule tools from `meta/schedule/tools`: one
  `ScheduleToolDefinition` (`name`, `description`, `inputSchema`) per tool,
  parsed by the exported `parseScheduleToolsResult`, which rejects a
  malformed result.
- Mob announcements on `MobHandle`: `announce`, `announcementGet`,
  `announcementSubscription{Put,Pause,Resume,Cancel,Get,List}`,
  `announcementDelivery{List,Observe,Reconcile}`,
  `announcementSource{Put,Pause,Resume,End,Get,List,Advance,RecordFailure}`
  and `announcementAuditList`, one per `meta/mob_announcements/*` method.
  Option objects are camelCase, and the declarations a caller writes (a
  source's identity, observation, audience, routes, ...) are sent in wire
  form. They resolve readonly camelCase types (`AnnounceResult`,
  `Announcement`, `AnnouncementSubscription`, `AnnouncementBatch`,
  `AnnouncementSource`, `SourceAdvanceResult`, `AnnouncementAuditEntry`, ...,
  each with its `parse*` function) whose states, phases, statuses, outcomes,
  actions and kinds are open unions; an announcer or route kind this SDK does
  not know keeps its object as `raw`. Unset options are not sent.
- `AnnouncementSourceView.source` is typed `AnnouncementSource | null`:
  `sources/get` answers `{"source": null}` for an id the mob does not have,
  so narrow it before use. The type is new in this release, so no earlier
  code narrows on it and nothing breaks.
- `MetaBuilder.mobAnnouncements(config = true)` sets
  `runtime_options.mob_announcements`: `{enabled: true}` for `true`, an object
  unchanged.
- Typed refusals `MobAnnouncementsUnavailableError` (`-32044`),
  `AnnouncementConflictError` (`-32045`), `AnnouncementFrontierError`
  (`-32046`), `AnnouncementRefusedError` (`-32047`) and
  `AnnouncementNotFoundError` (`-32048`), with their `*_CODE` constants and
  the refusal's `kind`; a kind this SDK does not know keeps its code's class,
  and `parseAnnouncementRpcError` is the reifier. A source's `stale_revision`
  rejects with `SourceStaleRevisionError` (`currentRevision`,
  `currentVersion`, `generation`, `cursor`) and a moved cursor with
  `SourceVersionConflictError` (`currentVersion`, `cursor`, `state`,
  `revision`), both `AnnouncementConflictError`s. A source method on a
  gateway without sources rejects with an `RpcError` `-32601` saying "Meta
  does not support sources".
- `CapabilitiesResult.mobAnnouncements` (`MobAnnouncementsCapability`:
  `sources`, `localDelivery`, `localDeliveryKind`, `governedAdmission`),
  `null` when mob announcements are disabled or the gateway does not report
  it, and `supportsAnnouncementSources(capabilities)`, true when
  `featureCapabilities` lists `mob_announcements.sources.v1`
  (`MOB_ANNOUNCEMENT_SOURCES_V1`).
- Delivery handling on `MobHandle`: `announcementDeliveryRedeliver` and
  `announcementDeliveryDismiss(operationId, batchId)`, for
  `deliveries/redeliver` and `deliveries/dismiss`, resolve the batch's
  `AnnouncementBatchHandling` (`state`, `cause`, `redelivered`, `held`,
  `dismissed`, `readAtMs`; `parseAnnouncementBatchHandling`). A batch that
  holds nothing for an operator rejects with `AnnouncementRefusedError`
  and the kind `not_held`.
- `AnnouncementBatch.handling` is an `AnnouncementBatchHandling` instead of
  a raw object, and `AnnouncementDeliveryObservation` gains `handling`.
  Both are `null` until the batch is admitted, and the state is an open
  union. The types are new in this release, so nothing earlier narrows
  on the raw object.
- `AnnouncementAuditEntry.sourceId` and `generation` are `null` for an
  entry of a plain announcement. The audit now also counts holds,
  redeliveries (`redelivered`) and dismissals (`dismissed`) of items
  whose turn ended unhandled (the reason `unhandled`), with or without a
  source.
- Mob announcement health on `MobHandle`: `announcementMemberGet`,
  `announcementMemberList` and `announcementEscalationsList`, for
  `members/get`, `members/list` and `escalations/list`, and `escalated` on
  `announcementSourceList`. They resolve `AnnouncementMemberView` (`member`,
  `backlog` as `AnnouncementMemberBacklog`, `marker`, `escalations`) and
  `AnnouncementEscalationsPage` (`next`, and `events` of
  `AnnouncementEscalationEvent` or, with `open: true`, `escalations` of
  `AnnouncementEscalation`). Causes, events and subject kinds are open
  unions, and a subject is kept as sent.
- A source's `health` gains `escalations`, `quietMonitoring`,
  `emptyCoverageMonitoring` and `runnerScheduledHere`. `runnerScheduledHere`
  is `null` for a source without a runner, or from a gateway that does not
  report it.
- `StatusResult.mobAnnouncements` (`MobAnnouncementsStatus`: `sources`,
  `members`, `openEscalations`, `lastEventCursor`) is absent when mob
  announcements are disabled or the gateway does not report it, and `null`
  when their database could not be read.
- `ErrorCategory.MOB_ANNOUNCEMENT_ESCALATED` and
  `ErrorCategory.MOB_ANNOUNCEMENT_ESCALATION_RESOLVED`, with their messages.
  The resolution is in `RESOLUTION_ERROR_CATEGORIES`, so
  `isResolutionErrorEvent` is true for it.
- Declarations and role templates on `MobHandle`:
  - `announcementDeclarationsApply(declarations?, { revision? })` and
    `announcementDeclarationsGet()`, for `declarations/apply` and
    `declarations/get`, resolve `AnnouncementDeclarationsView`
    (`revision`, `digest`, and `records` of
    `AnnouncementDeclarationRecord`).
  - `announcementRoleTemplatePut(operationId, templateId, members, topics,
    { mobs?, expectedRevision? })` sends `subscriptions/put` with
    `members` (`{ mob_id, role }` or an `AnnouncementRoleSelector`) and
    resolves `AnnouncementRoleTemplate`.
  - The parsers are `parseAnnouncementRoleSelector`,
    `parseAnnouncementRoleTemplate`, `parseAnnouncementDeclarationRecord`
    and `parseAnnouncementDeclarationsView`.
  - The refusals `declaration_rollback`, `declaration_digest_conflict`,
    `role_template_limit` and `subscription_id_taken` keep
    `AnnouncementRefusedError`.
- `AnnouncementSubscriptionChange.subscription` is
  `AnnouncementSubscription | null`, and the type gains `template` and
  `children`: the subscription verbs on a role template's id answer the
  template and its children instead. `AnnouncementSubscriptionView` gains
  `template`. The type is new in this release, so nothing earlier narrows
  on `subscription`.
- `announcementSubscriptionPut` takes `delivery` (`{ await_handling }`),
  sent only when set: whether the member's next batch waits until the turn
  of its previous one has ended. `AnnouncementSubscription` gains `delivery`
  and `awaitHandling`, `null` when the subscription did not set them.
- `AnnouncementMemberView.handling` (`AnnouncementMemberHandling`:
  `pending`, `handled`, `handledUnverified`, `unhandled`, `held`,
  `oldestUnhandledAtMs`; `parseAnnouncementMemberHandling`) is `null` from a
  gateway that does not report it. `MobAnnouncementsStatus.handling` counts
  admitted batches by handling, and is empty from such a gateway. The
  escalation causes `unhandled` and `handled_unverified` read as sent.
- `announcementRoleTemplatePut` takes `delivery` (`{ await_handling }`), sent
  only when set: every child's delivery. `AnnouncementRoleTemplate` gains
  `delivery` and `awaitHandling`, `null` when the template did not set them.
- `MobHandle.runFlow(flowId, params, { roleTargets })` binds every role the
  flow's steps use to existing members, for example
  `{reviewer: ["rev-a1", "rev-a2"]}`; each step then dispatches only to the
  bound members of its role. Before sending, it reads `meta/capabilities` and
  throws `CapabilityUnavailableError` when the gateway does not list
  `flow_role_targets` (`FLOW_ROLE_TARGETS`, `supportsFlowRoleTargets`), since
  an older gateway would run the flow role-wide. A binding the mob refuses
  throws `FlowRoleTargetsRefusedError` (`flowId`, `refusal`, `refusalKind`;
  kinds in `FLOW_ROLE_TARGET_REFUSAL_KINDS`). When the result does not echo
  the binding, it cancels the run and throws
  `FlowRoleTargetsNotAppliedError` (`runId`, `requested`, `echoed`,
  `cancelError`). `MobRun.roleTargets` and `MobRunSnapshot.roleTargets`
  carry a run's binding, absent for a role-wide run.
- `MobHandle.runFlow(flowId, params, { idempotencyKey })` admits the run once
  under a caller key: a replay with the same key, params and role targets
  resolves to the same run, and other params or another binding under the
  key throw `FlowRunIdempotencyConflictError` (`runId`, `flowId`;
  `FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND`). It throws
  `CapabilityUnavailableError` before calling a gateway that does not list
  `flow_run_idempotency_key` (`FLOW_RUN_IDEMPOTENCY_KEY`,
  `supportsFlowRunIdempotencyKey`).
- Keyed sends: `MetaRuntime.send(identity, content, { idempotencyKey })`
  commits the content as a member continuation under the key and resolves a
  `KeyedSendResult` (`deliveryId`, `committedAtMs`, `status`). A retry under
  the same key resolves the first receipt with the delivery's current
  status, after a respawn, reset or gateway restart too; other content under
  the key is refused (`data.kind` `input_idempotency_conflict`). Keys never
  expire. A key does not combine with `trackTurn` or `expectedSpecDigest`
  (`TypeError`), and it throws `CapabilityUnavailableError` before sending
  when the gateway does not advertise `meta/send_status`, since an older
  gateway would ignore the key. `MetaRuntime.sendStatus(identity, sessionId,
  inputId)` resolves a `SendStatusResult`, whose `state` is `null` when the
  session holds no such input.
- Keyed steers: `MetaRuntime.send(identity, content, { idempotencyKey,
  handlingMode: "steer" })` commits the content as a steer under the key: it
  joins the identity's running turn at its next boundary, or starts a turn
  when the identity is idle. `handlingMode` is `"queue"` (the default) or
  `"steer"`; a steer needs a key, and an unkeyed `"queue"` sends as before.
  A replay of the key in another mode is refused as other content is. A steer rejects with `CapabilityUnavailableError`
  before sending when the gateway does not list the
  `keyed_send_handling_mode` feature capability, since an older gateway would
  ignore the mode and queue.
- `MetaRuntime.gatewayShutdownHorizonMs` is the shutdown horizon the gateway
  advertised in `meta/init`, as the transport accepted it, in milliseconds;
  `PersistentTransport.advertisedShutdownHorizonMs()` returns it. It is
  `null` before `meta/init`, or when the gateway advertised no valid horizon
  and the transport waits its own default, and a replacement gateway process
  never inherits an earlier value. A process that supervises an application
  can use it to size its stop window.

### Fixed

- `parseSseStream` no longer dispatches a final event whose closing blank
  line never arrived before the stream ended. The SSE specification discards
  that pending data, and the Python reader already did.
- `parseSseStream` decodes the stream as strict UTF-8: bytes that are not
  UTF-8, and a stream that ends inside a character, throw `TransportError`
  (caused by the decoder's `TypeError`) instead of being replaced with
  U+FFFD.

## 0.9.4

- `GatewayChildEndedError` (extends `TransportReaderFailedError`, with
  `exitCode` and `signal`): a request waiting on a gateway process that
  exits while a process it started still holds the gateway's stdout fails
  with it about a second after the exit, instead of waiting out its request
  timeout (60 seconds by default) or, for the shutdown handshake, the
  gateway's whole shutdown horizon. The transport then lets go of that
  stdout, so it no longer keeps the host process running.
- `MemberReloadRequiredError` (extends `RpcError`), with
  `MEMBER_RELOAD_REQUIRED_CODE` (`-32029`) and `MEMBER_RELOAD_REQUIRED_KIND`
  (`"mob_member_reload_required"`): `MobHandle.forceCancelMember` rejects
  with it for a member whose runtime registration must be reloaded, when the
  refusal carries both the code and the kind. It has `memberId`, `reason` and
  `requiredAction` (`"reload_member_registration"`), each `null` when the
  gateway sent no such field. Any other `-32029` stays a plain `RpcError`.
- `MobHandle.forceCancelMember` rejects with meerkat's typed mob refusal: an
  unknown member now arrives as an `RpcError` with code `-32602` (`mob member
  not found: <id>`) instead of `-32000`.

## 0.9.3

- Breaking: the draft results of `meta/mobpacks/list`, `create`, `save`,
  `undo`, `redo` and `delete` type `rows` as the new `MobpackDraftSummary`
  (parsed by `parseMobpackDraftSummary`): Meta lists drafts without their
  documents. A write's `row` is still a whole `MobpackDraftRow`;
  `meta/mobpacks/get` returns a draft's document.
- `MobpackDraftSaveResult`, `MobpackDraftHistoryResult` and
  `MobpackDraftDeleteResult` carry `durabilityWarning`, set when Meta wrote
  the draft store but could not sync its directory: the write took effect
  and may not survive a crash.

## 0.9.2

- No SDK API changes; released with Meta 0.9.2 on Meerkat 0.9.2.

## 0.9.1

- `MetaBuilder.gating("")` and `MetaBuilder.accessControl("")` throw an error
  that says an empty path no longer switches the feature off and names how to
  keep it off: do not call the method, and keep nothing at
  `config/gating.toml` / `config/access.toml` under the working directory.

## 0.9.0

- Breaking (access control): `MetaBuilder.accessControl(path)` now needs an
  existing, valid access file. The gateway refuses to start with a missing
  path, a directory, or an unreadable or invalid file instead of starting
  with access control disabled, and an explicit empty path throws. A
  configuration that names no admin grants administration to nobody; name
  the first admin in the file. Omitting the call leaves access control off
  only when nothing is at the conventional `config/access.toml` (a missing
  or dangling parent directory counts as nothing there). Discovery now
  forwards any other entry there (even a directory or a dangling
  `access.toml` link) and any lookup error other than ENOENT, and the
  gateway's strict loader refuses initialization when it cannot open, read,
  parse or validate the file. The loader does not check the file type, so a
  FIFO there blocks startup instead of refusing it.
- Breaking (gating): `MetaBuilder.gating(path)` throws for an explicit empty
  path, and the runtime forwards any explicit gating path instead of
  dropping an empty one, so the gateway refuses it. Omitting the call leaves
  gating off only when nothing is at the conventional `config/gating.toml`
  (a missing or dangling parent directory counts as nothing there).
  Discovery now forwards any other entry there (even a directory or a
  dangling `gating.toml` link) and any lookup error other than ENOENT, and
  the gateway refuses initialization when it cannot open or read the file or
  rejects its contents. The loader does not check the file type, so a FIFO
  there blocks startup instead of refusing it.

## 0.8.19

- No TypeScript equivalent of the Python `role_migrations` builder surface
  exists, so a TypeScript host cannot authorize a role-migrating resume. A
  durable member whose role changed refuses to resume until some host declares
  the migration; use the Python builder, or send `role_migrations` at the top
  level of a `meta/init` payload.

## 0.8.16

- Breaking (mobkit 0.8.16, tracking meerkat 0.8.22's exact helper contract):
  `spawnHelper` and `forkHelper` now take required `resultLabel: string` and
  `maxTextBytes: number` parameters (wire fields `result_label` /
  `max_text_bytes`); the byte bound is validated upstream before admission.
  The response regains `session_id`, populating the existing
  `HelperResult.sessionId` that older releases left `null`.

- Breaking: removed `MetaBuilder.scheduling(...)`, static schedule-file
  discovery, and `MobHandle.schedulingEvaluate` / `schedulingDispatch`.
  Create durable schedules through Meerkat schedule tools or
  `ScheduleService`.

## 0.8.9

### Gateway stderr passthrough

- Gateway stderr (tracing lines, panic hooks, storage-migration progress) is
  piped to the host process's stderr by default; previously it was ignored
  entirely. Opt out with `META_GATEWAY_STDERR=devnull`, or append to a file
  with `META_GATEWAY_STDERR_FILE=<path>` — same shape as the Python SDK.

## 0.8.6

### Durable detached jobs

- Added durable detached callback registration with runner identity, restart
  and idempotency policy, submission timeout, and credential scopes.
- Added `runtime.jobs` and `runtime.monitors` domain handles plus the fenced
  asynchronous start/reconcile/cancel and report protocol. Reconciliation
  reuses the exact committed attempt, fence, lease, checkpoint, and handle
  without minting authority on reopen.
- Detached credentials are resolved from the runner's bound SDK profile for
  each committed attempt and never enter durable job state or reports.

## 0.8.0

### Lease renewal authority

- Documented the `LeaseProvider.renewLeases()` commit boundary: rejected
  promises are pre-commit and must leave every input grant unchanged; returned
  renewed or lost results are committed per identity.

### Graceful gateway shutdown

- `MetaRuntime.shutdown()` now closes the persistent gateway's stdin and
  awaits its runtime cleanup. Handshake-capable gateways advertise a bounded
  shutdown horizon (335 seconds for the stock gateway), keeping provider
  callbacks routable through their public 120-second completion contract and
  the gateway's 130-second hard wire deadline before the bounded `SIGTERM` /
  `SIGKILL` fallback. Cleanup acknowledgement is strictly boolean and fails
  closed when missing or malformed; older/custom gateways retain the EOF
  protocol. Authority-mutating providers receive an optional cancellation and
  deadline context; the host aborts at 125 seconds and suppresses late callback
  responses so a timed-out renewal cannot publish unnoticed authority.

## 0.7.17

### Identity-first agent memory

- Added `Meta.builder().agentMemory(...)` for gateway-backed
  identity-first runtimes with persistent state.
- Added `MobHandle.rememberAgentMemory(...)`,
  `MobHandle.recallAgentMemory(...)`, and
  `MobHandle.forgetAgentMemory(...)` for durable per-identity memory
  records backed by `meta/agent_memory/*`.
- Added strict exported types/parsers for `AgentMemoryRecord`,
  `AgentMemoryRecallResult`, and `AgentMemoryForgetResult`.

## 0.6.29

### Console fetch policy

- Added `Meta.builder().consoleFetchTimeoutMs(ms)` for gateway-backed
  runtimes. The value is sent as `runtime_options.console_fetch_timeout_ms`
  and projected through `/console/experience` for the bundled console.

## 0.6.28

### Runtime state builders

- `.persistentState(path)` no longer creates a local redb mob store.
  Gateway-backed SDK runtimes keep mob storage in-memory while sessions,
  runtime state, metadata, console logs, and binary blobs remain under
  the configured state directory.

## 0.6.6

### Multimodal attachments

- Added `MobHandle.uploadBlob(...)` / `upload_blob(...)` for efficient
  binary image upload through the console multipart endpoint.
- `MobHandle.send(...)` accepts image attachments and sends multipart
  placeholders instead of inlining large base64 payloads in JSON.

### Streaming structural events + durable cursors

Parity with the Python SDK: structural events are now durable
end-to-end. Cursors come from the meerkat ledger and survive meta
restarts on SQLite-backed deployments.

- `MobStructuralEvent.cursor` is the meerkat ledger cursor (not a
  per-process counter). The runtime auto-installs a SQLite metadata
  store next to `.persistent_state(path)` builds.
- New `MobEventsStaleError extends RpcError` raised by
  `queryMobEvents()` / `subscribeMobEvents()` on JSON-RPC code
  `-32010`. Carries `afterCursor` and `latestCursor`. The shared
  `MOB_EVENTS_STALE_CURSOR_CODE` constant is exported.
- `meta/mob_events/subscribe` returns a `subscribe_url` pointing
  to the new `/meta/mob_events/stream?after_seq=...&...` SSE
  route; original filters echo back so the SSE handler picks up
  gaplessly with the same predicate.
- `meta/mob_events/query` always returns a numeric
  `next_after_seq` even on empty match (was `null`).

### `MobHandle.listRuns(flowId?)`

New SDK method wrapping `meta/list_runs`. Returns `MobRun[]` with
the full meerkat ledger projection: `stepLedger`, `failureLedger`,
`frames` (map keyed by frame id), `loops` (map keyed by loop id),
`loopIterationLedger`, `flowState`, `activationParams`,
`schemaVersion`, `rootStepOutputs`, `loopIterationOutputs`.
Meerkat-internal sub-shapes pass through opaquely as `unknown`.

New interfaces and parsers exported from `@rkat/meta-sdk`:
`MobRun`, `MobRunStatus`, `StepRecord`, `FailureRecord`,
`FrameRecord`, `LoopRecord`, `LoopIterationRecord` plus
`parseMobRun` / `parseStepRecord` / etc.

### Bug-hunt fixes (PR #69)

- `RpcError.data` propagates the JSON-RPC `error.data` payload.
- New `isRpcError(err)` / `isMobEventsStaleError(err)` structural
  type guards. **Use these instead of `instanceof RpcError`** —
  dual CJS+ESM packaging, vitest module isolation, and
  hoisted-vs-nested monorepos all produce two `RpcError`
  constructors that fail `instanceof` for each other's instances.
  The structural checks survive the split.
- `MetaRuntime.start()` no longer rewrites `meta/init`
  `RpcError` as a generic `TransportError`. Original code/message/
  data flow through; only synthesizes `TransportError` when the
  subprocess actually died.
- `SseBridge` ties the underlying HTTP request to the generator
  lifetime. Breaking out of `for await (const e of
  handle.subscribeAgent(...))` now destroys the request — pre-fix
  it leaked an `http.ClientRequest` per iteration.
- `createJsonRpcHttpTransport` accepts a `timeoutMs` option
  (default 60s) and aborts via `AbortController`. Pre-fix a server
  that accepted but never replied hung the caller's `await`
  forever.
- SSE parser handles `id:N` / `event:foo` lines without the
  optional space (SSE-spec-legal). Pre-fix only the
  `"id: "` / `"event: "` prefixes matched and resume cursors were
  lost.
- `parseSubscribeResult` filters non-object entries from `events[]`
  before mapping. Pre-fix null/string/number entries were coerced
  into silently-empty envelopes — data loss.
- `parseDispatchInput` validates `origin` against the closed
  `DispatchOrigin` union and falls back to `"system"` for unknown
  values. Pre-fix it was an unchecked cast.

### Cross-mob signed-peer surface

- New `meta/peer_pubkey` RPC returns the local gateway's Ed25519
  signing pubkey as a base64 string. Use this to bootstrap trust before
  populating a peer meta's contact directory with this gateway's
  pubkey. (Rust + Python wrappers ship in parallel; TS wrapper to
  follow once the cross-process transport lands.)
- `meta/cross_mob/wire_local` and `meta/cross_mob/unwire_local` now
  accept an optional `remote_pubkey_b64` (base64 of the peer gateway's
  Ed25519 verifying key). Non-inproc transports (`tcp://`, `uds://`)
  require it — the gateway rejects unsigned descriptors on real
  transports so meerkat-comms can verify envelope signatures at ingress.
- `meta/cross_mob/directory` entries gain an optional `pubkey` field
  (base64) when the contact-directory TOML uses the new table form
  (`{ transport = "...", pubkey = "ed25519:..." }`). Bare-string entries
  remain backward compatible.

## 0.6.0 — Meerkat 0.6 wire rename (BREAKING)

### Structural mob events surface

Added `MobHandle.queryMobEvents()` and `MobHandle.subscribeMobEvents()`,
backed by the new `meta/mob_events/query` and
`meta/mob_events/subscribe` JSON-RPC methods. The structural surface
preserves the full `MobEventKind` vocabulary from meerkat-mob (25
variants — `flow_started`, `step_dispatched`, `members_wired`,
`supervisor_escalation`, ...) along with the `mobId`, `runId`,
`stepId`, and `agentIdentity` fields that the legacy lossy
`UnifiedEvent::Agent` projection discards.

- New `MobStructuralEvent` interface with `parseMobStructuralEvent`
  carries `eventId`, `cursor`, `mobId`, `timestampMs`, `kind`, `runId`,
  `stepId`, `agentIdentity`, `data`.
- `EventQuery` extended with `mobId`, `runId`, `stepId`, `identity`
  filters. `afterSeq` is the cursor — pass the highest-seen `cursor`
  to paginate strictly-newer events.



Aligns the TypeScript SDK's wire-level field names with the meerkat 0.6
platform. Consumers upgrading from 0.5.x need to rename a handful of field
references — see the table below. No behavioural changes.

### Renamed fields

| Before | After | Surfaces |
|--------|-------|----------|
| `meerkatId` / `meerkat_id` | `agentIdentity` / `agent_identity` | `SpawnResult`, `MemberSnapshot`, `DiscoverySpec`, `meta/*` RPC params that accept a member identity |
| `profile` (as a mob-member role) | `role` | `SpawnResult`, `MemberSnapshot`, `DiscoverySpec`, `meta/ensure_member`, `meta/attach_existing_session`, `meta/spawn_helper` / `fork_helper` options, admin-console live snapshots |

Rename in your code:

```diff
- const spec: DiscoverySpec = { profile: "worker", meerkatId: "agent-1", labels: {...} };
+ const spec: DiscoverySpec = { role: "worker", agentIdentity: "agent-1", labels: {...} };

- await handle.ensureMember("agent-1", "worker");            // positional `profile` arg
+ await handle.ensureMember("agent-1", "worker");            // positional `role` arg (same call, renamed semantically)

- snap.meerkatId       // MemberSnapshot / SpawnResult
+ snap.agentIdentity

- snap.profile
+ snap.role
```

### Other wire shifts that ride the same rename

- `MemberSnapshot.state` is now `"Active"` / `"Retiring"` (title-cased from
  meerkat's native `MemberState` enum) where 0.5 emitted `"active"` /
  `"retiring"`. Update any string-comparison code.

- `meta/spawn_helper` and `meta/fork_helper` no longer emit
  `session_id` on the response. Meerkat 0.6 retires the helper before
  the call returns, so meta cannot recover the bridge session id
  post-hoc. If your code correlated helper history via this id, you need
  an alternative route (subscribe to the helper's events during the
  call, or wait for an upstream `HelperResult.bridge_session_id` field).

### Reconcile error semantics + report shape

- Native Rust roster reconcile reports may now include a `failures` array
  when meerkat's native `MobHandle::reconcile` records per-identity failures. On the
  Rust side, `UnifiedRuntime::reconcile()` re-lifts a non-empty `failures`
  list into `UnifiedRuntimeReconcileError::PartialFailure` so callers
  using `?` see pre-0.6 propagation behaviour.

- The `spawned` field in that native roster report's wire projection is now
  an array of
  `{ agent_identity: string, member_ref: string }` objects (the canonical
  `MobSpawnReceiptWire` shape from meerkat-contracts) rather than a list
  of identity strings. `member_ref` is a server-resolved opaque handle
  for subsequent member-targeted control calls.

These are native Rust roster changes, not TypeScript SDK module-reconcile
results. The SDK's `MobHandle.reconcile(modules)` is a different operation:
it calls `meta/reconcile` and returns `ReconcileResult` with
`accepted`, `reconciledModules`, and `added`, not `failures` or `spawned`.

### Lightweight roster

- `meta/list_members`, `meta/get_member`, `meta/find_members` no
  longer inject a `session_id` field per entry. Aligns with meerkat's
  lightweight-roster design. Use `meta/member_status` to bridge a
  member to a realtime session — its `MobMemberSnapshot` carries
  `current_session_id` natively.

### Removed RPCs

- `meta/member_current_session_id` and `meta/member_session_ref`
  are gone. Both were one-liners over an internal session-id lookup
  and are subsumed by `meta/member_status`.

### New: server-side readiness

- `MobHandle.waitReady(timeoutSeconds?)` — blocks until all current mob
  members are startup-ready for orchestration, then returns
  `{ ready: [...], timeout: false }`. On deadline expiry returns
  `{ ready: [], timeout: true }` instead of throwing. Relays meerkat
  0.6's `MobHandle::wait_for_ready`. Replaces ad-hoc client-side
  polling loops on `member_status`.

### New: flow enumeration + start

- `MobHandle.listFlows()` — returns the flow IDs declared by the mob's
  `[flows.*]` tables. Relays meerkat 0.6's `MobHandle::list_flows` via
  the new `meta/list_flows` RPC.
- `MobHandle.runFlow(flowId, params?)` — starts a flow run and returns
  its `run_id` string. Relays `MobHandle::run_flow` via
  `meta/run_flow`.

### Unchanged

- The `DurableAgentSpec` identity-first surface keeps its `profile` field (it
  mirrors meerkat's internal Rust `DurableAgentSpec`, which is a different
  surface from `MobMemberListEntry`).
- RPC method names (e.g. `meta/ensure_member`, `meta/spawn_helper`) are
  unchanged. Only their parameter and response field names shifted.
