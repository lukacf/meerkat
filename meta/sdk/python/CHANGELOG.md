# Changelog: meerkat-meta (Python SDK)

All notable changes to the Python SDK are documented here.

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
  `instruction_origin_reserve`, `instruction_origin_complete` and
  `instruction_origin_verify`. The writing host supplies a private
  archive callback for each call. Existing edits stay unattributed.
- Reserve submits the change. If `pending` is `None`, check the operation
  and archive before considering another save. Complete only after the
  instruction takes effect. Verify checks access for one named reader
  and returns no message text.

### Upgrade

- Existing 0.9.33 clients can keep using ordinary instruction edits.
  To opt in, obtain consent to replace the instruction with one whole
  message, including forks (`include_forks=True`). Save the request ID
  before submitting. After a timeout, compare the archive with
  `await runtime.identities.operation(request_id=request_id)`
  before retrying.

## 0.9.33

### Upgrade

- Pair `meerkat-meta` with the 0.9.33 gateway. Existing 0.9.32 Python
  clients need no source changes. The optional instruction source
  checks run in the Rust host and require a host-managed archive.

## 0.9.32

### Upgrade

- Pair `meerkat-meta` with the 0.9.32 gateway. Moving from 0.9.31
  requires no Python SDK API changes.
- To reconnect a stored worker after a restart, save `current_session_id`
  from `await handle.member_status(name)` before retirement. With the same
  mob and persistent state, check that the worker is absent, then call
  `await handle.attach_session(role, name, saved_session_id)`. Pass the
  original profile first.

## 0.9.31

### Upgrade

- Pair `meerkat-meta` with the 0.9.31 gateway. No SDK API changes
  are required when moving from 0.9.30.
- If upgrading from an earlier version, check hosted GPT Live calls.
  With an execution identity, `live_open_typed` defaults to WebRTC
  and rejects other transports. See the 0.9.30 upgrade guide.

## 0.9.30

### Upgrade

- With a 0.9.30 gateway, closing the last blocker can make another item
  ready without changing its revision. Use `await mob.workgraph_ready()`
  to check what is ready to claim. On hosts using the optional attention
  ledger, a qualifying close can prompt a new paid turn on an existing
  `pursue` binding. Check for work already underway before resubmitting.
- Back up the store before upgrading an opted-in host. Once it records
  dependency progress on a pursuit, a 0.9.29 gateway cannot resume that
  binding. Restore the pre-upgrade state, declare the restore and reconcile
  the ledger with the host stopped. Keep the separate continuity witness
  current.
- `AgentToolsPage.session_id` identifies the session that answered a live
  read. Check each `AgentToolEntry` for `active` and `usable`. The SDK
  returns `None` for missing observations. A saved change can still be
  waiting for the previous run to finish.

## 0.9.29

### Added

- Set `webrtc_camera=True` on `builder.console_voice(config, ...)` or
  `builder.openai_live(config, ...)` to select GPT Live 1.2 for WebRTC.
  Voice defaults to 1.1. Console asks the caller to choose a camera or
  screen. An application with its own peer controls capture and consent.
  See the [headless video example](examples/headless_video/README.md).
- On `console_voice`, set `instant_connect="automatic"` to prepare
  transport without a webhook. `True` selects signed webhook startup.
  The independent `external_live_session_instructions` option lets a
  trusted application use Console's registration with its own guidance.
  Live handles can identify the previous owner in `superseded`.
- On standalone `openai_live`, choose
  `playback_policy="provider_managed_unmeasured"` for a speaker without
  exact playback receipts. The default remains `caller_confirmed_snapshots`.

### Breaking

- In `AgentMemoryRecordUsage`, `injected_count`, `explicit_recall_count`
  and `judged_useful_count` can be `None`. Check `usage.status` for
  `"unreadable"` or `"unmeasured"` before doing arithmetic. Zero remains
  a measured value. `turn_injections` remains available independently.

### Fixed

- When the gateway manages schedules, retries of an archive, unarchive
  or removal report the latest applicable attempt in `schedules`.
  Compare `operation_id`, `state` and `spec_digest` across attempts.
  A removal count covers only that pass.

## 0.9.28

### Added

- POSIX hosts can opt into `PersistentTransport(..., start_new_session=True)`
  to handle Ctrl+C themselves and shut down the gateway over stdio.
- Use `MobHandle.workgraph_unblock` to reopen a manually blocked item
  at its expected revision. Check `workgraph_ready` before claiming it.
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

- Use `files(bearer_token=...)` on the launch mob with an HTTP gateway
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

- With a Meta 0.9.26 gateway, the existing `Meta.builder().console_mcp()`
  option serves the expanded Console MCP tools. In **MCP access**, choose
  permissions and a lifetime for each named personal token. A client with
  **Decide approvals** can act on your behalf within your Console access.
  Existing credentials keep their original tools.

## 0.9.25

### Added

- Use `AgentSpec.presentation_group` or `AgentSet.presentation_group` to group
  agents in the Console without changing labels. Read the value on
  `AgentSummary`, `AgentRecord` and `ConsoleIdentityRecord`, or clear it with
  `clear_presentation_group=True`. The legacy `display_group` helper still
  writes the `group` label.

## 0.9.24

### Added

- `AgentSpec.model` requests an override when planning or creating an agent.
  Omit it to inherit the profile's model. See `DirectoryProfile.model_choices`
  for available IDs and `AgentRecord.model_override` for the saved choice.
- The identity directory exposes `DirectoryProfile.cause` on a denial
  and `AgentDirectoryPage.requester` for the caller's role in the policy.
- Call `Meta.builder().console_mcp()` to serve Console operations over
  Streamable HTTP. Check the gateway's capabilities with `supports_console_mcp`
  and use `runtime.console_mcp_url` to get the endpoint. Signed-in
  operators can create personal MCP tokens in the Console.

### Changed

- A rule that allows creation under a particular name can make the
  profile selectable. The gateway still checks the submitted name.

## 0.9.23

### Added

- `DecisionPresentation`, with `DecisionApproverAudience`,
  `DecisionReviewerAudience` (the alias `DecisionAudience` names the two),
  `DecisionCanonicalPart` and `DecisionPresentationLink`: what a host showed
  of a durable decision, as a typed value. `MobHandle.decisions_present` and
  `DecisionAttestation.presentation` take it beside the mapping they took
  before; `to_dict()` gives the request object.
  - `DecisionPresentation.from_rendering(rendering, audience=, channel_ref=,
    message_ref=, at_ms=, link=None)` builds the presentation of a rendering
    that was shown whole from the answer of `decisions_rendering`. The
    answer's `subject_digest`, `max_part_bytes` and `parts` are carried over
    as they are, and none of the three is taken beside the answer. It adds
    nothing: an answer that holds no part builds a presentation that shows
    none.
  - The value is checked when it is built, before anything is sent, and
    cannot be changed afterwards. A member of the wrong type raises
    `TypeError`. An integer outside the width the request carries, a digest
    that is not `sha256:` and 64 lowercase hex digits, an empty
    `approver_id`, `reviewer`, `channel_ref`, `message_ref` or link
    `reference`, and a `max_part_bytes` of `0` raise `ValueError`. The
    message begins with the member at fault.
  - The gateway decides the rest, as before, and answers with an `RpcError`:
    the length and the characters of a text, the form of a reviewer's
    principal key, and whether the presentation counts for the held decision
    (`data["decision_refusal"]["kind"]`).
  - A mapping is sent as it is, with none of these checks.
- `event_log.memory()` takes `max_events`, `max_bytes` and `unbounded`: how
  much the gateway's in-memory event log keeps. The log keeps its newest
  events within both limits; a limit left out has the gateway's default,
  and `unbounded=True` keeps every event and cannot be combined with a
  limit. `MemoryEventLogConfig` has the three fields after its two
  existing ones, and the keyword form
  `event_log(storage="memory", max_events=...)` sends them too.
  - The typed declaration sends only what was named: `unbounded=False` sends
    nothing, as leaving it out does.
  - A limit that is not a positive integer, an `unbounded` that is not a bool,
    and `unbounded=True` beside a limit raise `ValueError` when the typed
    declaration is made.
  - The keyword form sends its keys as they are written, and the SDK checks
    none of them: `unbounded=False` is sent there, and names the key.
  - A gateway reads the three keys when it lists the `event_log_retention`
    feature capability (`EVENT_LOG_RETENTION`,
    `supports_event_log_retention`). An earlier gateway ignores them and
    keeps every event, so a start that names one of them against a gateway
    without the capability raises `CapabilityUnavailableError`
    (`data["capability"] == "event_log_retention"`, `method`
    `"meta/init"`) once `meta/init` has settled, and the gateway is
    stopped. A declaration that names none of them asks the gateway
    nothing.
- `query_events` raises the gateway's refusal of a cursor (`-32063`) typed:
  `EventLogHistoryTrimmedError` when a row the query could have selected
  was dropped after its `after_seq`, and `EventLogCursorAheadError` when
  `after_seq` is past the newest row. Both are an
  `EventLogCursorRefusedError`, an `RpcError`, with `after_seq`,
  `earliest_retained_seq`, `latest_seq` and `resume_after_seq`, the cursor
  the gateway names to read on with (one below the oldest row kept; `None`
  while the log holds no row: send no `after_seq`). Catch the base class
  and pass `resume_after_seq` as the next query's `after_seq`: one branch
  handles both. A refusal of a kind this SDK does not list stays the plain
  `RpcError`. `EVENT_LOG_CURSOR_REFUSED_CODE`,
  `EVENT_LOG_HISTORY_TRIMMED_KIND` and `EVENT_LOG_CURSOR_AHEAD_KIND` are
  exported with the three classes.
- `query_events` takes `require_complete`. With `require_complete=True` a
  query with no `after_seq` raises `EventLogHistoryTrimmedError`
  (`after_seq` 0) when rows of its selection were dropped, where it is
  otherwise answered the rows the log holds. The key is sent only when it
  is `True`; a gateway that does not know it ignores it. A value that is
  not a bool raises `TypeError` and sends nothing.
- See the Meta changelog for what changes for a reader of a gateway's
  event log on an upgrade.
- `MetaBuilder.session_identity_config_root(path)`: the root of the members'
  comms key pairs, sent as `runtime_options.session_identity_config_root`.
  With it the gateway keeps each member session's key pair under
  `<path>/.rkat/session_comms_identity` and looks nowhere else; without it
  they stay under the per-user default of the account that runs the gateway,
  as before. The gateway already takes the option, and the Rust builder sets
  it; the Python builder had no setter, so a host could send the key only
  from a hand-built `meta/init` payload. A host
  that keeps its state directory on storage that moves between machines can
  now keep the key pairs with it: a restored member's comms endpoint must
  match the one its state recorded, and a start that does not find the key
  pairs brings every restored member up broken. Turning it on, or changing it,
  for members whose key pairs are elsewhere brings each of them up broken at
  the next start: copy their per-session directories into
  `<path>/.rkat/session_comms_identity` first. An empty path is a
  `ValueError`. The TypeScript builder has the same method,
  `sessionIdentityConfigRoot(path)`.
- `AgentSpec.display_group` and `AgentSet.display_group`: an agent's display
  group, the section the Console lists it in, named by a member of its own
  on a create and on an update. `AgentSet.clear_display_group` takes it off,
  and `AgentRecord.display_group` reads it back, `None` where the agent has
  none. `display_group` writes the label `group`: a host whose access rules
  select agents by that label reads a display group as an access attribute
  too. Apart from that it is display only, and a `console_group` that the
  host's declaration gives an agent wins in the Console. No request member
  is new: the gateway is sent the label, as before.
  - The value is trimmed at its ends (space, tab, line feed, carriage
    return, vertical tab, form feed) and checked before anything is sent: a
    value that is not a text, that is empty then, or that holds a control
    character raises `ValueError`.
  - The member beside a `labels["group"]` that names another group raises
    `ValueError`, as do a set together with a clear, and a set or a clear
    that `labels` or `labels_remove` contradicts. The same group named
    twice is fine.
  - `labels={"group": ...}` is sent as it is given, with none of these
    checks: the raw label still takes an empty value, and the Console reads
    a `group` that is empty after trimming as no display group, as
    `AgentRecord.display_group` does.
  - `DISPLAY_GROUP_LABEL` is the label's name. The TypeScript SDK has the
    same members, `displayGroup` and `clearDisplayGroup`, with the same
    rule.
- `HostToolCall.dedupe_key`: the dedupe key of a host tool call, for a
  handler that declares a `call` parameter. It is a `ToolCallDedupeKey`
  (`run_id`, `round`, `call_id`, `call_digest`), frozen, so two keys of one
  call are equal and hash alike. A run that is resumed after a restart sends
  a call again under the same key; a tool whose effect must not happen twice
  deduplicates on all four fields. It is `None` for a call made outside a
  run's tool round, under a gateway that sends no key, and where the key
  that arrived is not complete: the key never fails a call.
  `ToolCallDedupeKey` is exported, and `ToolCallDedupeKey.from_wire` reads
  the `dedupe_key` object of a `callback/call_tool` request. A handler that
  does not declare `call` is called as before.
