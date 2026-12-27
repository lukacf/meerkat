# Meerkat Python SDK

Python SDK for the [Meerkat](https://github.com/lukacf/meerkat) runtime.

- **Contract version:** the same as the package version (`meerkat.CONTRACT_VERSION`)
- **Python:** `>=3.10`
- **Package:** `meerkat-sdk`

The SDK is session-first and runtime-backed: it spawns `rkat-rpc` and exposes typed Python handles (`Session`, `DeferredSession`, `Mob`) over the same canonical JSON-RPC surface used by CLI/REST/MCP.

## Install

```bash
pip install meerkat-sdk
```

For local development:

```bash
pip install -e "sdks/python[dev]"
```

## The rkat-rpc binary

`MeerkatClient` starts the first `rkat-rpc` it finds:

1. `MEERKAT_BIN_PATH`, when set.
2. An explicit `MeerkatClient(rkat_path=...)` other than the default `"rkat-rpc"`.
3. `rkat-rpc` on `PATH`.
4. The release binary of this SDK's own version, downloaded once from the
   project's GitHub release and cached under
   `~/.cache/meerkat/bin/rkat-rpc/v<version>/<target>/`.

The first three are binaries you chose, and the SDK runs them as they are:
trusting them is your decision. Only the download is verified. A published
`meerkat-sdk` package pins the sha256 of every release archive it may download
and of the `rkat-rpc` inside it: pinned when the package is built, from the
release's manifest, with each archive's build attestation verified, and never
fetched at download time. The
download uses HTTPS only, redirects included, and refuses an archive over
256 MiB (`BINARY_DOWNLOAD_TOO_LARGE`). The archive
is checked before anything is extracted, the binary before it is installed,
and the cached binary again each time it is reused (a few tenths of a second).
On a mismatch the SDK raises `BinaryIntegrityError` (code
`BINARY_INTEGRITY_MISMATCH`, with `asset`, `path`, `expected_sha256` and
`actual_sha256`), deletes what failed, runs nothing and does not fall back to
another binary.

The download is written to a staging file beside the cache entry as it
arrives and is never held whole in memory. The staging directory is removed
whether the install succeeds or not; if it cannot be removed, the SDK logs a
warning that names it (logger `meerkat.client`) and the outcome stands: a
verified binary stays installed, and a refusal stays the refusal it was. The
archive must hold the one `rkat-rpc` binary at its root and nothing else. A
second or nested member, a link, an extension header or a damaged stream is
refused with `BINARY_DOWNLOAD_FAILED`, and nothing is installed. A download or
a binary that cannot be written to its file (a full disk) is reported under
the same code with the file and the cause, and is not blamed on the archive
or the connection. Every archive of a release is
read back this way in the job that builds it, before it is published.

The Linux `rkat-rpc` binaries need glibc 2.31 or newer and load
`libstdc++.so.6` and `libgcc_s.so.1`: read from the dynamic sections of the
two that 0.9.22 published (x86_64 and aarch64, which name glibc symbols up to
2.30), not a tested floor, and the SDK looks at the C library only. On a musl host such as
Alpine, or with an older glibc, the SDK does not download the binary: it raises
`MeerkatError` with code `UNSUPPORTED_PLATFORM` and says what to do. Build
`rkat-rpc` of the SDK's own version on that host
(`cargo install meerkat-rpc --version <version>`; the error states the command
with the version) or use an image with glibc 2.31 or newer, then put the
binary on `PATH` or name it in `MEERKAT_BIN_PATH` or `rkat_path`.

A source or git install of the SDK (for example `pip install -e`) pins no
digests, so instead of downloading it raises `MeerkatError` with code
`BINARY_DIGEST_UNAVAILABLE`. Install `rkat-rpc` yourself
(`brew install lukacf/meerkat/rkat`, or the release archive for your platform)
and put it on `PATH`, or set `MEERKAT_BIN_PATH` or `rkat_path` to a binary you
trust. If the download fails, the SDK reports the original error and stops.

The SDK never selects `rkat` from `PATH` automatically. Current versions of
`rkat` treat `rpc` as a model prompt. Only point `MEERKAT_BIN_PATH` or
`rkat_path` at a binary named `rkat` if it is a legacy version with an
`rpc` subcommand.

## Quick start

The selected model needs a compatible credential route: an already provisioned
auth binding or the provider's environment key. This example selects Claude.
For a clean API-key setup, export your Anthropic key in the shell that starts
Python; the `rkat-rpc` child inherits it:

```bash
export ANTHROPIC_API_KEY="<your-anthropic-api-key>"
```

Skip this export if you already use a compatible auth binding; pass it with
`auth_binding` when it is not the configured default. A different provider's
key is not a substitute for the selected model's credentials.

```python
import asyncio
from meerkat import MeerkatClient

async def main() -> None:
    async with MeerkatClient() as client:
        session = await client.create_session(
            "What is the capital of France?",
            model="claude-sonnet-5-5",
        )
        print(session.text)

        result = await session.turn("And Germany?")
        print(result.text)

        await session.archive()

asyncio.run(main())
```

## Core API

### Session creation

`create_session`, `create_session_streaming`, and `create_deferred_session` support:

- host context and identity: `injected_context`, `auth_binding`, plus
  `transient_turn_context` for immediate create/stream only
- model/provider controls: `model`, `provider`, `max_tokens`, `system_prompt`, `provider_params`
- structured output: `output_schema`, `structured_output_retries`
- runtime/tool toggles: `enable_builtins`, `enable_shell`, `enable_memory`, `enable_schedule`, `enable_workgraph`, `enable_mob`, `enable_web_search`
- comms/runtime metadata: `keep_alive`, `comms_name`, `peer_meta`, `budget_limits`
- skills: `preload_skills`, `skill_refs`
- session metadata: `labels`
- additional session config: `additional_instructions`, `app_context`, `shell_env`, `external_tools`

Deferred creation stores injected context for its eventual first turn but does
not accept transient turn context. Pass transient facts to
`DeferredSession.start_turn(...)`.

### Session queries

- `await client.list_sessions(...) -> list[SessionSummary]`
- `await client.read_session(session_id) -> SessionDetails`
- `await client.read_session_history(session_id, offset=0, limit=None) -> SessionHistory`

`SessionSummary` is returned by `session/list` and includes `total_tokens`.
`SessionDetails` is returned by `session/read` and includes `model`, `provider`, and `last_assistant_text`.
Both use integer unix timestamps for `created_at` and `updated_at`.

### Session runtime inputs

- `await client.inject_context(session_id, text, source=..., idempotency_key=...)`
- `await session.inject_context(...)`
- `await client.send_external_event(session_id, event_type, payload, blocks=None, idempotency_key=None)`
- `await session.send_external_event(event_type, payload, blocks=None, idempotency_key=None)`

### Turns and streaming

`Session.turn(...)` and `Session.stream(...)` now expose full turn overrides:

- `injected_context`, `transient_turn_context`
- `skill_refs`, `turn_tool_overlay`
- `additional_instructions`
- `keep_alive`, `model`, `provider`, `self_hosted_server_id`, `max_tokens`, `system_prompt`
- `output_schema`, `structured_output_retries`, `provider_params`

`DeferredSession.start_turn(...)` supports the same override set.

### Config APIs return config write results

`get_config` returns a `ConfigEnvelope`:

```python
{
  "config": {...},
  "generation": 12,
  "realm_id": "...",
  "instance_id": "...",
  "backend": "...",
  "resolved_paths": {...} | None,
}
```

`set_config` and `patch_config` return the same envelope fields plus optional
`live_propagation` when a write fans out to live channels.

Example:

```python
config_envelope = await client.get_config()
updated = await client.patch_config(
    {"max_tokens": 2048},
    expected_generation=config_envelope["generation"],
)
```

### Skill resources

A realm's `skills.resources` configuration states which filesystem skills
serve resources to its sessions (`skill_list_resources`,
`skill_read_resource`): a skill's own `references/*.md`, and one shared
Markdown document of a plugin for the skills an entry names. Write it with
`patch_config` as a plain mapping; a skill is named by its key, in the form
`list_skills()` returns it:

```python
import dataclasses

keys = {
    entry.key.skill_name: dataclasses.asdict(entry.key)
    for entry in await client.list_skills()
}
await client.patch_config(
    {
        "skills": {
            "resources": {
                "skills": [keys["release-notes"]],
                "shared_documents": [
                    {
                        "plugin_root": "/opt/plugins/team",
                        "document": "docs/conventions.md",
                        "skills": [keys["release-notes"], keys["changelog"]],
                    }
                ],
            }
        }
    }
)
```

Each named skill then lists the document as `shared/docs/conventions.md`
under its own key; a skill the entry does not name is refused. The
declaration is in force for the next session, with no restart. The two tools
are builtin tools, which `rkat-rpc` offers a session unless it is created
with `enable_builtins=False`. A declaration that cannot be
served is refused at the write: `MeerkatError` with code `"-32602"`, whose
`details` name the refused entry (`key`) and the `reason`. See the
[Python SDK reference](https://docs.rkat.ai/sdks/python/reference#skill-resources).

## Additional surfaces

### Models catalog

- `await client.get_models_catalog() -> ModelsCatalogResponse`

### Schedules

- `await client.create_schedule(request)`
- `await client.get_schedule(schedule_id)`
- `await client.list_schedules(labels=None, limit=None, offset=None)`
- `await client.update_schedule(request)`
- `await client.pause_schedule(schedule_id)`
- `await client.resume_schedule(schedule_id)`
- `await client.delete_schedule(schedule_id)`
- `await client.list_schedule_occurrences(schedule_id, include_terminal=True|False)`
- `await client.list_schedule_tools()`
- `await client.call_schedule_tool({"name": "...", "arguments": {...}})`

`call_schedule_tool` answers a write tool (`meerkat_schedule_create`, `_update`,
`_pause`, `_resume`, `_delete`) with the whole schedule, as before. Pass
`"answer": "receipt"` in `arguments` for a short receipt of the write instead:
`schedule_id`, `phase`, `revision`, `next_occurrence_ordinal` and `changed`,
and on a create or an update that sets the target also `target` (the kind and
ids of the stored target, without its action).
An agent's own call of these tools, and of the WorkGraph tools that write, is
answered the receipt by default: a program that reads an agent's tool result
events finds the receipt there, not the whole schedule or `item`.

### WorkGraph

SDK callers can inspect the graph. On a host that binds a party, they can
also submit a keyed input to the responsibility register.

- `await client.get_workgraph_item(item_id, realm_id=None, namespace=None)`
- `await client.list_workgraph_items(filter=None)`
- `await client.list_ready_workgraph_items(filter=None)`
- `await client.get_workgraph_snapshot(filter=None)`
- `await client.list_workgraph_events(filter=None)`
- `await client.get_workgraph_goal_status(GoalStatusRequest(...))`
- `await client.list_workgraph_attention(AttentionListRequest(...))`
- `await client.get_workgraph_order(order_id)`
- `await client.list_workgraph_orders(filter=None)`
- `await client.read_workgraph_register(responsibility_id=None, work_id=None)`
- `await client.submit_workgraph_register_input(input_key=key, input=step)`

The two work order methods read the orders of the party the host bound on the
server's WorkGraph service (`WorkOrderRead`); a plain `rkat-rpc` binds none
and refuses `actor_required`, and no order input is an RPC method. An order's
`state` and `kind`, a party's `kind` and a refusal's `code` are closed
(`work_order_refusal(error)` reads the typed refusal); the kind of an order
ledger entry is tolerant (`parse_work_order_event_kind`), and so is an
order's `carried` (a value the SDK does not know reads as `not_known`).

`read_workgraph_register` reads one responsibility of the responsibility
register (`WorkRegisterReadback`), named by exactly one of its id and its
work item, for the party the host bound. The roles,
the states, a ruling's `verdict`, a party's `kind` and a refusal's `code` are
closed. The SDK retains the source of a decision grant. The register is unstable.

#### Connect to the responsibility register

`MeerkatClient.connect()` starts a stdio subprocess. A plain `rkat-rpc` binds
no party and refuses register calls with `actor_required`. Register writes
need an authenticated connection on which the server binds a participant.
For a Rust host, `serve_tcp_connection_with_register` accepts the host's
resolver for that connection. A read-only binding cannot submit inputs.

Pass your host's async `request(method, params)` function to
`MeerkatClient.for_work_register`. The returned `WorkRegisterClient` exposes
only the read, input and citation methods. Your transport owns authentication,
JSON-RPC framing, response IDs, timeouts and connection cleanup. Return the
decoded `result` on success. For a JSON-RPC error, raise
`MeerkatError(str(error["code"]), error["message"], details=error.get("data"))`
so `work_register_refusal` can read the refusal. The host resolves the caller
on each request. Do not add credentials or actor fields to the parameters.

Use the version from a fresh read for every step except `open`. The host binds
the actor and checks authority for each change. For example, a participant
can propose a decision using a stable key for this one request.

```python
from meerkat import MeerkatClient

# authenticated_rpc is your host's existing JSON-RPC connection.
client = MeerkatClient.for_work_register(authenticated_rpc.request)
snapshot = await client.read_workgraph_register(work_id=work_id)
result = await client.submit_workgraph_register_input(
    input_key="release-2026-12-28/proposal-1",
    input={
        "step": "propose",
        "responsibility_id": snapshot.responsibility.id,
        "expected_version": snapshot.responsibility.version,
        "scope": ["release.cut"],
        "question": "Cut the release on Monday?",
    },
)
if result["outcome"] == "conflict":
    print("Key already used by", result["step"])
else:
    print(result["outcome"], result["receipt"].proposal_id)
```

If the answer is lost, repeat the exact input and key. A `replayed` result
returns the original receipt. A `conflict` writes nothing. For a refusal,
inspect `work_register_refusal(error)`. A fresh read keeps lapsed, superseded,
revoked, spent and soft-deleted decisions in separate history lists.
Lapsed rulings keep their recorded state. Check `trace.lapsed` when you
use `decision_trace_by_id` to look up a decision across those lists.

On a host with a bound principal and an instruction reader,
`cite_workgraph_instruction` rechecks the operator words behind a ruling.
Pass `responsibility_id`, `proposal_id`, `ruling_id`, `work_id`, `topic`,
`namespace` and `key` as named arguments. The result grants no permission.

### Jobs, approvals, artifacts, and projected event replay

- jobs: `jobs_get/list/cancel/progress/result/artifacts/retry/health/subscribe/unsubscribe`
- monitors and Meta workers: `monitors_start`, `meta_job_*`
- approvals: `request_approval`, `list_approvals`, `get_approval`, `decide_approval`
- artifacts: `list_artifacts`, `get_artifact`, `download_artifact`
- projected event recovery: `latest_event_cursor`, `list_events_since`,
  `event_snapshot` when host event projection is enabled

Approval calls maintain audit records only; they do not automatically gate,
authorize, or execute an action. They persist when the RPC bundle exposes a
store path and otherwise remain process-local.

Explicitly ephemeral memory realms do not expose event cursor or snapshot
replay APIs.

Every public Python RPC wrapper binds its request and result transport boundary
to generated RPC-schema contracts. Generated request/result classes for the
families above currently live in `meerkat.generated.types`; they are not
re-exported at the package root.

Auth profiles and credentials are realm-scoped. Provisioning yields an
`auth_binding` for a session or mob member spec, so the spec does not carry the
provider secret. Remote hosts resolve bindings only inside their authorized
realm.

### Transcript editing and reconciliation

- `input_state`, `export_session_atif`
- transcript revision read/list, fork-at/fork-replace, rewrite, system-prompt
  update, and revision restore

### Mob runtime

- `await client.read_mob_events(mob_id, after_cursor=0, limit=100)`
- `await mob.read_events(after_cursor=0, limit=100)`
- `await mob.spawn_many(specs) -> MobSpawnManyResult`
- `await mob.wait_for_kickoff_complete(...)`
- helper methods use canonical `role_name`
- trusted multi-host controls cover host bind/revoke, route installs,
  scope grants, hard cancel, member history, and remote member live channels

Multi-host mutations are trusted host APIs. They are not agent-callable, and
the agent spawn wire cannot declare Rust's one-shot `resume_from_role` role
migration authority.

### Live WebSocket and WebRTC

`LiveChannel` wraps the session-bound live lifecycle. `live_open` returns a
discriminated `websocket` or `webrtc` bootstrap. Only the WebSocket variant has
`url`; WebRTC callers create an SDP offer and call
`live_webrtc_answer(channel_id, token, offer_sdp)`.

WebRTC requires `connect(live_webrtc=True)` and an `rkat-rpc` binary compiled
with its non-default `live-webrtc` Cargo feature. The release binaries the SDK
downloads for Linux and macOS are compiled with it. The Windows
`rkat-rpc.exe` is not: it serves the WebSocket transport only. (A release
built on the project's GitHub-hosted fallback backend has the feature on no
platform, and its release notes say so.) To build a binary with the feature
from the Meerkat repository, run
`./scripts/repo-cargo build -p meerkat-rpc --features live-webrtc`. Add an
audio track or the `meerkat.live` data channel before the browser creates its
offer. Set the local description, wait for ICE gathering to complete, and send
`peer.localDescription.sdp`; there is no candidate-trickle RPC. Install the
returned `answer_sdp` as the browser peer's remote description before live
input. WebSocket uses `connect(live_ws=True)` and does not need that Cargo
feature.

### Realm profile CRUD

- `await client.create_mob_profile(name, profile)`
- `await client.get_mob_profile(name)` returns `StoredMobProfile | None`
- `await client.list_mob_profiles()`
- `await client.update_mob_profile(name, profile, expected_revision=...)`
- `await client.delete_mob_profile(name, expected_revision=...)`

## Streaming

`client.subscribe_session_events(...)`, `subscribe_mob_member_events(...)`,
and `subscribe_mob_events(...)` return a standalone `EventSubscription`.
After delivering earlier queued events, its iterator raises
`EventSubscriptionError` (a `MeerkatError`) when the runtime's `stream_end`
contains an error. Error-free `remote_end` and `explicit_close` notifications
end iteration normally. Catching this error does not cancel the agent run.

The error retains the server's `code`, `message`, and full `terminal_outcome`,
including unknown codes and outcomes. The subscription also exposes
`terminal_outcome`. Both expose `last_rpc_sequence` and `last_event_seq` for
the last event delivered to the caller. The former is the RPC notification's
sequence; the latter is the canonical envelope's `seq` (the nested envelope
for mob events). These values are not interchangeable.
Missing sequence values stay `None`. This API reports stream errors; it does
not automatically reopen a stream or replay missing events.

A mob member stream also reports `last_event_epoch`, the sequence space of
`last_event_seq`; together they are the position to resume it from.
`subscribe_mob_member_events(mob_id, agent_identity,
cursor=MobStreamCursor(epoch=..., seq=...))` (or
`mob.subscribe_member_events(agent_identity, cursor=...)`) replays the events
the member still retains after that position, then streams live. Outside a
member stream neither value is a replay cursor.

`session.stream(...)` and `client.create_session_streaming(...)` return `EventStream`, an async context manager yielding typed event dataclasses (`TextDelta`, `TurnCompleted`, `ToolExecutionCompleted`, etc.).

```python
from meerkat import TextDelta

async with session.stream("Explain this in detail.") as events:
    async for event in events:
        match event:
            case TextDelta(delta=chunk):
                print(chunk, end="", flush=True)
    result = events.result
```

`TurnCompleted.usage` is optional; absent means unmeasured, not zero.
`RunStarted.input` preserves the typed `RunInput`: content (text or blocks) or
a `pending_tool_results` continuation without a fabricated prompt.
`RunFailed` accepts the current `error_report` and derives its display fields
from that report.

Inventory-known events without a handwritten parser class arrive as
`UnknownEvent`, preserving `event.type` and the complete wire payload in
`event.data`. This includes `server_tool_content`, all four `model_fallback_*`
events, `transcript_rewrite_audit_receipt_committed`, `boundary_append_applied`,
and `boundary_appends_discarded`. A present type outside the generated inventory
raises `MeerkatError` with code `UNKNOWN_EVENT_TYPE`.

A missing type or malformed payload for a handwritten parser class arrives as
`UnknownEvent(type="malformed_event")`, with the original payload in
`event.data`. The `Retrying` and `HookFailed` parsers still expect legacy flat
fields; current payloads carry `retry` and `reason`, respectively, so they take
this malformed path. See the [event compatibility
reference](https://docs.rkat.ai/sdks/python/reference#event-compatibility-note) for details.

## Run tests

```bash
pip install -e "sdks/python[dev]"

pytest sdks/python/tests/test_types.py -v
pytest sdks/python/tests/test_audit_parity.py -v
pytest sdks/python/tests/test_work_register*.py -v
pytest sdks/python/tests/test_e2e.py -v
pytest sdks/python/tests/test_e2e_smoke.py -v
```

The register tests include a scripted TCP peer. Set
`MEERKAT_REGISTER_RPC_FIXTURE` to the absolute path of the
`meerkat-rpc` Rust test executable built with the `workgraph` feature
to also exercise the authenticated loopback host. Its reviewer can submit
a proposal and retry it, but the host refuses the reviewer's attempt to rule.
