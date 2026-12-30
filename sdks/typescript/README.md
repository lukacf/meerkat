# Meerkat TypeScript SDK

TypeScript client for the [Meerkat](https://github.com/lukacf/meerkat) runtime. The SDK is a thin session-first wrapper over the same runtime-backed contracts used by the CLI, REST, JSON-RPC, and MCP surfaces. It communicates with a local `rkat-rpc` subprocess over JSON-RPC 2.0 (newline-delimited JSON on stdin/stdout).

The contract version is the same as the package version (`CONTRACT_VERSION`).

## Installation

```bash
npm install @rkat/sdk
```

## Prerequisites

- **`rkat-rpc` binary on PATH** -- install it with `brew install lukacf/meerkat/rkat` or from the release archive for your platform ([Linux without Homebrew](https://docs.rkat.ai/quickstart#linux-without-homebrew)). Without one, the SDK downloads the release binary of its own version and verifies it first (see [The rkat-rpc binary](#the-rkat-rpc-binary)).
- **Node.js 20.19+ or 22.12+** (`engines.node` is `^20.19.0 || >=22.12.0`). The package ships only an ES module, so `require('@rkat/sdk')` from CommonJS loads it through Node's `require(esm)`, which is on by default from 20.19 and 22.12 but not in Node 21 or 22.0-22.11.
- **API key** for at least one LLM provider set in your environment (e.g. `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, or `GOOGLE_API_KEY`).

## The rkat-rpc binary

`MeerkatClient` starts the first `rkat-rpc` it finds:

1. `MEERKAT_BIN_PATH`, when set.
2. An explicit `new MeerkatClient(rkatPath)` other than the default `"rkat-rpc"`.
3. `rkat-rpc` on `PATH`. On Unix the search skips directories and files
   without execute permission.
4. The release binary of this SDK's own version, downloaded once from the
   project's GitHub release and cached under
   `~/.cache/meerkat/bin/rkat-rpc/v<version>/<target>/`.

The first three are binaries you chose, and the SDK runs them as they are:
trusting them is your decision. Only the download is verified. A published
`@rkat/sdk` package pins the sha256 of every release archive it may download
and of the `rkat-rpc` inside it: pinned when the package is built, from the
release's manifest, with each archive's build attestation verified, and never
fetched at download time. The
download uses HTTPS only, redirects included, and refuses an archive over
256 MiB (`BINARY_DOWNLOAD_TOO_LARGE`). The archive
is checked before it is opened, the binary before it is
installed, and the cached binary again each time it is reused (a few tenths of
a second). On a mismatch the SDK throws `BinaryIntegrityError` (code
`BINARY_INTEGRITY_MISMATCH`), deletes what failed, runs nothing and does not
fall back to another binary.

The download is written to a staging file beside the cache entry as it
arrives and is never held whole in memory. The staging directory is removed
whether the install succeeds or not; if it cannot be removed, the SDK emits a
process warning that names it (code `MEERKAT_STAGING_NOT_REMOVED`) and the
outcome stands: a verified binary stays installed, and a refusal stays the
refusal it was. The SDK reads the archive itself: no `tar` or PowerShell on
the host is involved. The archive must hold the one `rkat-rpc` binary at its
root and nothing else. A second or nested member, a link, an extension header
or a damaged stream is refused with `BINARY_DOWNLOAD_EXTRACT_FAILED`, and
nothing is installed. A binary that cannot be written to its file (a full
disk) is reported under the same code, and a
download that cannot be written under `BINARY_DOWNLOAD_FAILED`, each with the
file and the cause; neither is blamed on the archive or the connection. Every
archive of a release is read back this way in the job that builds it, before
it is published.

The Linux `rkat-rpc` binaries need glibc 2.31 or newer and load
`libstdc++.so.6` and `libgcc_s.so.1`: read from the dynamic sections of the
two that 0.9.22 published (x86_64 and aarch64, which name glibc symbols up to
2.30), not a tested floor, and the SDK looks at the C library only. On a musl host such as
Alpine, or with an older glibc, the SDK does not download the binary: it throws
`MeerkatError` with code `UNSUPPORTED_PLATFORM` and says what to do. Build
`rkat-rpc` of the SDK's own version on that host
(`cargo install meerkat-rpc --version <version>`; the error states the command
with the version) or use an image with glibc 2.31 or newer, then put the
binary on `PATH`, pass its path to `new MeerkatClient(path)` or set
`MEERKAT_BIN_PATH`.

A source or git install of the SDK pins no digests, so instead of downloading
it throws `MeerkatError` with code `BINARY_DIGEST_UNAVAILABLE`. Install
`rkat-rpc` yourself and put it on `PATH`, or pass its path to
`new MeerkatClient(path)` or set `MEERKAT_BIN_PATH` to a binary you trust.

If installation fails, `connect()` rejects with the installation error. The SDK
never selects `rkat` automatically. The current CLI treats `rpc` as a prompt.
Only select a legacy `rkat` explicitly if it supports the `rpc` subcommand.

## tsconfig Requirements

The SDK ships as an ES module. The quick start uses top-level `await`:
save it as `quick.mts`, or use `quick.ts` with `"type": "module"` in your
project's `package.json`. With the Node16 settings below, a plain `.ts`
file in a CommonJS package cannot use top-level `await`.

For a new project, install the compiler and Node types with
`npm install -D typescript@5 @types/node`. Use this `tsconfig.json`:

```json
{
  "compilerOptions": {
    "target": "ES2022",
    "module": "Node16",
    "moduleResolution": "Node16",
    "lib": ["ES2022"],
    "strict": true,
    "esModuleInterop": true
  }
}
```

## Quick Start

```ts
import { MeerkatClient } from "@rkat/sdk";

const client = new MeerkatClient();

// Connect spawns `rkat-rpc`, performs the initialize handshake,
// and fetches runtime capabilities.
await client.connect();

// Create a session (runs the first turn immediately).
const session = await client.createSession("What is the capital of Sweden?");

console.log(session.text);      // "Stockholm..."
console.log(session.id);        // UUID of the new session
console.log(session.usage);     // { inputTokens, outputTokens, ... }

// Multi-turn: send a follow-up in the same session.
const followUp = await session.turn("And what is its population?");
console.log(followUp.text);

// Clean up.
await session.archive();
await client.close();
```

## API Reference: MeerkatClient

### Constructor

```ts
new MeerkatClient(rkatPath?: string)
```

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `rkatPath` | `string` | `"rkat-rpc"` | Path to the RPC binary. |

### connect()

```ts
async connect(options?: ConnectOptions): Promise<this>
```

Spawns `rkat-rpc` as a child process, performs the `initialize` handshake, checks contract version compatibility, and fetches runtime capabilities via `capabilities/get`. Returns `this` for chaining.
Pass `{ liveWs: true }` only for WebSocket live-adapter flows that need
`live/*`; it requires a configured live provider. WebRTC uses
`{ liveWebrtc: true }` and a binary compiled with the non-default
`meerkat-rpc/live-webrtc` Cargo feature.

Throws `MeerkatError` with code `"VERSION_MISMATCH"` if the server's contract version is incompatible with the SDK's `CONTRACT_VERSION`.

### close()

```ts
async close(): Promise<void>
```

Kills the `rkat-rpc` subprocess and cleans up resources.

### MeerkatClient.forWorkRegister(request)

To use the responsibility register, supply a JSON-RPC request function for
a connection that your host has authenticated. The host binds the participant
and checks each call. Stock `rkat-rpc` over stdio refuses register writes with
`actor_required`. Calling `connect()` cannot grant that authority.

The factory returns a `WorkRegisterClient` with only the three register
methods. It starts no child process. Your transport owns the connection and
its lifetime. Return the unwrapped JSON-RPC result. For an RPC error, throw
`new MeerkatError(String(error.code), error.message, error.data)` so
`workRegisterRefusal(error)` can read the typed refusal.

```typescript
import { MeerkatClient, type WorkRegisterTransport } from "@rkat/sdk";

async function propose(request: WorkRegisterTransport, workId: string, inputKey: string) {
  const register = MeerkatClient.forWorkRegister(request);
  const { responsibility } = await register.readWorkGraphRegister({ workId });
  return register.submitWorkGraphRegisterInput({
    input_key: inputKey,
    input: {
      step: "propose",
      responsibility_id: responsibility.id,
      expected_version: responsibility.version,
      scope: ["release.cut"],
      question: "Release on Friday?",
    },
  });
}
```

Keep the original input and its key together. If the outcome is uncertain,
retry that exact pair. `committed` and `replayed` carry the same receipt.
A changed input under the same key returns `conflict`. A stale version calls
for a fresh read before deciding whether to submit a new input.

### createSession(prompt, options?)

```ts
async createSession(
  prompt: string | ContentBlock[],
  options?: SessionOptions,
): Promise<Session>
```

Creates a new session and immediately runs the first turn with the given prompt. Returns a runtime-backed `Session` wrapper whose `lastResult` tracks the latest `RunResult` and whose methods (`turn`, `stream`, `history`, `archive`) stay aligned with canonical backend semantics.

**Parameters:**

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `prompt` | `string \| ContentBlock[]` | **(required)** | The user prompt for the first turn. |
| `options.injectedContext` | `readonly ContentInput[]` | `undefined` | Ordered durable host-attached context immediately before the prompt. |
| `options.transientTurnContext` | `string` | `undefined` | Request-only host facts for the first turn. |
| `options.model` | `string` | Server/config default | LLM model name (e.g. `"gpt-6-astra"`, `"gemini-3.8-flash"`, `"claude-opus-5-5"`). |
| `options.provider` | `string` | Resolved from the model registry | Force a specific provider (`"anthropic"`, `"openai"`, `"gemini"`). |
| `options.authBinding` | `WireAuthBindingRef` | `undefined` | Resolve credentials through an explicit realm binding. |
| `options.systemPrompt` | `string \| { action: "disable" }` | `undefined` | Override or explicitly disable inherited system prompts. |
| `options.maxTokens` | `number` | `undefined` | Maximum output tokens for the LLM response. |
| `options.outputSchema` | `Record<string, unknown>` | `undefined` | JSON Schema for structured output extraction. |
| `options.structuredOutputRetries` | `number` | `2` (server default) | Max retries for structured output validation. |
| `options.hooksOverride` | `Record<string, unknown>` | `undefined` | Run-scoped hook overrides. |
| `options.enableBuiltins` | `boolean` | Runtime/config default | Override built-in tool availability. |
| `options.enableShell` | `boolean` | Runtime/config default | Override shell-tool availability; enabling it also requires built-ins. |
| `options.enableMemory` | `boolean` | Runtime/config default | Override semantic-memory availability. |
| `options.enableSchedule` | `boolean` | Runtime/config default | Override schedule-tool availability. Omission currently inherits the configured runtime default. |
| `options.enableWorkGraph` | `boolean` | Runtime/config default | Override WorkGraph-tool availability. |
| `options.enableMob` | `boolean` | Runtime/config default | Override mob-orchestration helper availability. |
| `options.enableWebSearch` | `boolean` | Runtime/config default | Override the built-in web-search path. |
| `options.toolFilter` | `WireToolFilter` | `undefined` | Apply the session tool visibility policy. |
| `options.keepAlive` | `boolean` | `false` | Run in keep-alive mode for inter-agent comms. |
| `options.commsName` | `string` | `undefined` | Agent name for comms (required when `keepAlive` is `true`). |
| `options.peerMeta` | `Record<string, unknown>` | `undefined` | Metadata advertised to peer comms surfaces. |
| `options.budgetLimits` | `Record<string, unknown>` | `undefined` | Runtime budget limits for the session. |
| `options.providerParams` | `Record<string, unknown>` | `undefined` | Provider-specific parameters (e.g. thinking config). |
| `options.preloadSkills` | `SkillRef[]` | `undefined` | Structured skills to load before the run. |
| `options.skillRefs` | `SkillRef[]` | `undefined` | Canonical structured skill references. |
| `options.labels` | `Record<string, string>` | `undefined` | Session labels used for filtering and metadata. |
| `options.additionalInstructions` | `string[]` | `undefined` | Extra instruction blocks appended to the system prompt. |
| `options.appContext` | `unknown` | `undefined` | Opaque app context passed to custom builders. |
| `options.shellEnv` | `Record<string, string>` | `undefined` | Per-session shell environment variables. |
| `options.externalTools` | `Record<string, unknown>[]` | `undefined` | Inline callback tool definitions for this session. |

### createDeferredSession(prompt, options?)

```ts
async createDeferredSession(
  prompt: string | ContentBlock[],
  options?: SessionOptions,
): Promise<DeferredSession>
```

The server rejects `options.transientTurnContext` on deferred create because no
immediate turn exists. Current `DeferredTurnOptions` also omits
`injectedContext`, `transientTurnContext`, and `selfHostedServerId`. Set
injected context during deferred creation; transient first-turn context and a
self-hosted server route are not expressible through this wrapper.

Creates a session identity without running the first turn yet. Use
`await deferred.startTurn(...)` for a result or `deferred.stream(...)` for an
`EventStream` when you want the first runtime-backed turn to happen later.

### listSessions()

```ts
async listSessions(options?: {
  labels?: Record<string, string>;
  limit?: number;
  offset?: number;
}): Promise<SessionInfo[]>
```

Returns an array of typed `SessionInfo` objects with camelCase fields such as `sessionId`, `sessionRef`, `messageCount`, `isActive`, and `labels`.

### readSession(sessionId)

```ts
async readSession(sessionId: string): Promise<SessionInfo>
```

Returns typed session details including `model`, `provider`, `lastAssistantText`, and `labels`.

### Session ingress helpers

```ts
async sendExternalEvent(sessionId: string, eventType: string, payload: unknown, options?: { blocks?: ContentBlock[]; idempotencyKey?: string }): Promise<Record<string, unknown>>
async injectContext(sessionId: string, text: string, options?: { source?: string; idempotencyKey?: string }): Promise<{ status: string }>
```

These expose `session/external_event` and `session/inject_context` as first-class public APIs.
With `idempotencyKey`, a retried `sendExternalEvent` admits nothing new and
answers `outcome_type` `deduplicated`; it needs a server contract of 0.9.5 or
later, and the SDK refuses the key against an older server.

Input reconciliation, ATIF export, transcript revision read/list, forking,
guarded rewriting, system-prompt update, and revision restore are also public
through the corresponding `inputState`, `exportSessionAtif`, and
`*SessionTranscript*` helpers.

`Session.turn` and `Session.stream` accept
`injectedContext`, `transientTurnContext`, `skillRefs`, `turnToolOverlay`,
`additionalInstructions`, `keepAlive`, `model`, `provider`,
`selfHostedServerId`, `maxTokens`, `systemPrompt`, `outputSchema`,
`structuredOutputRetries`, and `providerParams`.

`DeferredSession.startTurn` and `DeferredSession.stream` accept `skillRefs`,
`turnToolOverlay`, `additionalInstructions`, `keepAlive`, `model`, `provider`,
`maxTokens`, `systemPrompt`, `outputSchema`, `structuredOutputRetries`, and
`providerParams`.

### Schedules, Models, and Mob profile APIs

```ts
async getModelsCatalog(): Promise<ModelsCatalog>

async createSchedule(request: CreateScheduleRequest): Promise<Schedule>
async getSchedule(scheduleId: string): Promise<Schedule>
async listSchedules(options?: ScheduleListOptions): Promise<Schedule[]>
async updateSchedule(request: UpdateScheduleRequest): Promise<Schedule>
async pauseSchedule(scheduleId: string): Promise<Schedule>
async resumeSchedule(scheduleId: string): Promise<Schedule>
async deleteSchedule(scheduleId: string): Promise<Schedule>
async listScheduleOccurrences(scheduleId: string, options?: ScheduleOccurrencesOptions): Promise<ScheduleOccurrencesResult>
async listScheduleTools(): Promise<ScheduleToolsResult>
async callScheduleTool(request: ScheduleToolCallRequest): Promise<Record<string, unknown>>
// callScheduleTool answers a write tool (meerkat_schedule_create, _update, _pause,
// _resume, _delete) with the whole schedule, as before; `answer: "receipt"` in its
// arguments asks for a short receipt of the write (schedule_id, phase, revision,
// next_occurrence_ordinal, changed, and on a create or an update that sets the
// target also `target`: the kind and ids of the stored target, without its
// action). An agent's own call of these tools, and of the
// WorkGraph tools that write, is answered the receipt by default: a program that
// reads an agent's tool result events finds the receipt there, not the whole
// schedule or `item`.

// WorkGraph item and event reads.
async getWorkGraphItem(itemId: string, options?: WorkGraphItemLookupOptions): Promise<WorkItem>
async listWorkGraphItems(filter?: WorkItemFilter): Promise<WorkItemsResult>
async listReadyWorkGraphItems(filter?: ReadyWorkFilter): Promise<WorkItemsResult>
async getWorkGraphSnapshot(filter?: WorkGraphSnapshotFilter): Promise<WorkGraphSnapshot>
async listWorkGraphEvents(filter?: WorkGraphEventFilter): Promise<WorkEventsResult>
async getWorkGraphGoalStatus(params: GoalStatusRequest): Promise<GoalStatusResult>
async listWorkGraphAttention(params?: AttentionListRequest): Promise<AttentionListResult>
// Work orders: reads only, made for the party the host bound on the server's
// WorkGraph service; a plain rkat-rpc binds none and refuses actor_required.
async getWorkGraphOrder(orderId: string): Promise<WorkOrderRead>
async listWorkGraphOrders(filter?: WorkOrderFilter): Promise<WorkOrdersResult>
// The responsibility register: read history for one responsibility named by its
// id or its work item, made for the party the host bound; a plain rkat-rpc
// binds none and refuses actor_required. The register is unstable.
async readWorkGraphRegister(target: { responsibilityId: string } | { workId: string }): Promise<WorkRegisterReadback>
async submitWorkGraphRegisterInput(params: WorkRegisterInputParams): Promise<WorkRegisterOutcome>

// Recheck the exact operator words behind a ruling. This needs a host-bound
// principal and a source reader. The result grants no permission.
async citeWorkGraphInstruction(target: WorkRegisterCiteParams): Promise<WorkRegisterCitation>

async readMobEvents(mobId: string, options?: MobEventsOptions): Promise<MobEventsResult>
async spawnMobMembers(mobId: string, specs: SpawnSpec[]): Promise<MobSpawnManyResultEntry[]>

async createMobProfile(name: string, profile: MobProfile): Promise<MobProfileLookupResult>
async getMobProfile(name: string): Promise<MobProfileLookupResult>
async listMobProfiles(): Promise<MobProfileLookupResult[]>
async updateMobProfile(name: string, profile: MobProfile, expectedRevision: number): Promise<MobProfileLookupResult>
async deleteMobProfile(name: string, expectedRevision: number): Promise<MobProfileDeleteResult>
```

The client additionally exposes detached jobs and monitors, approval and
artifact lifecycles, projected event cursor replay/snapshots, and trusted
multi-host mob controls. Every public TypeScript RPC wrapper binds its request
and response transport boundary to generated RPC-schema contracts. Generated
job/approval/artifact/event names are not re-exported from the package root in
0.8.24; pass matching object literals. Multi-host host/grant mutations are
trusted operator APIs and cannot be invoked through agent mob tools.

Event cursor and snapshot methods require host event projection. Explicitly
ephemeral memory realms do not expose those replay APIs.

Approval calls maintain audit records only; they do not automatically gate,
authorize, or execute an action. They persist when the RPC bundle exposes a
store path and otherwise remain process-local.

Auth profiles and credentials are realm-scoped. Provisioning returns an auth
binding for `SessionOptions.authBinding` or a mob member spec, so the spec does
not carry the provider secret. Remote hosts resolve bindings only inside their
authorized realm.

Live channels support both WebSocket and WebRTC. Branch on
`opened.transport.transport`; only `websocket` has `url`. Use
`client.liveWebrtcAnswer` for the canonical WebRTC SDP exchange.
The Node SDK does not provide `RTCPeerConnection`; inject a compatible
implementation or forward browser-created SDP to the Node process. Add an
audio track or the `meerkat.live` data channel, set the local description,
wait for ICE gathering to complete, and send `peer.localDescription.sdp`.
The 0.8.24 `answerLiveWebrtcOffer` helper does not wait for ICE completion and
sends the original offer SDP, so it is not the canonical browser exchange.
WebRTC needs an `rkat-rpc` compiled with the non-default `live-webrtc` Cargo
feature. The release binaries for Linux and macOS are compiled with it. The
Windows `rkat-rpc.exe` is not: it serves the WebSocket transport only. (A
release built on the project's GitHub-hosted fallback backend has the feature
on no platform, and its release notes say so.) To build a binary with the
feature from the Meerkat repository:

```bash
./scripts/repo-cargo build -p meerkat-rpc --features live-webrtc
```

### Optional camera input on public GPT Live 1.2

Use `answerGptLiveVideoOffer` only when the host has explicitly enabled video
on `gpt-live-1.2`. The host owns the model choice. The default remains
`gpt-live-1.1`. The `video_in` flag describes frame uploads through
`live/send_input`. Camera frames travel directly on the WebRTC peer.

Import the standalone `@rkat/sdk/live-webrtc` module in browser code.
It runs without Node built-ins or the Node WebSocket client. Use a
bundler or import map to resolve the package name.

On a fresh browser peer, add the microphone track and set up the call's
event channel first. Register the session readiness listener **before**
creating the offer. In this example, `waitUntilReady(channelId, signal)`
is an application callback that resolves for that channel after the
session starts and rejects on cancellation or failure. The SDP answer
alone does not establish readiness. Use a browser bridge that implements
`LiveWebrtcAnswerClient` by forwarding the request to the owning Node
client's `liveWebrtcAnswer`. Keep credentials and delegation on the server.

```ts
import { answerGptLiveVideoOffer } from "@rkat/sdk/live-webrtc";

if (opened.transport.transport !== "webrtc") throw new Error("Expected WebRTC");
// The call owner aborts this signal on hangup, transport loss or replacement.
const call = new AbortController();
const video = await answerGptLiveVideoOffer(
  bridge, opened.channel_id, opened.transport, peer,
  {
    model: "gpt-live-1.2",
    codecs: RTCRtpSender.getCapabilities("video")?.codecs ?? [],
    signal: call.signal,
    waitUntilReady,
  },
);
shareButton.disabled = !video.available;
shareButton.onclick = async () => {
  try {
    await video.startCamera(navigator.mediaDevices);
  } catch {
    // Permission denial leaves the microphone running.
    statusLabel.textContent = "Camera unavailable. Voice is still available.";
  }
};
stopButton.onclick = () => video.stopCamera();
```

The helper negotiates a send-only H.264 transceiver before creating the
offer and waits for ICE gathering to finish. It leaves the camera off until
the user starts sharing. If H.264 is unavailable or the answer declines
video, `available` is false and the call can continue by voice. Stopping
and restarting the camera reuses the same sender. An audio-only offer
requires a new call to add video.

A host that already owns a video source can supply a dedicated live
`MediaStreamTrack` instead. For example, an authorized robot camera bridge
could return the video track of its incoming WebRTC stream. The application
owns device selection and permission. The callback below is application code.

```ts
shareRobotButton.onclick = async () => {
  await video.startVideo(signal => acquireAuthorizedVideoTrack(signal));
};
```

Listen for abort inside the callback to close the upstream subscription,
including while the source is opening. If other consumers share a camera,
hand the controller a dedicated track or clone. It stops that track on
`stopCamera()`, hangup, or a failed attachment. End one share before starting
another. A late track from an obsolete request is stopped. Keep media out
of the control RPC and do not pass a URL or device credentials to the model.

Hosts with their own SDP exchange can use `prepareGptLiveCamera` before
`createOffer()` and `waitForLiveWebrtcIce` after `setLocalDescription()`.
The former returns `undefined` without H.264. Keep the share action disabled
until the same call is active and the controller reports `available`.

Abort the call signal on teardown, including during setup. Once connected,
`await video.close()` also stops capture and waits for detachment. The call
owner still closes the channel, microphone and peer. Earlier images can
remain in the provider's conversation after capture stops. See
[OpenAI's WebRTC video guide](https://developers.openai.com/api/docs/guides/voice-webrtc?api=live#share-video).

### Session lifecycle on wrappers

Cancellation and archive operations live on the runtime-backed session wrappers:

```ts
await session.interrupt();
await session.archive();
const history = await session.history({ limit: 20 });
```

### capabilities

```ts
client.capabilities
```

Returns the cached `Capability[]` collected during `connect()`.

### hasCapability(capabilityId)

```ts
hasCapability(capabilityId: string): boolean
```

For `"mob"`, returns `true` if the server advertised **either** `mob/create`
or `mob/list` at initialization. This does not authorize a particular call.
For other IDs, checks for `"Available"` in the cached capability report.
`requireCapability` uses the same test. Known capability IDs:

| Capability ID | Description |
|---------------|-------------|
| `"mob"` | Mob method discovery (see above) |
| `"sessions"` | Session lifecycle (create/turn/list/read/archive) |
| `"streaming"` | Real-time event streaming |
| `"structured_output"` | JSON schema-based structured output extraction |
| `"hooks"` | Lifecycle hooks |
| `"builtins"` | Built-in tools |
| `"shell"` | Shell tool |
| `"comms"` | Inter-agent communication |
| `"memory_store"` | Semantic memory |
| `"session_store"` | Session persistence |
| `"session_compaction"` | Context compaction |
| `"skills"` | Skill loading and invocation |

### requireCapability(capabilityId)

```ts
requireCapability(capabilityId: string): void
```

Throws `MeerkatError` with code `"CAPABILITY_UNAVAILABLE"` if the capability is not available.

### getConfig()

```ts
async getConfig(): Promise<ConfigEnvelope>
```

Returns the generated `ConfigEnvelope`: `config: unknown`, `generation: number`,
and optional nullable `realm_id`, `instance_id`, `backend`, and `resolved_paths`.
These metadata keys retain their snake_case wire spelling.

### setConfig(config)

```ts
async setConfig(config: Record<string, unknown>): Promise<ConfigWriteResult>
```

Replaces the entire runtime configuration and returns the updated envelope plus any live-propagation report.

### patchConfig(patch)

```ts
async patchConfig(patch: Record<string, unknown>): Promise<ConfigWriteResult>
```

Merge-patches the runtime configuration and returns the updated envelope plus any live-propagation report.

## Public Types

The TypeScript SDK exposes camelCase domain types at the package root.
Generated results such as `ConfigEnvelope` and `ConfigWriteResult` retain
snake_case wire keys; config writes add optional nullable `live_propagation`.
Their `config` value is `unknown`: validate it before spreading it or reading
individual properties.

- `RunResult` is available from `session.lastResult`, `await session.turn(...)`, `await deferred.startTurn(...)`, and `stream.result`.
- `Usage`, `SessionInfo`, `Capability`, and `SchemaWarning` model the runtime responses directly.
- `Session` and `DeferredSession` are the canonical runtime-backed wrappers for session lifecycle.
- `EventStream` yields typed events such as `text_delta`, `turn_completed`, and `tool_execution_completed`.

`subscribeSessionEvents(...)`, `subscribeMobMemberEvents(...)`, and
`subscribeMobEvents(...)` return a standalone `EventSubscription`.
After delivering earlier queued events, its iterator throws
`EventSubscriptionError` (a `MeerkatError`) when the runtime's `stream_end`
contains an error. Error-free `remote_end` and `explicit_close` notifications
end iteration normally. Catching this error does not cancel the agent run.

The error retains the server's `code`, `message`, and full `terminalOutcome`,
including unknown codes and outcomes. The subscription also exposes
`terminalOutcome`. Both expose `lastRpcSequence` and `lastEventSeq` for the
last event delivered to the caller. The former is the RPC notification's
sequence; the latter is the canonical envelope's `seq` (the nested envelope
for mob events). These values are not interchangeable.
Missing sequence values stay `undefined`. This API reports stream errors;
it does not automatically reopen a stream or replay missing events.

A mob member stream also reports `lastEventEpoch`, the sequence space of
`lastEventSeq`; together they are the position to resume it from.
`subscribeMobMemberEvents(mobId, agentIdentity, { cursor: { epoch, seq } })`
(or `mob.subscribeMemberEvents(agentIdentity, { cursor })`) replays the
events the member still retains after that position, then streams live.
Outside a member stream neither value is a replay cursor.

`TurnCompletedEvent.usage` is optional; absent means unmeasured, not zero.
`RunStartedEvent.input` preserves the typed `RunInput`: content (text or blocks)
or a `pending_tool_results` continuation without a fabricated prompt.
`RunFailedEvent` accepts the current `error_report` and derives its display
fields from that report.

Inventory-known events without a handwritten parser case arrive as
`UnknownEvent`, preserving `event.type` and the complete wire payload as fields
on the event. This includes `server_tool_content`, all four `model_fallback_*`
events, `transcript_rewrite_audit_receipt_committed`, `boundary_append_applied`,
and `boundary_appends_discarded`. A present type outside the generated inventory
raises `MeerkatError` with code `UNKNOWN_EVENT_TYPE`.

A missing type or malformed payload for a handwritten parser case arrives as
`MalformedEvent` (`type: "malformed_event"`), with the original payload in
`event.raw`. The `RetryingEvent` and `HookFailedEvent` parsers still expect
legacy flat fields; current payloads carry `retry` and `reason`, respectively,
so they take this malformed path. See the [event compatibility
reference](https://docs.rkat.ai/sdks/typescript/reference#typed-events) for details.

Use the built-in client helpers directly for capability and skill flows:

```ts
import { MeerkatClient } from "@rkat/sdk";

const client = new MeerkatClient();

try {
  await client.connect();
  if (client.hasCapability("skills")) {
    const matches = (await client.listSkills()).filter(
      (entry) => entry.is_active && entry.key.skill_name === "code-review",
    );
    const [skill] = matches;
    if (!skill || matches.length !== 1) {
      throw new Error("Expected one active code-review skill; select a source UUID if ambiguous.");
    }
    const session = await client.createSession("Review this function");
    const result = await session.invokeSkill(
      { sourceUuid: skill.key.source_uuid, skillName: skill.key.skill_name },
      "Focus on performance regressions.",
    );
    console.log(result.text);
  }
} finally {
  await client.close();
}
```

Capability availability does not install a skill. Select an active entry from
`listSkills()` and map its wire-shaped key to the SDK's `SkillRef`; if the
name exists in multiple sources, choose the intended source UUID explicitly.

## Error Handling

The SDK provides a hierarchy of error classes, all extending the base `MeerkatError`:

### MeerkatError

```ts
class MeerkatError extends Error {
  readonly code: string;
  readonly details?: unknown;
  readonly capabilityHint?: {
    capability_id: string;
    message: string;
  };

  constructor(
    code: string,
    message: string,
    details?: unknown,
    capabilityHint?: { capability_id: string; message: string },
  );
}
```

Base error class. The `code` field contains a machine-readable error code (e.g. `"VERSION_MISMATCH"`, `"NOT_CONNECTED"`, `"CAPABILITY_UNAVAILABLE"`). The optional `capabilityHint` suggests which capability needs to be enabled.

### CapabilityUnavailableError

```ts
class CapabilityUnavailableError extends MeerkatError {}
```

Thrown when a required capability is not available in the runtime (e.g. feature not compiled in, disabled by policy).

### SessionNotFoundError

```ts
class SessionNotFoundError extends MeerkatError {}
```

Thrown when a session ID does not exist in the runtime.

### SkillNotFoundError

```ts
class SkillNotFoundError extends MeerkatError {}
```

Thrown when a referenced skill cannot be found.

### BinaryIntegrityError

```ts
class BinaryIntegrityError extends MeerkatError {
  readonly asset: string;
  readonly path: string | null;
  readonly expectedSha256: string;
  readonly actualSha256: string;
}
```

Thrown with code `"BINARY_INTEGRITY_MISMATCH"` when the auto-downloaded `rkat-rpc` archive, the binary inside it, or the cached binary does not match the sha256 the package pins. `path` names the cached binary, or is `null` for a download. The SDK has deleted what failed and never falls back to another binary. See [The rkat-rpc binary](#the-rkat-rpc-binary).

### Error handling example

```ts
import {
  MeerkatClient,
  MeerkatError,
  CapabilityUnavailableError,
} from "@rkat/sdk";

const client = new MeerkatClient();

try {
  await client.connect();
  const session = await client.createSession("Hello");
  console.log(session.text);
} catch (err) {
  if (err instanceof CapabilityUnavailableError) {
    console.error("Missing capability:", err.message);
    if (err.capabilityHint) {
      console.error("Hint:", err.capabilityHint.message);
    }
  } else if (err instanceof MeerkatError) {
    console.error(`Meerkat error [${err.code}]: ${err.message}`);
  } else {
    throw err;
  }
} finally {
  await client.close();
}
```

## Version Compatibility

The SDK exports `CONTRACT_VERSION`, which equals the installed package version. During `connect()`, the SDK checks that the server's contract version is compatible:

- While the major version is `0`, minor versions must match exactly (e.g. SDK `0.1.x` requires server `0.1.x`).
- Once `1.0.0` is reached, major versions must match (standard semver).

```ts
import { CONTRACT_VERSION } from "@rkat/sdk";
console.log(CONTRACT_VERSION);  // the installed @rkat/sdk version
```

If the versions are incompatible, `connect()` throws a `MeerkatError` with code `"VERSION_MISMATCH"`.

## Config Management Example

```ts
const client = new MeerkatClient();
await client.connect();

// Read the current config.
const config = await client.getConfig();
console.log(config.generation, config.realm_id, config.config);

// Merge-patch a specific field without spreading the unknown config value.
const updated = await client.patchConfig(
  { max_tokens: 8192 },
  { expectedGeneration: config.generation },
);
console.log(updated.config);

await client.close();
```

## Skill Resources Example

A realm's `skills.resources` configuration states which filesystem skills
serve resources to its sessions (`skill_list_resources`,
`skill_read_resource`): a skill's own `references/*.md`, and one shared
Markdown document of a plugin for the skills an entry names. Write it with
`patchConfig` as a plain object; a skill is named by its key in the wire form
`{ source_uuid, skill_name }`, as `listSkills()` returns it:

```ts
const keys = Object.fromEntries(
  (await client.listSkills()).map((entry) => [entry.key.skill_name, entry.key]),
);
await client.patchConfig({
  skills: {
    resources: {
      skills: [keys["release-notes"]],
      shared_documents: [
        {
          plugin_root: "/opt/plugins/team",
          document: "docs/conventions.md",
          skills: [keys["release-notes"], keys["changelog"]],
        },
      ],
    },
  },
});
```

Each named skill then lists the document as `shared/docs/conventions.md`
under its own key; a skill the entry does not name is refused. The
declaration is in force for the next session, with no restart. The two tools
are builtin tools, which `rkat-rpc` offers a session unless it is created
with `enableBuiltins: false`. A declaration that cannot be
served is refused at the write: `MeerkatError` with code `"-32602"`, whose
`details` name the refused entry (`key`) and the `reason`. See the
[TypeScript SDK guide](https://docs.rkat.ai/sdks/typescript/overview#skill-resources).

## Structured Output Example

```ts
const client = new MeerkatClient();
await client.connect();

const session = await client.createSession("List three European capitals", {
  outputSchema: {
    type: "object",
    properties: {
      capitals: {
        type: "array",
        items: { type: "string" },
      },
    },
    required: ["capitals"],
  },
  structuredOutputRetries: 3,
});

// Parsed structured output (matches the schema).
console.log(session.structuredOutput);
// { capitals: ["Paris", "Berlin", "Madrid"] }

// Schema warnings from provider-specific validation issues.
if (session.lastResult.schemaWarnings) {
  for (const w of session.lastResult.schemaWarnings) {
    console.warn(`[${w.provider}] ${w.path}: ${w.message}`);
  }
}

await client.close();
```

## Multi-turn Conversation Example

```ts
const client = new MeerkatClient();
await client.connect();

// Create session with first turn.
const session = await client.createSession("My name is Alice.", {
  model: "claude-sonnet-5-5",
});

// Follow-up turns reuse the runtime-backed session handle.
const turn2 = await session.turn("What is my name?");
console.log(turn2.text);  // Should mention "Alice"

// Check session state.
const state = await client.readSession(session.id);
console.log(state);

// List all active sessions.
const sessions = await client.listSessions();
console.log(`Active sessions: ${sessions.length}`);

// Clean up.
await session.archive();
await client.close();
```

## License

MIT OR Apache-2.0