- Typed model-fallback events: `ModelFallbackSkipped` (`target`, `reason`,
  `context`), `ModelFallbackStaged` and `ModelFallbackCommitted`
  (`previous`, `target`) and `ModelFallbackTargetFailed` (`previous`,
  `target`, `error`, `error_class`), with the base `ModelFallbackEvent`
  (`attempt`), `ModelFallbackModel` (`provider`, `model`) and the set
  `MODEL_FALLBACK_SKIP_REASONS`. Each is a subclass of `UnknownEvent` with
  the `type` and `data` it had, so code written against `UnknownEvent` is
  unchanged; a payload the SDK cannot type arrives as the plain
  `UnknownEvent`.
- `MobHandle.spawn_profile_member(profile, meerkat_id, *,
  initial_message=None, kickoff_notices=None)`: the typed call for the
  member form of `meta/spawn_member`, which spawns a member from a profile
  of the mob's definition that no roster row declares. It answers a
  `ProfileMemberSpawnResult` (`accepted`, and `meerkat_id`, the member the
  gateway seated).
  - `kickoff_notices` is `"wired_peers"` or `"off"` (the type
    `KickoffNotices`; `KICKOFF_NOTICES` holds the two): whether the phases
    of the member's kickoff are told to its wired peers. Left out, the spawn
    states nothing and the peers are told. With `"off"` they are told
    nothing, and nothing else changes: the first message is recorded and run
    as before. A value outside the two raises `ValueError` before anything
    is sent. A gateway of 0.9.22 or earlier does not read the option: the
    request is served and the notices are sent.
  - The option is per spawn and exists on this method only. A long-term
    agent's kickoff notices are sent as before, and so are those of a member
    `ensure_member()` spawns.
- `RichMemberSnapshot.kickoff`: the member's kickoff state as the gateway
  answers it in `meta/member_status` (`phase`, `error` when the kickoff
  failed, `updated_at`), or `None` for a member that has no kickoff. The
  typed snapshot left it out before. It is where a host that turned a
  member's kickoff notices off reads the kickoff's outcome.
- `MetaBuilder.on_init_progress(handler)`, with `InitProgress`: a host
  observes the gateway's startup phases while `connect()` waits. The handler
  is called once for each `meta/init_progress` phase the gateway names
  (`storage`, `owner_publication`, `prepare`, `roster`, `register_owners`,
  `activate`, `restore`, `schedules`, `serve`, and `cleanup` before a failed
  settlement) with an `InitProgress` holding `init_id` and `phase` as the
  gateway sent them. Calls come in the gateway's order, on the event loop
  that runs `connect()`, all before `connect()` returns or raises.
  - The handler only observes. Its return value is ignored and an exception
    it raises is logged as a warning and dropped. The gateway asks for no
    answer to a progress line, so it never waits for the handler itself.
  - Keep it short: a handler that blocks holds up the event loop that runs
    `connect()`. That loop also runs the provider callbacks the gateway
    makes during startup, so one that arrives meanwhile starts only when the
    handler returns, while the gateway's bound on it keeps running. It also
    notices `init_deadline`: a deadline that passes meanwhile is noticed
    when the handler returns, and an init that has settled by then is
    reported as it settled, not as `InitOutcomeUnknownError`.
  - If the wait ends with `InitOutcomeUnknownError`, the error's
    `last_phase` is the last phase the handler was given.
  - It is a plain function: a coroutine function, or an object whose
    `__call__` is one, is refused with `TypeError`, since nothing would
    await it, and a coroutine that a plain function returns is closed
    without running, with a warning. `None` removes it. A config built
    without the builder takes the same value as
    `MetaBuilderConfig.init_progress_handler`, and `connect()` refuses a
    value that is no function before it starts a gateway.
  - An older gateway that answers `meta/init` once sends no phases, so the
    handler is never called.
- `MetaBuilder.console_allowed_origins(origins)`: the origins of other
  gateways' console pages that this gateway's console answers, sent as
  `runtime_options.console_allowed_origins`. The strings are passed on as
  given and the gateway refuses the launch for a value outside the form
  (at most 32 `http` or `https` origins with no path); one string in place
  of the list, or an entry that is not a non-empty string, raises
  `ValueError`. Without the call, or with an empty list, nothing is sent.
  Listing an origin lets that origin's pages act at this gateway as whoever
  is signed in here, within its rules, and only while access control is on.
  A gateway older than the option refuses the launch as an unsupported
  runtime option. `MetaBuilderConfig` gains the field
  `console_allowed_origins`, after the fields it had.
- `StatusResult.retrying_members`, with `RetryingMember` (`member_id`,
  `kind`): the members whose last wake ended for a cause that clears on its
  own and that have not come up since, as `meta/status` names them. Such a
  member is not broken; it serves nothing until a wake of it ends live. The
  list is empty when the gateway names none, and for a gateway that predates
  the field. `kind` is the kind of the failure, never its text
  (`resume_gate_unavailable`, `wake_timed_out`, `build_preparation_refused`;
  `hosting_claim_held` is reserved), and a later gateway may name another
  kind. `StatusResult.retrying_members_error` is the gateway's text when it
  could not list them, and `None` otherwise: an error text beside an empty
  list means the list is unknown, not empty. The TypeScript SDK has the same
  two members as `retryingMembers` and `retryingMembersError`.

### Changed

- `DecisionAttestation.presentation` is typed
  `DecisionPresentation | dict[str, Any] | None`. Passing a `dict` is
  unchanged, and nothing changes at run time. Code that reads `presentation`
  back from an attestation it built narrows it first, for example with
  `isinstance(attestation.presentation, dict)`: without that a type checker
  reports the read of a `dict` member.

### Fixed

- `work_order_member(name)`, and an offer whose acceptor is a member's
  name, reach a member whose name is no member id. A member id starts with
  an ASCII letter or `_` and holds ASCII letters, digits, `-` and `_`; a
  member whose name has another shape (a colon, a dot or a non-ASCII letter
  in it, or a digit first) is seated under the id the mob's name rule gives
  the name (`team:alice` under `mk--team_calice`). A 0.9.21 or 0.9.22
  gateway lowered the name into the member's key as it was written, so an
  offer by the name was answered `authority_not_live` and only the member
  id was admitted. The gateway now reads the name by that rule: the offer
  is admitted, and the member finds the order pending and can accept it.
  The member id is admitted as before, and a name that begins with `mk--`
  is read as a member id. The change is the gateway's; the SDK sends what
  it sent.
- `init_deadline(seconds)` no longer fails an init that the gateway settled
  while the event loop that runs `connect()` was busy. The deadline is noticed
  on that loop. Held by other work (blocking code in a task of the host), the
  loop noticed it late, after the settlement had arrived, and `connect()`
  still raised `InitOutcomeUnknownError` and asked the gateway to shut down.
  An init that has settled by the time the deadline is noticed is now reported
  as it settled, `ready` or `failed`, also when an `on_init_progress` handler
  holds the loop.

## 0.9.22

### Added

- `RunCompleted` and `TurnCompleted` gain an optional `usage` field.
  `RunCompleted.usage` is the session's total to date, not this run's
  share: a `CumulativeUsage` (`input_tokens`, `output_tokens` and the
  optional `cache_creation_tokens`, `cache_read_tokens` and
  `reasoning_tokens`). `TurnCompleted.usage` is that model call's counters:
  a `TurnUsage`, which has the same counters and `accounting`, a
  `ProviderTokenAccounting` (`provider`, `model`, `presented_tokens`,
  `convention`, `aggregation`). The three types are exported.
  - The two usage types are named as on the wire and are never equal. A
    `CumulativeUsage` has no `accounting`.
  - `usage` is `None` when the event carried none, and an optional counter
    is `None` when it was not reported: neither is a zero.
  - A supplied usage that does not fit is left out, with one warning for
    that event on the `meerkat_meta` logger; the event keeps its other
    fields. The SDK computes nothing.
  - `usage` is the last field in each class, so existing positional
    arguments and positional patterns keep their meaning.
  - See the Meta changelog for what to add up and what not to.
- `.agent_memory(distiller={...}, steward={...})` takes `guidance` in both
  blocks: a deployment's text, at most 4096 bytes of UTF-8, on what belongs
  in agent memory and what belongs in another system. The builder sends
  the value as written; the gateway checks it at init and refuses a text
  that is longer, empty, no string or holds a marker of its own section.
  See the Meta changelog.
- A review-by time on an agent's memory records: the time after which a
  record is due for a second look. `remember_agent_memory` takes
  `review_by_ms` (milliseconds since the Unix epoch).
  `update_agent_memory` takes `review_by_ms` to set or move the time and
  `clear_review_by=True` to clear it; an update that names neither keeps
  the time as it is, and one that names both raises `ValueError` before
  anything is sent. `AgentMemoryRecord`, `AgentMemoryUpdateResult` and
  `AgentMemoryRecordMeta` carry `review_by_ms`, the time the record holds
  (`None` where it holds none), so a recall and a manifest show it. The
  record is written first and its time second: where the time could not
  be stored the write stands, and `review_by_not_stored` on
  `AgentMemoryRecord` and `AgentMemoryUpdateResult` says why, with
  `review_by_not_stored_kind` as its token (`held`,
  `storage_of_a_later_version`, `not_supported`, `refused` or `failed`; a
  token of a newer gateway is kept as it is). A gateway that keeps no
  review-by times ignores the param, and its answer names none of these
  members.
- `handle.list_agent_memory_verdicts(identity, *, realm=None, cursor=None, limit=None)`
  reads the records of an identity that an open usage-audit verdict of the
  memory steward stands against (`meta/agent_memory/verdicts`). It returns
  an `AgentMemoryVerdictsPage`: `records`, each an
  `AgentMemoryRecordUnderVerdict` (the record whole, its
  `AgentMemoryRecordUsage` and its open `AgentMemoryVerdict`s), and
  `next_cursor`, to pass back as `cursor`. A verdict's `rationale` is
  model-written text over transcripts that can hold untrusted content.
- `handle.keep_agent_memory(identity, record_id, *, reason, resolver=None, realm=None)`
  answers that a record is kept (`meta/agent_memory/keep`), recorded as the
  application's or, with `resolver="member"`, as the identity's. It returns
  an `AgentMemoryKeepResult`: `record_id`, `memory_id`, `kept`, `settled`
  and `not_applied`.
  - A keep recorded as the identity's is not applied while what that
    identity writes is held for review: `kept` is `False`, nothing is
    settled and `not_applied` is an `AgentMemoryKeepNotApplied` (`kind`,
    `reason`). The application's keep is always applied.
  - `kind` is `"writes_held"`. The kinds may grow: a `kind` this SDK does
    not know is kept as it came, and its keep was not applied either.
  - An answer that says both `kept` and `not_applied` is refused.
  - The six types are exported.
- The time limit of a host tool call is readable and its cut is typed.
  `MetaRuntime.host_tool_call_time_limit_ms` is the limit the gateway
  advertised (120000 with the stock gateway; `None` from a gateway that
  advertises none). A tool handler that declares a `call` parameter receives
  a `HostToolCall`: `tool`, `time_limit_ms` (what the call had left when the
  gateway sent it) and `cut`. When the gateway tells the host that it
  stopped waiting for a call (`callback/call_tool/cut`), the SDK sets
  `call.cut` (a `HostToolCallCut`: `reason`, `limit_ms`), cancels the
  handler's task, logs one warning and sends no answer; a handler without a
  `call` parameter is cancelled the same way. The SDK's own 125-second wait
  for a handler stays as the backstop under a gateway that tells of no cut,
  and sets `call.cut` with the reason `host_completion_deadline`.
  `HostToolCall` and `HostToolCallCut` are exported.

- `identities.launch_preview()` reads what the next start of the mob would
  do with each agent of the launch's roster, without starting anything
  (`meta/identity/launch_preview`). It returns a `LaunchPreview`:
  `identities`, one `LaunchPreviewAgent` per agent in name order (`name`,
  `change`, `role`, `session`), and `revision`, the revision of the mob's
  stored definition (`None` for a Console caller that is no administrator
  of the access configuration, and for a mob whose store holds no
  definition). A `LaunchChange` carries `kind` (`create`, `keep`,
  `change_role`, `refused` or `unknown`), `reason` and `detail`, a sentence
  a person can read; a `LaunchRole` carries `stored` and `requested`; a
  `LaunchSession` carries `state` (`resumable`, `fresh`, `unrestorable` or
  `unknown_until_launch`), `reason` and `detail`. The four vocabularies are
  closed and checked against the gateway's own: `LAUNCH_CHANGE_KINDS`,
  `LAUNCH_CHANGE_REASONS`, `LAUNCH_SESSION_STATES` and
  `LAUNCH_SESSION_REASONS`. The preview promises nothing about a later
  start, and it names the listed agents only: a stored agent the roster no
  longer lists is not in it. The call takes no roster. A candidate launch
  answers it too; it wakes no agent and writes nothing.
- `MobHandle.hosts()`, `MobHandle.bind_host(descriptor)` and
  `MobHandle.revoke_host(host_id)` list, bind and revoke the member hosts
  (`rkat mob host`) of a running mob (`meta/mob_hosts/list`,
  `meta/mob_hosts/bind` and `meta/mob_hosts/revoke`), on the handle of the
  launch's mob and on the handle of a named mob. The mob is not recreated
  and its agents keep their sessions. They need a gateway that serves the
  three methods.
  - `hosts()` returns a `MobHostStatus` for each host a bind was started
    for: `host_id`, `bind_phase` (`"bound"` or `"requested"`, also
    `MOB_HOST_BIND_PHASE_BOUND` and `MOB_HOST_BIND_PHASE_REQUESTED`),
    `bound`, `materialized_member_count`, and for a bound host `endpoint`,
    `authority_epoch`, `capabilities` (a `MobHostCapabilities`) and what
    the mob observed of it (`control_reachability`, `last_seen_ms`,
    `freshness_reason`).
  - `bind_host` takes the object of the binding descriptor file the member
    host wrote and returns a `MobBindHostResult` (`host_id`, `capabilities`,
    `authority_epoch`); `host_id` is the `placement` of an agent to be
    placed on the host. `revoke_host` returns a `MobRevokeHostResult`
    (`host_id`, `released_members`).
  - The descriptor holds the host's one-time bootstrap token. It is sent
    once, in the bind request, and nothing of it is kept or quoted: no
    attribute, no cache, no log record, no exception.
  - What the mob answers is raised as the `RpcError` the gateway answered,
    with the mob's code, data and message: `-32026` with the host named
    when the request made no connection to the host's address, `-32602`
    when the host rejected the bind, `-32028` when the host has since ended
    the binding the mob's entry names. The mob keeps running after each. A
    candidate launch's refusal of a bind or a revoke is raised as
    `AnnouncementRefusedError` (`candidate_launch`).
  - `MobHostOutcomeUncertainError` (an `RpcError`, `-32602` with data
    `kind` `MOB_HOST_OUTCOME_UNCERTAIN_KIND`) is raised when the host's
    address took a bind or a revoke and no usable answer came: the outcome
    is not known, and the mob's actor has stopped until the gateway is
    started again. It has `command`, `host_id` and `actor_stopped`.
  - The transport waits at least 90 seconds for the answer of a bind and
    150 for that of a revoke.
- `DecisionFieldInvalidError`: `gating_answer()`, `gating_dismiss()` and
  `gating_acknowledge()` raise it when the gateway refuses a request for an
  open question set or alert that is at fault in one field (`-32602` with
  data `kind` `decision_field_invalid`). `field` names the field (one of
  `DECISION_FIELD_NAMES`), `question_id` the question an `answer` belongs
  to (`None` for every other field), and `reason` the rule the field breaks
  (one of `DECISION_FIELD_REASONS`). Nothing was decided or recorded:
  correct the field and call again with the same `pending_id`. It is an
  `RpcError` with the same code and message, so code that catches
  `RpcError` is unaffected. Both vocabularies are closed and the error is
  raised only for a field and a rule of them: a gateway that names another,
  and a gateway that does not name fields yet, raise the plain `RpcError`
  with the gateway's `data` kept. A set or an alert that is no longer open
  names no field and raises as before.

### Changed

- `agent_memory`: a stage (`distiller`, `steward`, `hygienist`) that is
  given `max_output_tokens` and `maxOutputTokens` with different values is
  refused with a `ValueError` (`agent_memory <stage> got max_output_tokens
  and maxOutputTokens with different values`). Such a call passed until
  now, and `max_output_tokens` won without a word. The same value under
  both spellings is forwarded, and either spelling alone is forwarded as
  before.

## 0.9.21

A gateway with the next-run instruction change answers `applies_at_next_run`
for models that accept system instructions only in the leading prefix.
The SDK still accepts `applies_after_compaction` from an older gateway.

### Added

- `identities.tools(name=None, *, profile=None)` reads an agent's tools
  (`meta/identity/tools`): the tools of the agent `name`, of a profile
  alone, or of the agent as it would stand on a profile. It returns an
  `AgentToolsPage`: `profile`, `spec_digest`, `spec_revision`,
  `can_change` with `change_refusal`, `access_configured` (`False` where
  nobody can add a tool until the host lists an administrator), `removal`
  (`not_supported`) and `units`, one `AgentToolUnit` per tool family. A
  unit carries `kind`, `id`, `preset`, `override`, `resolved`
  (`AgentToolResolved`: `state`, `lock`), `active` (`AgentToolActive`:
  `state`, `source`, `as_of_ms`), `usable` (`AgentToolUsable`: `state`,
  `reason`), `switchable` (`AgentToolSwitchable`: `enable`, `disable`,
  `reason`: which of the family's switches a change by the caller may
  store), `grants`, `tools` (the family's tools the agent's member has
  mounted) and `entries`, one `AgentToolEntry` per tool of the family:
  `name`, `title`, `description`, `profile` (`on`, `off`, `not_known`),
  `stored` (`add` or `None`) and the two `AgentToolChoice` values `add` and
  `hand_back` (`allowed`, `reason`). A page's `change_refusal` is an
  `AgentToolsChangeRefusal` (`kind`, `feature`, `change`). The read wakes
  no agent and writes nothing.

- `AGENT_TOOL_REASONS` is the closed vocabulary of an `AgentToolChoice`'s
  `reason` (ten tokens). A reason of a gateway newer than this SDK is kept
  as its token, and `AgentToolChoice.known_reason` is `False` for it.

- The SDK sends no choice of tools. `identities.create` and
  `identities.update` have no member for an agent's stored tools, so an
  update leaves them as they are.

- `IdentityChangePlan.tools_outcome`: on the plan of a change that also
  changes or carries an agent's tools, what the host's rules for a change
  of tools gave by themselves (`allow`, `require_approval`; advisory, a
  value of a newer gateway is kept as its text). `outcome` is then the
  stricter of the two and `change` stays the class. It is `None` on a plan
  with no tools in it and on the plan of an update of tools alone, whose
  `change` is `tools`.

## 0.9.20

### Added

- Alerts: `MobHandle.gating_alerts()` lists the open alerts agents raised
  with `alert_user` (`meta/gating/alerts`) as `GatingAlert` (`pending_id`,
  `origin`, `text`, `created_at_ms`, `deadline_at_ms`, `subject_digest`).
  `MobHandle.gating_acknowledge(pending_id, *, approver_id,
  presented_digest)` acknowledges one through `meta/gating/decide` and
  returns a `GatingAlertResult` (`pending_id`, `kind`, `outcome`,
  `decided_at_ms`), whose `acknowledged` is true only for kind `alert` with
  outcome `acknowledged`. An alert takes no other decision: no call rejects
  or dismisses one. `gating_pending()` and `gating_questions()` do not list
  alerts. A gateway older than alerts answers method not found.
- Agent memory: `record_id`, the id that names a record across its updates
  (`memory_id` names one version and changes with every update). With a
  gateway of this release and the bundled SQLite store, `AgentMemoryRecord`,
  `AgentMemoryRecordMeta`, `AgentMemoryUpdateResult` and
  `AgentMemoryForgetResult` carry `record_id` (`None` when the gateway does
  not answer it). `MobHandle.update_agent_memory`, `forget_agent_memory` and
  `recall_agent_memory` take `record_id=`: an update edits the record's
  active version and a forget forgets the record, whichever version's id is
  given; a recall reads that one record. Pass `None` as the `memory_id`
  argument to name the record by `record_id` alone; a call that names
  neither raises `ValueError` before anything is sent. A call that names two
  different records is refused by the gateway (`-32602`, `data.kind`
  `memory_target_mismatch`), which arrives as the SDK's RPC error. Calls
  that pass `memory_id` as before are sent and answered as before.
- `runtime.mobs.standing(mob_id)` (`meta/mobs/standing`): whether a mob of
  the host is idle, busy, or not known to be either, as a `MobStanding`
  (`mob_id`, `standing`, `reason`, `causes`, `counts`, `composed`, and the
  properties `is_idle` and `known_standing`). `is_idle` is true for the word
  `idle` and for no other; an `unknown` names its `causes`. A standing word
  or a cause this SDK does not list is kept as it was sent and is never
  idle. `composed` (`MobStandingComposed`: `own_standing`, `own_causes`) is
  present when the host composed the answer over the mobs the mob's members
  own, and holds what the mob said by itself; its causes are not causes of
  the answer.
  `MOB_UNKNOWN_CAUSES` lists `members_not_visible`: the one cause of the
  answer a Console gives, for a loaded mob, a caller who is no administrator
  of its access configuration (`unknown`, no counts). New names:
  `MobStanding`, `MobStandingCounts`, `MobStandingComposed`, `MOB_STANDINGS`,
  `MOB_STANDING_REASONS`, `MOB_UNKNOWN_CAUSES`, `MOB_STANDING` and
  `supports_mob_standing`. The call needs a gateway that lists the feature
  capabilities `hosted_mobs` and `mob_standing` (a gateway of this release),
  as the
  stdio gateway does where it serves the hosting calls; without either the call raises
  `CapabilityUnavailableError` and sends nothing.
- `WorkGraphTargetsNotRead`: the `targets_not_read` member of a WorkGraph
  write's answer, typed. `workgraph_claim`, `workgraph_release`,
  `workgraph_close`, `workgraph_block`, `workgraph_add_evidence` and
  `workgraph_escalate_policy` return a `WorkGraphItem` whose new optional
  `targets_not_read` is set when the write committed and the item's
  finish-by target could not be read after it; `workgraph_goal_confirm` and
  `workgraph_goal_request_close` carry it on `WorkGraphGoalResult`. The item
  then has no `finish_by`, and that does not say it has none: read it with
  `workgraph_get`, and do not repeat the write. A gateway that does not
  answer the member leaves it `None`, and an item that is read never carries
  it.
- `MobStanding.members_standing` (`MobMembersStanding`: `standing`,
  `causes`, `members_read`, and the property `is_idle`): the standing of the
  members a Console caller's rules show it by the roster's own record, which
  a caller who is no administrator reads beside the mob's word, for a mob
  that is loaded and for one that is not, with the same answer (after a
  restart of the host, for a mob beside the launch mob, only once the mob
  has been loaded; the RPC reference names the limits). `busy` when
  one of them has work of its own, `idle` when each of them was read quiet
  in turn, `unknown` with `causes` when one could not be read. A member of
  which the record does not say who seated it is decided closed, so a
  caller under a deny keyed on a role, a label or an agent is not given its
  standing. It is `None` for the host, for an administrator and for a
  caller shown no member. A word this SDK does not list is kept as it
  was sent and is never idle. New name: `MobMembersStanding`.

- Urgent notices. `MetaRuntime.send(..., idempotency_key=..., notice="urgent")`
  makes a keyed send the operator's urgent notice: the member's next turn
  takes it before every other queued input. `IdentityAgentHandle.send` and
  `MobHandle.send_identity` take the same keyword. A notice needs a key and
  does not combine with `handling_mode="steer"`; both are refused with
  `ValueError` before any call. `input_facts(identity, session_id, input_id)`
  on the runtime and the mob handle, and `input_facts(session_id, input_id)`
  on the agent handle, read `meta/input_facts`: an `InputFactsResult` whose
  `facts` is `None` when the session holds no such input, and otherwise an
  `InputFacts` with the two facts `notice` and `acknowledged`, each an
  `InputFact` (`state`, `at`, `raw`). A state this SDK does not know is kept
  as sent, a fact the answer does not carry reads `not_known`, and an added
  member never fails the read. A gateway that does not advertise
  `meta/input_facts` would send a notice as ordinary work, so the notice is
  refused there with `CapabilityUnavailableError` before anything is sent.

### Changed

- `MetaRuntime.on_decision_notice(handler)`: with a stdio gateway of this
  release the handler is called for an open durable decision without a
  `MobHandle.decisions_list` call: once when the gateway's runtime opens the
  decision, or once when the connection starts for a decision already open.
  A question set a member asked (`kind` `ask_user.questions`) arrives this
  way; read it with `MobHandle.gating_questions`. That read returns it on a
  launch with a roster only: on a launch without one a set already in the
  store is still noticed and still listed by `decisions_list`, while
  `gating_questions` returns no set and `gating_answer` is refused, so such
  a notice is not a readable question. A list still writes its
  own notice, so a host with a handler that also lists is called with
  `held` twice for one decision. A `held` notice that arrives before a
  handler is registered is no longer dropped: the SDK keeps one per
  decision, for the newest 1024 decisions, and calls the handler with them
  when it registers; a `presented` notice is not kept. Register the handler
  from the runtime's running event loop: registered where no loop runs, it
  receives the kept notices only before the next notice that arrives. A
  host that registers no handler sees no change. See Changed and Upgrade
  notes in Meta's changelog.
- `DispatchInput.connector` accepts the keyword `idempotency_key` beside
  `correlation_id`, so a keyed connector input can be built with the helper.
  The helper builds what it is given and checks nothing; a dispatch that
  carries one of the two keys without the other is refused by the gateway,
  as before.
- `DeferredIdentity.reason` has a new value, `"mob_stopped"`: a candidate
  launch whose stored mob reads stopped defers every identity of its roster
  with it, since the roster was not weighed against a mob the candidate does
  not lift; the authoritative launch lifts the mob and applies the roster.
  The field is a string and a value the SDK does not know was always kept as
  sent, so no code changes; the docstring names the value. See Added and
  Fixed in Meta's changelog.

## 0.9.19

### Added

- Python identity results can be narrowed by their `outcome` string. For
  example, after `if state.outcome == "refused":`, mypy and pyright know
  that `state.refusal` is available on the result of `identities.operation()`.
  The other outcome strings narrow to their corresponding result types.

### Upgrade notes

- Type checkers can now report mistakes that a `str` annotation
  previously hid, such as comparing against an impossible outcome. The outcome
  strings, returned objects and behavior at run time are unchanged.

## 0.9.18

- `PersistedEvent` gains `mob_id` and `mob_incarnation` (both `None` by
  default). `mob_id` names the event's mob when the event is of a mob of
  the host other than the launch mob, or of a mob below such a mob;
  `mob_incarnation` is the incarnation of that mob the event came from,
  present where `mob_id` is. Both are `None` for an event of the launch
  mob and of every mob below it, which is every event of a host of one
  mob, and for an event an earlier gateway answers.

- `GatingOrigin` keeps `mob_id`: the mob the origin's member is in, when it
  is not the gateway's default mob; `None` for a member of the default mob,
  so an origin from an earlier gateway reads as before.

- `MetaRuntime.mob(mob_id)` returns the `MobHandle` of a mob of the host
  named by its id: the same class `mob_handle()` returns, with
  `handle.mob_id` set. Obtaining it sends nothing. Every call it makes
  carries `mob_id`: in each JSON-RPC request, in the multipart upload, and
  as `?mob_id=` on the two event stream URLs. A `mob_id` you pass to a
  method that takes one (the announcement methods, an `EventQuery`) is sent
  as given. `mob_handle()` is unchanged: its requests name no mob.

- A named handle needs the gateway's `mob_addressing` feature capability
  (`MOB_ADDRESSING`, `supports_mob_addressing`): an earlier gateway would
  ignore `mob_id` and answer for its own mob, so without the capability
  every call raises `CapabilityUnavailableError` and nothing else is sent.
  The capability is read once per started gateway; the default handle reads
  it only before an event query that names a mob.

- `MetaRuntime.mobs` (`MobsHandle`): `create(mob_config)`, `list()` and
  `get(mob_id)` call `meta/mobs/create`, `meta/mobs/list` and
  `meta/mobs/get`. They need the `hosted_mobs` feature capability
  (`HOSTED_MOBS`, `supports_hosted_mobs`) and ask the gateway on every call:
  the SDK keeps no list of mobs. An entry is a `HostedMob` (`mob_id`,
  `default`, `state`, and `provenance`, `failure`, `quarantine`, `revision`
  when sent; `revision` is what a redefine is made against, carried by `get`
  for a loaded mob and by the entry of a create, lifecycle or redefine
  answer).
  `HOSTED_MOB_STATES` is an open list: a state newer than the SDK is kept as
  its text, with `known_state` false.

- `MetaRuntime.mobs` also has `lifecycle(mob_id, action)` (`"stop"` or
  `"resume"`), `redefine(mob_id, mob_config, expected_revision)` and
  `destroy(mob_id)` for `meta/mobs/lifecycle`, `meta/mobs/redefine` and
  `meta/mobs/destroy`. They return `MobLifecycleResult` (the entry and, for a
  stop, the stop report), `MobRedefineResult` (the entry and a
  `MobRedefineReceipt`) and `MobDestroyResult` (the mob's id and the destroy
  report). Each names its mob itself: none has a default, and a call that
  lacks what the wire requires (a negative `expected_revision` among them)
  is refused before anything is sent, with a `TypeError` or a
  `ValueError`. A destroy of the launch's own mob raises
  `MobHostingRefusedError` (`default_mob`). An answer of a hosting call that
  the SDK cannot read (no entry, no id, a receipt without a member, a stop
  without its stop report, a report that is not an object) raises
  `ContractMismatchError`: the request was sent.

- `MobHostingRefusedError` (`MOB_HOSTING_REFUSED_CODE`, `-32059`) is the one
  refusal error of the hosting calls: `kind`, `mob_id`, `retryable`,
  `detail`, `details`, `known_kind`, and the `MobHostingRefusal` as
  `refusal`. `MOB_HOSTING_REFUSAL_KINDS` is the closed vocabulary
  (`mob_exists`, `invalid_mob_id`, `default_mob`, `mob_not_stopped`,
  `mob_busy`; only `mob_busy` is retryable); a kind
  newer than the SDK is still this error, with `known_kind` false. A mob the
  host does not have stays a plain `RpcError` (`-32602`, data `kind`
  `foreign_mob_target`).

- The callbacks `customize_build`, `after_create` and `compute_edges` read
  the top-level `mob_id` a host with more than one mob sends:
  `AgentBuildContext.mob_id`, `SessionCreatedContext.mob_id`, and `mob_id`
  in the context a topology provider is given. `None` (absent in the
  topology context) when the host names none, which is its own mob. The two
  new fields are keyword-only, so the contexts are built by position as
  before and a subclass may add fields without defaults. A `mob_id` that is
  not text is refused with `ContractMismatchError`.

- Changed for a host with more than one mob: the callback tools a customizer
  registers are kept per mob and identity, not per identity name, so a build
  of a member in one mob no longer releases the tools of the member with the
  same name in another. An SDK older than this keeps the earlier behaviour
  under such a host.

- `MobHandle.query_events` takes an optional `mob_id`: the mob whose events
  are read, sent as given, as `query_mob_events` takes it in its query.
  Without one the handle of a named mob sends its own id and the handle of
  the launch's own mob names no mob, as before. A query that names a mob
  first reads the gateway's `mob_addressing` feature capability, on the
  handle of the launch's own mob too: against a gateway that does not list
  it the call raises `CapabilityUnavailableError` and the query is not sent,
  because such a gateway would answer the query without an error and for
  its own mob. The keyword is new, so no earlier call changes:
  `query_events` could name no mob before, and `query_mob_events` and
  `subscribe_mob_events` with an `EventQuery.mob_id` are sent as before and
  read no capability.

- Compatibility of the mob on the customize callback, both ways. The
  gateway names the member's mob as `mob_id` beside `scope_id` in the params
  of `callback/agent_customizer/customize_build`, its launch mob included,
  and leaves it out for a build that has none. With an earlier gateway
  the callback names no mob: the key is the member name alone and a
  host observes no change. An earlier SDK ignores `mob_id`: on
  a gateway that hosts two mobs with a member of one name, the second mob's
  build of that name releases the first mob's customizer tools for it until
  the first mob builds it again (a call then fails with `no handler
  registered for tool`, never with another mob's handler); the remedy is
  this SDK. A `mob_id` that is the empty text is a mob of its own, and a
  `mob_id` inside the context object is not read. An `AgentBuildContext`
  the SDK builds for a named mob is not equal to one built without the mob.
  Nothing is stored, and neither side states the versions of the other it
  accepts, so no version pin moves.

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
  incarnation is not shown to the customizer: no public class changes.
  With an earlier gateway, which names none, a host observes no change.

## 0.9.17

- Added `Meta.builder().on_schedule_fire(name, handler)`: the handler for a
  host runnable, in place before `build()` first connects. A program that
  uses `build()` could register a handler only on the runtime it returns
  (`runtime.on_schedule_fire`), and the gateway can fire a schedule that is
  due at its start before that: the fire found no handler and the occurrence
  ended `delivery_failed`. A host that makes `MetaRuntime(config)` itself and
  registers before `connect()` had no such window. A handler given to the
  builder can run before `build()` returns, so it must not need the runtime
  object. A later call for one name replaces the earlier; a handler for a
  name `host_runnables()` does not declare raises `ValueError` at `build()`.
  `runtime.on_schedule_fire` is unchanged and still replaces or adds a
  handler afterwards. The installer's `schedule` runtime reference shows
  this method's source beside `host_runnables`. (The lost fire was shown by
  a run with the SDK's start held open; it was not seen in an unforced
  start.)
- A gateway start refused after the init request was accepted raises the
  refusal's own typed error (`CompositionProvenanceError`,
  `StorageResolutionError` or the typed RPC error) instead of
  `GatewayStartupCleanupError`; see Breaking in Meta's changelog.
  For this `meerkat_meta._transport.PersistentTransport`, the class
  `gateway_transport()` takes, gains the method `init_settled_failed()`,
  which the runtime calls when the init settles `failed`, so that the stop
  that follows makes no shutdown request. A subclass inherits it (the
  exported `AdoptedGatewayTransport` is one); a subclass must not define a
  method of that name for another purpose.
- `GatewayStartupCleanupError`'s message names the type of the startup
  failure it wraps ("gateway startup failed (CompositionProvenanceError) and
  the stop of its gateway transport ..."); it still formats nothing of the
  failure itself.

## 0.9.16

- Added `Meta.builder().max_sessions(n)`: the gateway's session limit, sent
  as `runtime_options.max_sessions` (16 by default when unset). Until now a
  Python host had no way to raise it. The value is a positive integer; zero,
  a negative number, a `bool` or a non-integer raises `ValueError`. A builder
  that does not call it sends the same `meta/init` parameters as before.
  Mirrors the TypeScript builder's `maxSessions(n)`.

## 0.9.15

- `MetaRuntime.compact_member(identity, *, floor_tokens=None, timeout=None)`
  calls `meta/compact_member`: the member's conversation is compacted now
  (the older turns summarized, the most recent ones kept) in one
  maintenance turn, at the cost of one model turn and two in-place rebuilds
  of the member.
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
  `applies_after_compaction`) takes effect with it.
  `floor_tokens` is the member's compaction threshold for that turn
  (gateway default 1024): a conversation shorter than it is left as it is,
  so check the result's `compaction_applied`. `timeout` (seconds, gateway
  default 60) is how long the gateway watches the turn; the call waits for
  the reply for `timeout` plus 30 seconds, whatever the transport's request
  timeout is, because the gateway holds the call past its deadline. Returns
  the gateway's result as a dict. A failure raises `RpcError` with
  `data["kind"]` (for example `compact_member_busy`,
  `compact_member_timeout`); a `timeout` that is not a finite number of at
  least one millisecond raises `ValueError` before any request.
- `MetaRuntime.identities` (`IdentitiesHandle`) calls the long-term agent
  host methods (`meta/identity/*`): `create`, `update`, `archive`,
  `unarchive`, `remove`, `adopt`, `withdraw`, `changes_hold`, `list`, `get`,
  `operation`, `directory` and `plan`. Requests are built from `AgentSpec`,
  `AgentSet`, `CreateAgents`, `UpdateAgent` and `AgentRef`
  (`meerkat_meta.identities`); every change takes a `request_id`. A change
  returns `IdentityDone`, `IdentityPendingDecision` or
  `IdentityPendingPreparation`; `operation` also answers `IdentityRefused`
  and `IdentityOperationUnknown`. Reads return `AgentPage`, `AgentRecord`,
  `AgentDirectoryPage` and `IdentityChangePlan`.
- `IdentityRefusedError` (`IDENTITY_REFUSED_CODE`, `-32058`) is the one
  refusal error of those calls: `kind`, `field`, `detail`, `retryable`,
  `details`, `known_kind`, and the `IdentityRefusal` as `refusal`.
  `IDENTITY_REFUSAL_KINDS` is the closed vocabulary (58 kinds); the suite
  fails when it differs from the gateway's. One of them is `owns_mobs`: an
  `archive` or a `remove` of an agent that still owns mobs it created is
  refused, with
  `details["count"]` (how many) and, for the host, `details["mobs"]` (their
  ids). `IDENTITY_OUTCOMES`,
  `INSTRUCTION_OUTCOME_KINDS`, `INSTRUCTION_NEXT_SESSION_REASONS` and
  `AGENT_SEATS` are closed too. A value newer than the SDK reaches the
  caller as its token; an outcome token the SDK cannot read raises
  `ContractMismatchError`.
- `MetaBuilder.identity_creation(policy)` sends the launch policy for
  changes of long-term agents as `runtime_options.identity_creation`,
  unchanged.
- `AgentSpec` and `AgentSet` take `addressability` (`addressable`,
  `internal_only`) and `runtime_mode_override` (`autonomous_host`,
  `turn_driven`); `AgentSummary` and `AgentRecord` read both back, each
  `None` when it is the default.
- `AgentOutcome.schedules` and `IdentityChangePlan.schedules`
  (`SchedulesFollowed`, `ScheduleRef`): how the schedules that target an
  agent stand after its archive, unarchive or removal, on the first
  answer of the change, and the list a planned change would answer. A
  replay of the request and an `operation` read state none. The list is
  the host's (the stdio gateway gives it); an answer told without it, as
  an agent and a Console caller without `runtime.admin` are answered,
  reads as an empty `schedules` with its `count` kept.
- `IdentitiesHandle.settle_preparation(name, request_id=...)` calls
  `meta/identity/settle_preparation`: the host has prepared an agent whose
  create answered `IdentityPendingPreparation`.
- `IdentityStatus.roster_listing_superseded`: `True` when the host's
  roster lists a name whose agent is served from its record.
- `AgentSummary`, `AgentRecord`, `DirectoryPeer` and `IdentityChangePlan`
  read `roster_listing_superseded` too, on `get`, `list`, `directory` and
  `plan`; the gateway writes it only when it is so.
- `IdentityStatus.archived` and `IdentityStatus.preparation_pending`:
  `True` while the agent is archived, and while it waits for its host's
  preparation. The gateway writes each only when it is so.
- `MobHandle.wire_cross_mob` wires two members of two mobs so that each
  can send the other ordinary peer messages. When both `peer_info` answers
  carry `dialable_address` (two gateways whose members have socket
  endpoints), each side is wired by the other member's dialable address and
  its own key (`pubkey_b64`); otherwise by the in-process address with no
  key, which a gateway from 0.9.15 resolves for a member of its own process
  and refuses in plain words for any other. Through 0.9.14 the helper
  passed no key and the first `wire_local` was refused. `peer_info` returns
  the gateway's new `pubkey_b64` and `dialable_address` as they come.
- `MetaBuilder.member_comms_tcp(address="127.0.0.1:0")` gives the locally
  hosted mob members signed TCP comms endpoints
  (`runtime_options.member_comms_address`), the TypeScript
  `memberCommsTcp` twin: every `MetaRuntime` starts its own gateway
  process, so `wire_cross_mob` between two runtimes needs it on both.
- The `wire_local` and `wire_cross_mob` docstrings no longer tell a
  cross-process caller to pass the gateway key of `peer_pubkey`: a
  descriptor carries the member's key from `peer_info`.
- `MobHandle.wire_cross_mob` called again for a pair that is already
  wired with the same endpoints changes nothing. It reads the local
  member once before it wires (`get_member`), and a refused second side
  no longer undoes a first side that was wired before the call. A side
  that is wired to that peer with another endpoint is refused by the
  gateway in plain words (a wire is never replaced): call `unwire_local`
  on both sides, each with the other member's current `peer_info`, then
  wire again.

- Limits, now in the `wire_cross_mob` and `member_comms_tcp` docstrings: a
  wire between two gateways survives a gateway restart on persistent state
  only when each wired member's `dialable_address` is the same after the
  restart (the default port `0` is for a mob that does not outlive its
  process); the way to wire such a member again (`respawn_member`,
  `unwire_local` on both sides with current `peer_info`,
  `wire_cross_mob`); with member socket endpoints, one member per gateway
  today.
- A 0.9.15 client against a 0.9.14 gateway was exercised in one keyless run
  only (the Meta Python SDK's own tests that start a real gateway without a
  provider key, against a gateway built at the 0.9.14 commit); no other
  client and no 0.9.14 runtime was exercised. Of the tests in that run that
  start a real gateway, the five that existed at 0.9.14 and need no provider
  key passed; the failures were in tests new in 0.9.15 (the identity methods
  and cross-mob delivery between gateways) or in tests that need a provider
  key. The methods for agents created at run time (meta/identity) need a
  0.9.15 gateway: upgrade the gateway before the SDKs that call them.
- `MobHandle.subscribe_agent` and `subscribe_mob` deliver each event when
  it arrives, and so do the event routes of the ASGI app (`runtime.asgi()`:
  `GET /agents/<id>/events` and `GET /mob/events`). The SDK read the
  gateway's event stream in blocks of 4096 bytes and waited for each block
  to fill, so it handed nothing on until that many bytes had arrived. A
  short run showed no event at all; a longer run showed its first events
  and not its last, usually `run_completed`, until later activity on the
  stream; and the ASGI routes could get no response at all, because their
  response starts with the first event. The stream is now read as it
  arrives. The gateway and the TypeScript SDK were not affected. Affects
  every release of the Python SDK `meerkat-meta`, 0.9.0 through 0.9.14 (read
  from the released sources; confirmed by a run on 0.9.14). For what to do
  on an affected release, see the known issue on the Meta 0.9.14 release
  page: https://github.com/lukacf/meerkat/releases/tag/meta-v0.9.14
- `MobHandle.gating_questions()` lists the open question sets agents asked
  with `ask_user` (`meta/gating/questions`) as `GatingQuestionSet`
  (`GatingQuestion`, `GatingQuestionChoice`). `MobHandle.gating_answer(
  pending_id, *, approver_id, presented_digest, answers)` answers one and
  `MobHandle.gating_dismiss(pending_id, *, approver_id, presented_digest)`
  dismisses one, both through `meta/gating/decide`; they return a
  `GatingQuestionSetResult` (`outcome`: `answered` or `dismissed`). An answer
  is a `GatingQuestionAnswer` (`.choice(...)`, or `.free_text(...)` where the
  question allows it) or its wire form; `gating_answer` raises `ValueError`
  without at least one. `gating_pending()` does not list question sets.

- A type checker now sees what `MetaBuilder.build()` returns. Its annotation
  named `MetaRuntime` without importing it for type checkers, so the result
  of `await Meta.builder()....build()` was unknown to pyright and mypy and
  no call on the runtime was checked, although the package is typed
  (`py.typed`). The same held for the return or parameter types of twelve
  `MobHandle` methods: `query_events`, `query_mob_events`,
  `subscribe_mob_events`, `member_status`, `spawn_helper`, `fork_helper`,
  `attach_session`, `flow_status`, `list_runs`, `collect_completed`,
  `wait_one` and `wait_all`. Nothing changes at run time. Code that was
  never checked is checked now, so a type checker can report errors it
  did not report before. Present in 0.9.14 as well (read from the released
  source).

## 0.9.14

No SDK API changes; released with Meta 0.9.14.

## 0.9.13

No SDK API changes; released with Meta 0.9.13.

## 0.9.12

- `MetaRuntime.grant_tool` returns the gateway's `applies` beside the
  grant (whether it applies to the member's running build: `now`,
  `not_mounted` or `at_next_build`), and `list_tool_grants` the member's
  `gate` (`running` and `next_build`), now that the gateway answers them;
  both are advisory, and the docstrings name them. An older gateway leaves
  them out.
- `ErrorEvent.from_dict` words a `lifecycle_effect_failed` event whose
  `cause` is `budget_busy` as a side effect that did not run ("the
  compaction_harvest of ... did not run: ...", or "... did not run after N
  failed attempts: ..." when attempts failed before it): the realm's agent
  memory background budget did not admit its run within its wait.
  `context["cause"]` carries the cause; an event without one reads as
  before.
- `MobHandle.gating_withdraw(pending_id, reason=None)` calls
  `meta/gating/withdraw` and returns `GatingWithdrawResult`: the host
  withdraws a pending request it minted, with no decision. An escalated
  request is followed to its live successor; `pending_id` names the id
  withdrawn.

## 0.9.11

- `MetaRuntime.grant_tool(identity, *, tool=None, family=None,
  duration_ms=None, expires_at_ms=None, reason=None, decision_ref=None)`,
  `revoke_tool_grant(grant_id, *, reason=None)`,
  `list_tool_grants(identity, *, include_ended=False)` and
  `tool_grant_audit(identity, *, after_sequence=None, limit=None)` call
  `meta/tool_grants/{grant, revoke, list, audit}`: the scoped tool grants of
  the identities a gateway serves. A grant names exactly one of `tool` and
  `family` (a `ValueError` otherwise, nothing sent). A refused request
  raises `ToolGrantRequestRefusedError` (`refusal`, `refusal_kind`; the
  constants `TOOL_GRANT_REQUEST_REFUSED_KIND` and the closed
  `TOOL_GRANT_REQUEST_REFUSAL_KINDS`).
- `MetaRuntime.realm_mcp_servers()`,
  `realm_mcp_install(server, *, expected_generation)`,
  `realm_mcp_set_secret(server, env, value)` and
  `realm_mcp_remove_secret(server, env, *, removal="current")` call the stdio
  gateway's `meta/realm_mcp/{servers, install, set_secret, remove_secret}`.
  A removal other than `"current"` or `"obsolete"` is a `ValueError`, nothing
  sent. The outcomes raise `RealmMcpRefusedError` (`refusal`, `refusal_kind`;
  the closed `REALM_MCP_REFUSAL_KINDS`), `RealmMcpUnavailableError` (a
  `CapabilityUnavailableError`) and `RealmMcpOutcomeUnknownError`; a secret
  value appears in none of them and in no log record.
- `ToolCallRequester` and `RequesterPrincipal`: the original requester of the
  run a callback serves, which the gateway names on `callback/call_tool` and
  `callback/job/start`. A tool handler that declares a `requester` parameter
  receives it (`None` when the run has none); a handler without the
  parameter is called as before. `DetachedJobContext.requester` is the
  requester of the run that submitted the job. `ToolCallRequester.from_wire`
  reads it as the runtime's grammar does, and a malformed value is `None`, so
  a person-scoped tool fails closed. A tool that acts in one person's name
  compares `requester.direct_principal` with its owner's principal (`kind`,
  `id` and `trust_domain_id`).

- Durable decisions: `MobHandle.decisions_list(kind=, phase=, approver_id=,
  requester=, after=, limit=)`, `decisions_get(decision_id,
  include_request=False)`, `decisions_rendering(decision_id,
  max_part_bytes=None)`, `decisions_present(decision_id, presentation)`,
  `decisions_withdraw(decision_id)` and `decisions_decide(decision_id, *,
  approve, presented_digest, reason=None, attestation=None)` call the
  gateway's `meta/decisions/*` methods. `DecisionAttestation(ingress,
  subject, scope, event_ref, observed_at_ms, presentation=None)` carries a
  declared ingress's attestation of the person who decided.
  `MetaRuntime.on_decision_notice(handler)` receives each
  `meta/decisions/notice`, and `MetaBuilder.decision_ingresses([...])`
  declares the ingresses as `runtime_options.decisions`.
- A decide called while the SDK serves a host tool callback raises
  `DecideInsideToolCallbackError` (`DECIDE_INSIDE_TOOL_CALLBACK_KIND`,
  `"decide_inside_tool_callback"`) and sends nothing.

- `MetaRuntime.set_instruction(namespace, key, revision, body, target, *,
  content_sha256=None)`, `MetaRuntime.revoke_instruction(namespace, key,
  revision)` and `MetaRuntime.instruction_status(*, namespace, key,
  identity, profile, offset, limit)` call `meta/set_instruction`,
  `meta/revoke_instruction` and `meta/instruction_status`: operator
  instructions for the members of the gateway's mob, by slot and revision,
  for every member (`{"kind": "mob"}`), one profile (`{"kind": "profile",
  "profile": ...}`) or one identity (`{"kind": "member", "identity": ...}`).
  The results are the gateway's, unchanged; a refusal raises `RpcError`
  with `data["instruction_set_code"]`.
- `MetaRuntime.activate_member_instruction` is deprecated in favour of
  `set_instruction` in the docs; it keeps working.

- `ErrorEvent.from_dict`: the message of a `lifecycle_effect_failed` event
  of the `compaction_harvest` effect (the harvest of the compactions a
  retired session holds failed) does not say the effect is not run again:
  its error says whether a fallback harvest follows.

## 0.9.10

No SDK API changes; released with Meta 0.9.10.

## 0.9.9

- `MetaRuntime.prune_member_system_rows(identity, remove, *,
  retire_superseded_activation_bodies=False, expected_parent_revision=None,
  note=None)` calls `meta/prune_member_system_rows`: it removes the
  ordinary System rows the host names from a member's current session, each
  by its index and content digest as a member history read showed it,
  without waking the member. A refused row raises
  `SystemRowPruneRefusedError` (`index`, `cause`; the constants
  `SYSTEM_ROW_PRUNE_REFUSED_KIND` and the closed
  `SYSTEM_ROW_PRUNE_REFUSAL_CAUSES`), and a stale
  `expected_parent_revision` raises `TranscriptRevisionConflictError`
  (`expected`, `actual`; `TRANSCRIPT_REVISION_CONFLICT_KIND`).
- `ErrorCategory.LIFECYCLE_EFFECT_FAILED` and
  `ErrorCategory.LIFECYCLE_PROJECTION_OFF`, with their messages: a lifecycle
  side effect of an identity (`after_create`, an exit interview, a
  distillation) that failed every attempt it was allowed, and an identity
  runtime whose session bridge cannot read what its lifecycle projection
  reads, so no lifecycle side effect runs. Neither is a resolution.

## 0.9.7

- Breaking (behaviour-only): a transport given to
  `MetaRuntime(config, transport)` is now started and initialized by
  `connect()` when a gateway is configured, instead of being replaced by a
  spawn of `gateway()`, as in the TypeScript SDK; an `AdoptedGatewayTransport`
  given there is used even without `gateway()`. One that was already started
  or stopped raises `GatewayTransportConflictError` at connect. With a
  gateway configured, one that is not a `PersistentTransport` raises
  `TypeError` at connect, where it was ignored before.
- `AdoptedGatewayTransport(child, *, timeout=60.0)` runs the gateway over a
  child the host started and keeps. `AdoptedGatewayChild(input, output,
  request_retirement, wait_process)` is what the host hands over: the
  child's stdin and stdout streams (raw unbuffered ones, which the transport
  buffers itself, or buffered ones), a non-blocking retirement request, and a
  bounded wait (0 to 60 s, `TimeoutError` while pending) for the child's
  exit code. `MetaBuilder.gateway_transport(transport_or_factory)` uses it,
  and the SDK then never spawns, even with `gateway()` set. Only `start()`
  hands the child over; a request before it is refused. From the hand-off an
  exit watcher thread is the only caller of `wait_process`, so an exit while
  a process the child started holds its stdout fails waiters promptly. The
  transport's `stop()` is synchronous, for a worker thread, and refuses an
  event-loop thread with `TransportError`. It bounds the protocol shutdown by
  the shutdown horizon, then requests the retirement once per child, waits
  for the exit, and raises `GatewayChildPendingError` (`child_exit` pending)
  when the exit is not observed in time. `start_failure`
  (`GatewayStartFailure`), `child_exit` (`GatewayChildExit`) and
  `reader_completed` report the native terminal failure, the child's exit
  and the SDK reader's completion apart. `GatewayTransportConflictError` (a
  `ValueError`) refuses a transport that was already started or stopped, and
  a builder transport given together with a constructor transport (the
  TypeScript factory takes precedence instead).

## 0.9.6

- `MetaBuilder.provider_credentials_root(path)` sends
  `runtime_options.provider_credentials_root`: the gateway keeps every agent's
  provider credentials in that directory, an absolute path it opens once at
  init, instead of the process default `<config dir>/meerkat/credentials`,
  which every process of the OS user shares. Sent only when set; an empty
  path raises `ValueError`.
- `IdentityBootstrapStatus.deferred` lists the identities a candidate
  (non-authoritative) launch left to the authoritative launch, each a
  `DeferredIdentity` (`identity`, and `reason`: `"first_boot_fresh"`,
  `"create_member"`, `"move_role"`, `"fresh_session"` or `"resume_member"`;
  a newer reason is kept as sent), and `IdentityBootstrapCounts.deferred`
  counts them. They are not in `identities` and count neither as broken nor
  against `ready`. Both are empty or `0` on every other launch and from an
  older gateway, and `to_dict` writes them only when set.
- `ReconcileEdgesReport.applied` is `False` for a candidate launch's dry run
  of `meta/reconcile_edges`, where nothing was wired, unwired or pruned and
  the edge lists name what would be; it is `True` otherwise, also when the
  gateway omits it.
- A candidate launch refuses the methods that would change state with
  `-32047` and `data.kind` `"candidate_launch"`, which the SDK raises as
  `AnnouncementRefusedError` with `kind == "candidate_launch"`, as for any
  `-32047`.
- An identity whose live member Core holds Broken reads `"broken"` too, with
  its `agent_runtime_id` set and no `wake_refusal` (`IdentityStatus` says so).
- `MetaBuilder.native_realm(realm_id, *, context_root, state_root,
  user_config_root)` sends `runtime_options.native_realm`, and
  `MetaBuilder.member_auth_binding(binding)` sends
  `runtime_options.member_auth_binding`: the gateway builds every agent from
  that native realm's effective configuration, and every member with that
  binding, both checked at init. `AuthBindingRef(realm, binding, profile=None,
  origin=None)` and `NativeRealm` are their typed values, each with
  `to_wire()` and `from_wire()`; an `origin` other than `"configured"`
  (`CONFIGURED_AUTH_BINDING_ORIGIN`) or an empty field raises `ValueError`,
  and `member_auth_binding` takes only an `AuthBindingRef` (`TypeError`
  otherwise). Each is sent only when set.
- `MetaBuilder.member_restore(restore)` sends `runtime_options.member_restore`
  (`"on_demand"`, `"on_demand_verified"` or `"eager"`): how the mob
  materializes its seated members at start. Sent only when set; a gateway
  older than this option refuses it.
- `MobHandle.identity_warm(identity)` calls `meta/identity/warm` and returns
  `IdentityWarmResult` (`identity`, `session_id`, `tools`, `record_revision`,
  `published_at_ms`). `IdentityResolvedToolsResult` gains `tools_source`
  (`TOOLS_SOURCE_LIVE`, `TOOLS_SOURCE_RECORDED`,
  `TOOLS_SOURCE_NO_BUILD_RECORDED`; a value this SDK does not know is kept as
  its raw string), and `record_revision` and `published_at_ms` for a recorded
  answer. `record_revision` counts the writes of the identity's tool record;
  it is not the identity's generation.

## 0.9.5

- Breaking: a tool's output moves from `ToolExecutionCompleted` to
  `ToolResultReceived`, following the gateway, which sends it once, on
  `tool_result_received`. `ToolResultReceived` gains `result`, its last field,
  and `ToolExecutionCompleted` no longer has it, so a positional pattern on
  `ToolExecutionCompleted` loses its `result` slot. Its later slots move up
  one: a 3-slot positional pattern now binds `is_error` where it bound
  `result`, without an error. Read a tool's output from the result event for
  the same `id`. An event from an older gateway still parses: a completion's
  `result` is ignored, and a result event without one reads `""`. Upgrade the
  SDK together with the gateway: a 0.9.4 SDK against a 0.9.5 gateway reads an
  empty `result` on the completion and loses the output.
- `LiveChannelHandle` and `PendingLiveChannelHandle` carry `advisories`, a
  tuple of what the live open went ahead without, empty when the gateway
  reported nothing. `"staged_prompt_refused"` means a run-start hook refused
  the member's staged create-time prompt, which stays staged for its first
  text turn. An advisory this SDK does not know is kept as the string the
  gateway sent; a field that is not a list of non-empty strings raises
  `ValueError`. `to_dict` writes the key only when it is not empty.
- `MobHandle.schedule_tools()` returns `ScheduleToolsResult`, the definitions
  of Meerkat's durable schedule tools from `meta/schedule/tools`: one
  `ScheduleToolDefinition` (`name`, `description`, `input_schema`) per tool.
  It raises `ValueError` on a malformed result.
- Mob announcements on `MobHandle`: `announce`, `announcement_get`,
  `announcement_subscription_{put,pause,resume,cancel,get,list}`,
  `announcement_delivery_{list,observe,reconcile}`,
  `announcement_source_{put,pause,resume,end,get,list,advance,record_failure}`
  and `announcement_audit_list`, one per `meta/mob_announcements/*` method.
  They return frozen result types (`AnnounceResult`, `Announcement`,
  `AnnouncementSubscription`, `AnnouncementBatch`, `AnnouncementSource`,
  `SourceAdvanceResult`, `AnnouncementAuditEntry`, ...) whose states, phases,
  statuses, outcomes, actions and kinds stay plain strings, so a newer
  gateway's value passes through; an announcer or route kind this SDK does
  not know keeps its object as `raw`. Optional parameters are sent only when
  set.
- `AnnouncementSourceView.source` is typed `AnnouncementSource | None`:
  `sources/get` answers `{"source": null}` for an id the mob does not have,
  so check it before use. The type is new in this release, so no earlier
  code relies on it being set.
- `MetaBuilder.mob_announcements(config=True)` sets
  `runtime_options.mob_announcements`: `{"enabled": true}` for `True`, a
  mapping unchanged.
- Typed refusals `MobAnnouncementsUnavailableError` (`-32044`),
  `AnnouncementConflictError` (`-32045`), `AnnouncementFrontierError`
  (`-32046`), `AnnouncementRefusedError` (`-32047`) and
  `AnnouncementNotFoundError` (`-32048`), with their `*_CODE` constants and
  the refusal's `kind`; a kind this SDK does not know keeps its code's class.
  A source's `stale_revision` raises `SourceStaleRevisionError`
  (`current_revision`, `current_version`, `generation`, `cursor`) and a moved
  cursor `SourceVersionConflictError` (`current_version`, `cursor`, `state`,
  `revision`), both `AnnouncementConflictError`s. A source method on a
  gateway without sources raises `RpcError` `-32601` saying "Meta does not
  support sources".
- `CapabilitiesResult.mob_announcements` (`MobAnnouncementsCapability`:
  `sources`, `local_delivery`, `local_delivery_kind`, `governed_admission`),
  `None` when mob announcements are disabled or the gateway does not report
  it, and `supports_announcement_sources(capabilities)`, true when
  `feature_capabilities` lists `mob_announcements.sources.v1`
  (`MOB_ANNOUNCEMENT_SOURCES_V1`).
- Delivery handling on `MobHandle`: `announcement_delivery_redeliver` and
  `announcement_delivery_dismiss(operation_id, batch_id)`, for
  `deliveries/redeliver` and `deliveries/dismiss`, return the batch's
  `AnnouncementBatchHandling` (`state`, `cause`, `redelivered`, `held`,
  `dismissed`, `read_at_ms`). A batch that holds nothing for an operator
  raises `AnnouncementRefusedError` with the kind `not_held`.
- `AnnouncementBatch.handling` is an `AnnouncementBatchHandling` instead of
  a dict, and `AnnouncementDeliveryObservation` gains `handling`. Both are
  `None` until the batch is admitted, and the state stays a plain string.
  The types are new in this release, so no earlier code relies on the
  dict.
- `AnnouncementAuditEntry.source_id` and `generation` are `None` for an
  entry of a plain announcement. The audit now also counts holds,
  redeliveries (`redelivered`) and dismissals (`dismissed`) of items
  whose turn ended unhandled (the reason `unhandled`), with or without a
  source.
- Mob announcement health on `MobHandle`: `announcement_member_get`,
  `announcement_member_list` and `announcement_escalations_list`, for
  `members/get`, `members/list` and `escalations/list`, and `escalated` on
  `announcement_source_list`. They return `AnnouncementMemberView`
  (`member`, `backlog` as `AnnouncementMemberBacklog`, `marker`,
  `escalations`) and `AnnouncementEscalationsPage` (`next`, and `events` of
  `AnnouncementEscalationEvent` or, with `open=True`, `escalations` of
  `AnnouncementEscalation`). Causes, events, evidence and subject kinds stay
  plain strings, and a subject is kept as sent.
- `AnnouncementSourceHealth` gains `escalations`, `quiet_monitoring`,
  `empty_coverage_monitoring` and `runner_scheduled_here`.
  `runner_scheduled_here` is `None` for a source without a runner, or from a
  gateway that does not report it.
- `StatusResult.mob_announcements` (`MobAnnouncementsStatus`: `sources`,
  `members`, `open_escalations`, `last_event_cursor`) is `None` in three
  cases: mob announcements are disabled, their database could not be read,
  or the gateway does not report it.
- `ErrorCategory.MOB_ANNOUNCEMENT_ESCALATED` and
  `ErrorCategory.MOB_ANNOUNCEMENT_ESCALATION_RESOLVED`, with their messages.
  The resolution is in `RESOLUTION_ERROR_CATEGORIES`, so
  `ErrorEvent.is_resolution` is true for it.
- Declarations and role templates on `MobHandle`:
  - `announcement_declarations_apply(declarations=None, *, revision=None)`
    and `announcement_declarations_get()`, for `declarations/apply` and
    `declarations/get`, return `AnnouncementDeclarationsView` (`revision`,
    `digest`, and `records` of `AnnouncementDeclarationRecord`).
  - `announcement_role_template_put(operation_id, template_id, members,
    topics, *, mobs=None, expected_revision=None)` sends
    `subscriptions/put` with `members` (`{"mob_id", "role"}` or an
    `AnnouncementRoleSelector`) and returns `AnnouncementRoleTemplate`.
  - The refusals `declaration_rollback`, `declaration_digest_conflict`,
    `role_template_limit` and `subscription_id_taken` keep
    `AnnouncementRefusedError`.
- `AnnouncementSubscriptionChange.subscription` is
  `AnnouncementSubscription | None`: the subscription verbs on a role
  template's id answer `template` and `children` instead.
  `AnnouncementSubscriptionView` gains `template`. The type is new in
  this release, so no earlier code relies on `subscription` being set.
- `announcement_subscription_put` takes `delivery`
  (`{"await_handling": bool}`), sent only when set: whether the member's
  next batch waits until the turn of its previous one has ended.
  `AnnouncementSubscription` gains `delivery` and `await_handling`, `None`
  when the subscription did not set them.
- `AnnouncementMemberView.handling` (`AnnouncementMemberHandling`:
  `pending`, `handled`, `handled_unverified`, `unhandled`, `held`,
  `oldest_unhandled_at_ms`) is `None` from a gateway that does not report
  it. `MobAnnouncementsStatus.handling` counts admitted batches by handling,
  and is empty from such a gateway. The escalation causes `unhandled` and
  `handled_unverified` read as sent.
- `announcement_role_template_put` takes `delivery`
  (`{"await_handling": bool}`), sent only when set: every child's delivery.
  `AnnouncementRoleTemplate` gains `delivery` and `await_handling`, `None`
  when the template did not set them.
- `MobHandle.run_flow(flow_id, params, *, role_targets=None)` binds every
  role the flow's steps use to existing members, for example
  `{"reviewer": ["rev-a1", "rev-a2"]}`; each step then dispatches only to the
  bound members of its role. Before sending, it reads `meta/capabilities` and
  raises `CapabilityUnavailableError` when the gateway does not list
  `flow_role_targets` (`FLOW_ROLE_TARGETS`, `supports_flow_role_targets`),
  since an older gateway would run the flow role-wide. A binding the mob
  refuses raises `FlowRoleTargetsRefusedError` (`flow_id`, `refusal`,
  `refusal_kind`; kinds in `FLOW_ROLE_TARGET_REFUSAL_KINDS`). When the result
  does not echo the binding, it cancels the run and raises
  `FlowRoleTargetsNotAppliedError` (`run_id`, `requested`, `echoed`,
  `cancel_error`). `MobRun.role_targets` and `MobRunSnapshot.role_targets`
  carry a run's binding, `None` for a role-wide run.
- `MobHandle.run_flow(..., idempotency_key=None)` admits the run once under
  a caller key: a replay with the same key, `params` and `role_targets`
  returns the same run, and other params or another binding under the key
  raise `FlowRunIdempotencyConflictError` (`run_id`, `flow_id`;
  `FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND`). It raises
  `CapabilityUnavailableError` before calling a gateway that does not list
  `flow_run_idempotency_key` (`FLOW_RUN_IDEMPOTENCY_KEY`,
  `supports_flow_run_idempotency_key`).
- Keyed sends: `MetaRuntime.send(identity, content, idempotency_key=...)` and
  `MetaRuntime.agent(identity).send(content, idempotency_key=...)` commit the
  content as a member continuation under the key and return a
  `KeyedSendResult` (`delivery_id`, `committed_at_ms`, `status`). A retry
  under the same key returns the first receipt with the delivery's current
  status, after a respawn, reset or gateway restart too; other content under
  the key is refused (`data.kind` `input_idempotency_conflict`). Keys never
  expire. A key does not combine with `track_turn` or `expected_spec_digest`
  (`ValueError`), and it raises `CapabilityUnavailableError` before sending
  when the gateway does not advertise `meta/send_status`, since an older
  gateway would ignore the key. `MetaRuntime.send_status(identity,
  session_id, input_id)` and `MetaRuntime.agent(identity).send_status(
  session_id, input_id)` return a `SendStatusResult`, whose `state` is `None`
  when the session holds no such input.
- Keyed steers: `MetaRuntime.send(identity, content, idempotency_key=...,
  handling_mode="steer")` and the agent handle's `send` commit the content as
  a steer under the key: it joins the identity's running turn at its next
  boundary, or starts a turn when the identity is idle. `handling_mode` is
  `"queue"` (the default) or `"steer"`; a steer needs a key, and an unkeyed
  `"queue"` sends as before. A replay of the key in another mode is refused
  as other content is. A steer raises
  `CapabilityUnavailableError` before sending when the gateway does not list
  the `keyed_send_handling_mode` feature capability, since an older gateway
  would ignore the mode and queue.
- `MetaRuntime.gateway_shutdown_horizon_ms` is the shutdown horizon the
  gateway advertised in `meta/init`, as the transport accepted it, in
  milliseconds; the transport exposes it as `advertised_shutdown_horizon_ms`.
  It is `None` before `meta/init`, or when the gateway advertised no valid
  horizon and the transport waits its own default, and a replacement gateway
  process never inherits an earlier value. A process that supervises an
  application can use it to size its stop window.
- `MetaBuilder.shutdown_in_flight_drain_ms(window_ms)` sends the `meta/init`
  parameter `shutdown_in_flight_drain_ms`: on the SDK's shutdown handshake or
  a SIGTERM, the gateway lets its members' in-flight turns finish for up to
  the window before it shuts down. The gateway's advertised shutdown horizon
  grows by the window plus 10 seconds, and the transport waits that much
  longer on close. 0, the default, drains nothing; the most is 300000.

### Fixed

- An identity customizer's `after_create` gets the context the gateway
  sends: the model, labels and system prompt beside the identity and the
  session. It read a nested `context` object, which the gateway does not
  send, and passed an empty context; a nested object is still read when one
  is present.
- The SSE reader behind the agent and mob event streams (`parse_sse_stream`)
  decodes each complete line as UTF-8 instead of decoding each network chunk
  with replacement, so a multi-byte character that a chunk boundary split no
  longer arrives as U+FFFD. Bytes that are not UTF-8, and a stream that ends
  inside a character, raise `TransportError` (caused by the decode error)
  instead of being replaced with U+FFFD.

## 0.9.4

- `MemberReloadRequiredError` (an `RpcError`), with
  `MEMBER_RELOAD_REQUIRED_CODE` (`-32029`) and `MEMBER_RELOAD_REQUIRED_KIND`
  (`"mob_member_reload_required"`): `MobHandle.force_cancel_member` raises it
  for a member whose runtime registration must be reloaded, when the refusal
  carries both the code and the kind. It has `member_id`, `reason` and
  `required_action` (`"reload_member_registration"`), each `None` when the
  gateway sent no such field. Any other `-32029` stays a plain `RpcError`.
- `MobHandle.force_cancel_member` raises meerkat's typed mob refusal: an
  unknown member now arrives as an `RpcError` with code `-32602` (`mob member
  not found: <id>`) instead of `-32000`.

### Fixed

- A request waiting on a gateway process that exits while a process it
  started still holds the gateway's stdout fails with
  `GatewayChildEndedError` (its `exit_code` set) about a second after the
  exit, instead of waiting out its request timeout (60 seconds by default)
  or, for the shutdown handshake, the gateway's whole shutdown horizon.

## 0.9.3

- Breaking: the draft results of `meta/mobpacks/list`, `create`, `save`,
  `undo`, `redo` and `delete` type `rows` as the new `MobpackDraftSummary`
  (id, name, version, stage, trigger, source, description, revision, etag,
  `updated_at_unix_ms`, `can_undo` and `can_redo`): Meta lists drafts
  without their documents. A write's `row` is still a whole
  `MobpackDraftRow`; `meta/mobpacks/get` returns a draft's document.
- `MobpackDraftSaveResult`, `MobpackDraftHistoryResult` and
  `MobpackDraftDeleteResult` carry `durability_warning`, set when Meta wrote
  the draft store but could not sync its directory: the write took effect
  and may not survive a crash.
- `MobHandle.spawn_helper` and `MobHandle.fork_helper` take
  `transport_timeout` (seconds): how long the call waits for the helper's
  result. It defaults to the transport's request timeout (60 seconds) and is
  not sent to the gateway. When it runs out the helper's outcome is unknown
  and it may still be running: reconcile it before any retry. A retry under a
  fresh `agent_identity` starts another helper (it neither cancels nor
  deduplicates the first); one under the same identity queues behind the
  first on identity-first gateways.
- Test doubles that replace the private `MetaRuntime._rpc` must accept the
  `transport_timeout` keyword: `spawn_helper` and `fork_helper` now always
  pass it (`None` when unset).

### Fixed

- A gateway whose stdout closes while `meta/init` is in flight (it exits, or
  writes a fail-closed init refusal and exits) no longer leaves asyncio
  logging "Future exception was never retrieved" with a
  `TransportReaderFailedError`. Closing the init watch retires its
  settlement future on the host loop; the caller's typed error is unchanged.
- A request timeout longer than `threading.TIMEOUT_MAX` is refused before the
  request is written: the call raises `ValueError`, and `connect()` with such a
  `gateway_init_timeout` raises `TransportError` caused by it, sending no
  `meta/init`. The transport used to write the request and only then fail its
  wait with `OverflowError`, so the gateway ran the call with nobody waiting
  for the reply.

## 0.9.2

- No SDK API changes; released with Meta 0.9.2 on Meerkat 0.9.2.

## 0.9.1

- `MetaBuilder.gating("")` and `MetaBuilder.access_control("")` raise a
  `ValueError` that says an empty path no longer switches the feature off and
  names how to keep it off: do not call the method, and keep nothing at
  `config/gating.toml` / `config/access.toml` under the working directory.

## 0.9.0

- Breaking (access control): `MetaBuilder.access_control(path)` now needs
  an existing, valid access file. The gateway refuses to start with a
  missing path, a directory, or an unreadable or invalid file instead of
  starting with access control disabled, and an explicit empty path raises
  `ValueError`. A configuration that names no admin grants administration
  to nobody; name the first admin in the file. Omitting the call leaves
  access control off only when nothing is at the conventional
  `config/access.toml` (a missing or dangling parent directory counts as
  nothing there). Discovery now forwards any other entry there (even a
  directory or a dangling `access.toml` link) and any lookup error other than
  "not found", and the gateway's strict loader refuses initialization when
  it cannot open, read, parse or validate the file. The loader does not check
  the file type, so a FIFO there blocks startup instead of refusing it.
- Breaking (gating): `MetaBuilder.gating(path)` raises `ValueError` for an
  explicit empty path, and the runtime forwards any explicit gating path
  instead of dropping an empty one, so the gateway refuses it. Omitting the
  call leaves gating off only when nothing is at the conventional
  `config/gating.toml` (a missing or dangling parent directory counts as
  nothing there). Discovery now forwards any other entry there (even a
  directory or a dangling `gating.toml` link) and any lookup error other than
  "not found", and the gateway refuses initialization when it cannot open or
  read the file or rejects its contents. The loader does not check the file
  type, so a FIFO there blocks startup instead of refusing it.

## 0.8.19

- Added `MetaBuilder.role_migrations([...])`, which authorizes member role
  migrations for the life of one boot. A durable member whose role changed
  refuses to resume until the host declares the migration, so an unintended role
  edit cannot silently restamp that member's durable role, comms name and
  binding. Accepts `RoleMigrationDeclaration` dataclasses or plain dicts and
  validates both; declaring one identity twice with conflicting `from_role`
  values raises `ValueError`, an identical repeat is accepted, and omitting the
  call emits no `role_migrations` init parameter at all. Exports
  `RoleMigrationDeclaration` from `meerkat_meta`.

## 0.8.16

- Breaking (mobkit 0.8.16, tracking meerkat 0.8.22's exact helper contract):
  `spawn_helper` and `fork_helper` now require keyword arguments
  `result_label: str` and `max_text_bytes: int`, mirroring the required wire
  fields; the byte bound is validated upstream before admission. The response
  regains `session_id` (exact turn session identity), populating the existing
  optional `HelperResult.session_id` that older releases left `None`.

- Breaking: removed `MetaBuilder.scheduling(...)`, static schedule-file
  discovery, and `MobHandle.scheduling_evaluate` / `scheduling_dispatch`.
  Create durable schedules through Meerkat schedule tools or
  `ScheduleService`; `host_runnables` and `callback/schedule_fire` remain.

## 0.8.9

- Gateway stderr is now INHERITED by default, so tracing lines, panic hooks,
  and storage-migration progress reach the host process's stderr. The old
  default sent it to `/dev/null`, which cost one production fleet a week of
  panic-hook lines and made a working migration read as a hang. Opt out with
  `META_GATEWAY_STDERR=devnull`, or redirect with the existing
  `META_GATEWAY_STDERR_FILE=<path>`.
- Added durable detached callback tools. `register_tool(..., execution=...)`
  declares runner identity, restart and idempotency policy, submission timeout,
  and credential scopes; the host accepts short `start`/`reconcile`/`cancel`
  control callbacks and reports fenced progress, checkpoints, and terminal
  results asynchronously.
- Added `runtime.jobs` and `runtime.monitors` domain handles for the stable
  job/monitor RPC surface. Reconnect reconciliation reuses the exact committed
  attempt, fence, lease, checkpoint, and handle; it never advances authority
  merely because the gateway reopened.
- Detached credentials are resolved from the runner's bound SDK profile for
  each committed attempt and are never serialized into job state or reports.
- Persistent gateway shutdown now negotiates an explicit bounded horizon and
  keeps stdin/provider callbacks open until the gateway acknowledges runtime
  cleanup. The stock 335-second horizon covers provider operations that meet
  their public 120-second contract, a dedicated 125-second Python host
  completion deadline, and the gateway's 130-second hard wire deadline.
  Provider callback timeout cancels the event-loop future, malformed cleanup
  acknowledgements fail closed, older/custom gateways retain the EOF protocol,
  and blocking child-process waits remain off the asyncio event loop.
- Failed gateway bootstrap now detaches and reaps its child process before a
  reconnect can start a replacement, including provider callback failures and
  cancellation while cleanup is in progress.

## 0.8.0

### Identity bootstrap

- Added `IdentityBootstrapMode` and
  `Meta.builder().identity_bootstrap_mode(...)` for eager, lazy, and bounded
  background-warm gateway startup.
- Every explicit bootstrap mode now requires `.roster(...)`, including eager;
  omission continues to preserve the classic gateway when no roster is set.
- A partially failed eager gateway bootstrap now completes ordered runtime
  shutdown and exact lease release before returning the initialization error.
- Added typed `identity_bootstrap_status()` and `wait_identity_bootstrap()`
  runtime methods, including materialized and startup-ready barriers with
  per-identity progress and terminal error details.
- Documented the lease-renewal commit boundary: provider exceptions are
  pre-commit and must leave every input grant unchanged; returned renewed or
  lost results are committed per identity.

## 0.7.17

### Identity-first agent memory

- Added `.agent_memory(...)` on `Meta.builder()` for gateway-backed
  identity-first runtimes with persistent state.
- Added `MobHandle.remember_agent_memory(...)`,
  `MobHandle.recall_agent_memory(...)`, and
  `MobHandle.forget_agent_memory(...)` for durable per-identity memory
  records backed by `meta/agent_memory/*`.
- Added strict typed results `AgentMemoryRecord`,
  `AgentMemoryRecallResult`, and `AgentMemoryForgetResult`, exported
  from `meerkat_meta`.

## 0.6.29

### Console fetch policy

- Added `Meta.builder().console_fetch_timeout_ms(ms)` for gateway-backed
  runtimes. The value is sent as `runtime_options.console_fetch_timeout_ms`
  and projected through `/console/experience` for the bundled console.

## 0.6.28

### Runtime state builders

- `.persistent_state(path)` no longer creates a local redb mob store.
  Gateway-backed SDK runtimes keep mob storage in-memory while sessions,
  runtime state, metadata, console logs, and binary blobs remain under
  the configured state directory.

## 0.6.6

### Multimodal attachments

- Added `MobHandle.upload_blob(...)` for efficient binary image upload
  through the console multipart endpoint.
- `MobHandle.send(...)` accepts image attachments and sends multipart
  placeholders instead of inlining large base64 payloads in JSON.

### Streaming structural events + durable cursors

Meta's structural-events surface is now durable end-to-end. Consumers
can checkpoint a `cursor` from any `MobStructuralEvent` and resume
across meta gateway restarts on SQLite-backed deployments.

- `MobStructuralEvent.cursor` is now the **meerkat ledger cursor** —
  not a per-process `AtomicU64`. The 500ms poller is gone; meta's
  subscription task streams from `MobEventsView::subscribe_after`
  directly. Restart-resume is automatic when the runtime is built
  with `.persistent_state(path)` (a `SqliteMetadataStore` is
  auto-installed at `<path>/meta_metadata.sqlite`).
- New `MobEventsStaleError(RpcError)` raised by `query_mob_events()`
  / `subscribe_mob_events()` when `after_seq` is past the current
  ledger frontier. Carries `after_cursor` and `latest_cursor` so
  callers can rewind. JSON-RPC code is `-32010`
  (`MOB_EVENTS_STALE_CURSOR_CODE`).
- `meta/mob_events/subscribe` now returns a `subscribe_url`
  pointing to `/meta/mob_events/stream?after_seq=...&...` — a
  per-client SSE route that opens its own
  `MobEventsView::subscribe_after`, eliminating the gap between
  snapshot and live tail. Original filters are echoed back.
- `meta/mob_events/query` always returns a numeric
  `next_after_seq` even when the filter matches nothing (was
  `null`); a polling SDK keeps a valid resume anchor.

### `MobHandle.list_runs(flow_id?)`

New SDK method wrapping `meta/list_runs` over `MobHandle::list_runs`.
Returns `list[MobRun]` carrying the **full meerkat ledger projection**
— `step_ledger`, `failure_ledger`, `frames` (map keyed by frame id),
`loops` (map keyed by loop id), `loop_iteration_ledger`, `flow_state`,
`activation_params`, `schema_version`, `root_step_outputs`,
`loop_iteration_outputs`. Meerkat-internal sub-shapes (kernel state,
output blobs) pass through opaquely as `Any`.

New types in `meerkat_meta.types`:
`MobRun`, `MobRunStatus`, `StepRecord`, `FailureRecord`,
`FrameRecord`, `LoopRecord`, `LoopIterationRecord`. All exported
from `meerkat_meta`.

### Bug-hunt fixes (PR #69)

- `RpcError.data` propagates the JSON-RPC `error.data` payload —
  used by `MobEventsStaleError` to surface typed cursor info.
- `AsgiApp.__call__("/rpc", ...)` no longer masks `RpcError` as
  `-32603 / AttributeError`: the handler used a non-existent
  `exc.message` attribute and fell through to the generic
  `except Exception`. Real RPC code/message/data are now returned.
- `_transport.send_sync` rejects empty / duplicate request ids
  (`ValueError`) instead of deadlocking concurrent callers on the
  shared `_pending[""]` slot for the full 60s timeout.
- `EventEnvelope.from_dict` / `KeepAliveConfig.from_dict` coerce
  numeric fields (`timestamp_ms`, `interval_ms`) via `_coerce_int`.
  Pre-fix `None`, `"15"`, or floats survived into `int`-annotated
  fields and broke arithmetic far from the parse site.
- `MobEvent.from_sse` / `AgentEvent.from_sse` preserve non-dict
  payloads as `UnknownEvent(type="non_dict_payload", data={"raw":
  ...})`. Pre-fix the raw value was silently dropped.
- `subscribe_mob_events` accepts bare-list responses (not just dict
  envelopes), matching `query_mob_events`.
- Memory backend failures (`meta/memory/index`,
  `meta/memory/query`) now use distinct JSON-RPC code `-32012`
  (`MEMORY_BACKEND_UNAVAILABLE_CODE`). Pre-fix they shared `-32010`
  with the mob_events stale-cursor contract; SDKs branching on the
  code misclassified.

### Cross-mob signed-peer surface

- New `MobHandle.peer_pubkey()` → returns the local gateway's Ed25519
  signing pubkey as a base64 string. Wraps the new `meta/peer_pubkey`
  RPC. Use this to bootstrap trust before populating a peer meta's
  contact directory with this gateway's pubkey.
- `MobHandle.wire_local()` and `MobHandle.unwire_local()` accept an
  optional keyword `remote_pubkey_b64`. Non-inproc transports (`tcp://`,
  `uds://`) require it: the gateway rejects unsigned descriptors on real
  transports so meerkat-comms can verify envelope signatures at ingress.
  Inproc-only callers keep the existing four-positional-arg shape.
- `meta/cross_mob/directory` entries gain an optional `pubkey` field
  (base64) when the contact-directory TOML uses the new table form
  (`{ transport = "...", pubkey = "ed25519:..." }`). Bare-string entries
  remain backward compatible and report `pubkey = None`.

## 0.6.0 — Meerkat 0.6 wire rename (BREAKING)

### Structural mob events surface

Added `MobHandle.query_mob_events()` and `MobHandle.subscribe_mob_events()`,
backed by the new `meta/mob_events/query` and `meta/mob_events/subscribe`
JSON-RPC methods. The structural surface preserves the full
`MobEventKind` vocabulary from meerkat-mob (25 variants — `flow_started`,
`step_dispatched`, `members_wired`, `supervisor_escalation`, ...) along
with the `mob_id`, `run_id`, `step_id`, and `agent_identity` fields that
the legacy lossy `UnifiedEvent::Agent` projection discards.

- New typed envelope `MobStructuralEvent` (frozen dataclass with
  `from_dict`) carries `event_id`, `cursor`, `mob_id`, `timestamp_ms`,
  `kind`, `run_id`, `step_id`, `agent_identity`, `data`.
- `EventQuery` extended with `mob_id`, `run_id`, `step_id`, `identity`
  filters. `after_seq` is the cursor — pass the highest-seen `cursor` to
  paginate strictly-newer events.
- Both methods accept either an `EventQuery` instance or a plain dict.



Aligns the Python SDK's wire-level field names with the meerkat 0.6 platform.
Consumers upgrading from 0.5.x need to rename a handful of field references —
see the table below. No behavioural changes.

### Renamed fields

| Before | After | Surfaces |
|--------|-------|----------|
| `meerkat_id` | `agent_identity` | `SpawnResult`, `MemberSnapshot`, `DiscoverySpec`, `meta/*` RPC params that accept a member identity |
| `profile` (as a mob-member role) | `role` | `SpawnResult`, `MemberSnapshot`, `DiscoverySpec`, `meta/ensure_member`, `meta/attach_existing_session`, `meta/spawn_helper` / `fork_helper` options, admin-console live snapshots |

Rename in your code:

```diff
- spec = DiscoverySpec(profile="worker", meerkat_id="agent-1", labels={...})
+ spec = DiscoverySpec(role="worker", agent_identity="agent-1", labels={...})

- await handle.ensure_member("agent-1", role="worker")
+ await handle.ensure_member("agent-1", role="worker")

- await handle.spawn_helper("h1", "task", profile="worker")
+ await handle.spawn_helper("h1", "task", role="worker")

- snap.meerkat_id       # MemberSnapshot / SpawnResult
+ snap.agent_identity

- snap.profile
+ snap.role
```

### Other wire shifts that ride the same rename

- `MemberSnapshot.state` is now `"Active"` / `"Retiring"` (title-cased from
  meerkat's native `MemberState` enum) where 0.5 emitted `"active"` /
  `"retiring"`. If you pattern-match on these strings, update the cases.

- `HelperResult.session_id` is now always `None`. Meerkat 0.6's
  `MobHandle::spawn_helper` / `fork_helper` retire the helper before the
  call returns, so meta cannot recover the bridge session id post-hoc;
  the field is preserved on the Python dataclass (so `data.get("session_id")`
  returns `None` cleanly) but meta no longer emits the key on the wire.
  If your code correlated helper history via this id, you need an
  alternative route (subscribe to the helper's events during the call, or
  wait for an upstream `HelperResult.bridge_session_id` field).

### Reconcile error semantics + report shape

- Native Meerkat `MobHandle::reconcile(...)` may now return a roster report
  with a non-empty `failures` list (meerkat 0.6 collects per-identity failures rather than
  returning `Err` on the first failure). `UnifiedRuntime::reconcile()` in
  the Rust layer re-lifts this into `UnifiedRuntimeReconcileError::PartialFailure`
  so callers using `?` see the same propagation behaviour they had pre-0.6.

- The `spawned` field in that native roster report's wire projection is now
  an array of
  `{ "agent_identity": str, "member_ref": str }` objects (the canonical
  `MobSpawnReceiptWire` shape from meerkat-contracts) rather than a list
  of identity strings. `member_ref` is a server-resolved opaque handle
  for subsequent member-targeted control calls.

These are native Rust roster changes, not Python SDK module-reconcile
results. The SDK's `MobHandle.reconcile(modules)` is a different operation:
it calls `meta/reconcile` and returns `ReconcileResult` with
`accepted`, `reconciled_modules`, and `added`, not `failures` or `spawned`.

### Lightweight roster

- `meta/list_members`, `meta/get_member`, `meta/find_members` no
  longer inject a `session_id` field per entry. Aligns with meerkat's
  lightweight-roster design. Use `meta/member_status` to bridge a
  member to a realtime session — its `MobMemberSnapshot` carries
  `current_session_id` natively.

### Removed RPCs

- `meta/member_current_session_id` and `meta/member_session_ref`
  are gone. Both were one-liners over an internal session-id lookup
  and are subsumed by `meta/member_status`. The corresponding Python
  SDK methods (`MobHandle.member_session_id`,
  `MobHandle.member_session_ref`) and the `MemberSessionRef` dataclass
  have been removed.

### New: server-side readiness

- `MobHandle.wait_ready(timeout=...)` — blocks until all current mob
  members are startup-ready for orchestration, then returns
  `{"ready": [...], "timeout": False}`. On deadline expiry returns
  `{"ready": [], "timeout": True}` instead of raising. Relays meerkat
  0.6's `MobHandle::wait_for_ready`. Replaces ad-hoc client-side
  polling loops on `member_status`.

### New: flow enumeration + start

- `MobHandle.list_flows() -> list[str]` — returns the flow IDs declared
  by the mob's `[flows.*]` tables. Relays meerkat 0.6's
  `MobHandle::list_flows` via the new `meta/list_flows` RPC.
- `MobHandle.run_flow(flow_id, params=None) -> str` — starts a flow run
  and returns its `run_id`. Relays `MobHandle::run_flow` via
  `meta/run_flow`. Pair with `flow_status`/`cancel_flow` to drive the
  run end-to-end.

### Unchanged

- The `DurableAgentSpec` identity-first surface keeps its `profile` field (it
  mirrors meerkat's internal Rust `DurableAgentSpec`, which is a different
  surface from `MobMemberListEntry`).
- RPC method names (e.g. `meta/ensure_member`, `meta/spawn_helper`) are
  unchanged. Only their parameter and response field names shifted.
- `CatalogEntry.profile` (model-capability dict) is unrelated to mob-member
  roles and is unchanged.
