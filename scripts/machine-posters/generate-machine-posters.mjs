#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const repoRoot = path.resolve(__dirname, "..", "..");
const outputDir = path.join(
  repoRoot,
  "docs/internal",
  "machine-posters",
);

const THEME = {
  bg: "#0b0d0f",
  shell: "#0f1317",
  plate: "#12171b",
  panel: "#141a1f",
  card: "#171e24",
  border: "#2d353c",
  grid: "rgba(234, 226, 214, 0.035)",
  ink: "#f4efe5",
  muted: "#b6aea0",
  faint: "#7d7a74",
  input: "#84bfd7",
  signal: "#d8aa57",
  effect: "#8cbe95",
  routed: "#cf6f52",
  local: "#7ab2c7",
  external: "#b7cf7b",
  sink: "#2b1212",
};

const MACHINE_SPECS = [
  {
    id: "meerkat_machine",
    title: "MeerkatMachine",
    // Canonical machine this poster represents. Cross-checked by `--check`
    // against the `dsl::dsl_<fn>()` call list in
    // crates/meerkat-machine-schema/src/catalog/mod.rs::canonical_machine_schemas so
    // that adding a canonical machine without a poster fails the drift gate.
    canonicalFn: "dsl_meerkat_machine",
    subtitle: "Lifecycle / Transition / Visibility / Effect Architecture",
    tlaPath: path.join(
      repoRoot,
      "specs",
      "machines",
      "meerkat_machine",
      "model.tla",
    ),
    contractPath: path.join(
      repoRoot,
      "specs",
      "machines",
      "meerkat_machine",
      "contract.md",
    ),
    catalogPath: path.join(
      repoRoot,
      "crates",
      "meerkat-machine-schema",
      "src",
      "catalog",
      "dsl",
      "meerkat_machine.rs",
    ),
    accent: "#c96d54",
    layout: {
      plate: { width: 1980, height: 1260 },
      phases: {
        Initializing: {
          x: 825,
          y: 54,
          w: 300,
          h: 84,
          subtitle: "bootstrap / zero state",
        },
        Idle: {
          x: 150,
          y: 280,
          w: 280,
          h: 94,
          subtitle: "registered, quiescent",
        },
        Attached: {
          x: 520,
          y: 248,
          w: 320,
          h: 116,
          subtitle: "runtime bound / ingress armed",
        },
        Running: {
          x: 830,
          y: 392,
          w: 410,
          h: 188,
          subtitle: "active work / interrupts / staged visibility",
          emphasis: true,
        },
        Retired: {
          x: 1390,
          y: 430,
          w: 280,
          h: 96,
          subtitle: "retired / no new work",
        },
        Stopped: {
          x: 1300,
          y: 790,
          w: 300,
          h: 94,
          subtitle: "executor halted / session remains",
        },
        Destroyed: {
          x: 860,
          y: 1060,
          w: 330,
          h: 112,
          subtitle: "terminal sink",
          sink: true,
        },
      },
      statePanels: {
        left: [
          {
            title: "Runtime Binding Plane",
            note: "Identity, work ownership, and the bound runtime envelope.",
            fields: [
              "session_id",
              "active_runtime_id",
              "active_fence_token",
              "active_generation",
              "active_work_id",
            ],
          },
          {
            title: "Control Fabric",
            note: "Wake, process, interrupt, shutdown, ingress, and drain latches.",
            fields: [
              "wake_pending",
              "process_pending",
              "interrupt_pending",
              "shutdown_pending",
              "peer_ingress_configured",
              "drain_running",
            ],
          },
        ],
        right: [
          {
            title: "Visibility Commit Pipeline",
            note: "Staged → active → committed filter promotion with witness tables.",
            fields: [
              "inherited_base_filter",
              "active_filter",
              "staged_filter",
              "active_requested_deferred_names",
              "staged_requested_deferred_names",
              "requested_witnesses",
              "filter_witnesses",
              "active_visibility_revision",
              "staged_visibility_revision",
              "committed_visibility_revision",
            ],
          },
          {
            title: "Peer Reachability Fabric",
            note: "Resolved peers, reachability table, and terminal send reasons.",
            fields: [
              "resolved_peer_keys",
              "peer_reachability",
              "peer_last_reason",
            ],
          },
        ],
      },
      groups: [
        {
          id: "lifecycle",
          title: "Lifecycle + Binding Spine",
          note: "The top-level movement between initialization, registration, binding, recovery, retirement, and destruction.",
          x: 36,
          y: 64,
          w: 430,
          columns: 1,
          anchors: ["Initializing", "Idle", "Attached", "Retired", "Stopped", "Destroyed"],
          triggers: [
            "Initialize",
            "RegisterSession",
            "UnregisterSession",
            "PrepareBindings",
            "Recover",
            "Retire",
            "Reset",
            "StopRuntimeExecutor",
            "Destroy",
            "Recycle",
          ],
        },
        {
          id: "run-boundary",
          title: "Run + Boundary Fabric",
          note: "Interrupt, defer-to-boundary cancellation, terminal work outcomes, and cross-kernel work ingress.",
          x: 620,
          y: 112,
          w: 620,
          columns: 2,
          anchors: ["Running", "Attached"],
          triggers: [
            "InterruptCurrentRun",
            "CancelAfterBoundary",
            "BoundaryApplied",
            "RunCompleted",
            "RunFailed",
            "RunCancelled",
          ],
        },
        {
          id: "visibility",
          title: "Visibility Revision Pipeline",
          note: "Filter staging, deferred tools, boundary promotion, the scoped tool grant gate, and surface delta handling.",
          x: 1420,
          y: 42,
          w: 500,
          columns: 2,
          anchors: ["Attached", "Running"],
          triggers: [
            "StagePersistentFilter",
            "RequestDeferredTools",
            "PublishCommittedVisibleSet",
            "ReplaceToolGrantGate",
            "ApplyToolGrantOpenSet",
            "ExtendToolGrantGate",
            "SurfaceStageAdd",
            "SurfaceStageGatedAdd",
            "SurfaceStageRemove",
            "SurfaceStageReload",
            "SurfaceApplyBoundary",
            "SurfaceMarkPendingSucceeded",
            "SurfaceMarkPendingFailed",
            "SurfaceCallStarted",
            "SurfaceCallFinished",
            "SurfaceFinalizeRemovalClean",
            "SurfaceFinalizeRemovalForced",
            "SurfaceSnapshotAligned",
            "SurfaceShutdown",
            "SurfaceRelease",
          ],
        },
        {
          id: "peer-drain",
          title: "Peer + Drain Interconnect",
          note: "Ingress context, drain liveness, reachability repair, and session-local drain control.",
          x: 1450,
          y: 430,
          w: 470,
          columns: 2,
          anchors: ["Attached", "Running", "Stopped"],
          triggers: [
            "SetPeerIngressContext",
            "NotifyDrainExited",
            "PeerRequestSent",
            "PeerRequestSendFailed",
            "Abort",
            "AbortAll",
            "Wait",
            "EnsureDrainRunning",
            "PeerReadyOp",
            "ProgressReportedOp",
          ],
        },
        {
          id: "query-ingress",
          title: "Ingress + Observation Surface",
          note: "Session queries, ingress acceptance, event publication, and boundary receipt inspection.",
          x: 42,
          y: 470,
          w: 450,
          columns: 1,
          anchors: ["Idle", "Attached", "Running"],
          triggers: [
            "EnsureSessionWithExecutor",
            "SetSilentIntents",
            "ContainsSession",
            "SessionHasExecutor",
            "SessionHasComms",
            "OpsLifecycleRegistry",
            "InputState",
            "ListActiveInputs",
            "Ingest",
            "PublishEvent",
            "RuntimeState",
            "LoadBoundaryReceipt",
            "AcceptWithCompletion",
            "AcceptWithoutWake",
          ],
        },
        {
          id: "execution",
          title: "Execution + LLM Return Fabric",
          note: "Prepare/commit/fail plus admission, primitive execution, tool-call return, and boundary exit paths.",
          x: 72,
          y: 810,
          w: 610,
          columns: 2,
          anchors: ["Running", "Attached"],
          triggers: [
            "Prepare",
            "Commit",
            "Fail",
            "QueueAccepted",
            "ConsumeOnAccept",
            "SupersedeInput",
            "CoalesceInput",
            "StartConversationRun",
            "StartImmediateAppend",
            "PrimitiveApplied",
            "LlmReturnedToolCalls",
            "LlmReturnedTerminal",
            "RegisterPendingOps",
            "ToolCallsResolved",
            "OpsBarrierSatisfied",
            "BoundaryContinue",
            "BoundaryComplete",
            "RecoverableFailure",
            "FatalFailure",
            "RetryRequested",
            "CancelNow",
            "CancellationObserved",
            "AcknowledgeTerminal",
          ],
        },
        {
          id: "terminal",
          title: "Terminal + Extraction Control",
          note: "Extraction branch, op provisioning, retirement, wait-all, and terminal collection.",
          x: 730,
          y: 840,
          w: 560,
          columns: 2,
          anchors: ["Running", "Retired", "Stopped"],
          triggers: [
            "TurnLimitReached",
            "BudgetExhausted",
            "TimeBudgetExceeded",
            "EnterExtraction",
            "ExtractionValidationPassed",
            "ExtractionValidationFailed",
            "ExtractionStart",
            "ForceCancelNoRun",
            "RegisterOp",
            "StartOp",
            "AbortOp",
            "CompleteOp",
            "FailOp",
            "CancelOp",
            "RetireRequestedOp",
            "RetireCompletedOp",
            "CollectCompletedOp",
            "RequestWaitAll",
            "CancelWaitAll",
            "ClassifyExternalEnvelope",
            "ClassifyPlainEvent",
          ],
        },
      ],
    },
  },
  {
    id: "mob_machine",
    title: "MobMachine",
    canonicalFn: "dsl_mob_machine",
    subtitle: "Identity / Runtime / Flow / Orchestration Architecture",
    tlaPath: path.join(
      repoRoot,
      "specs",
      "machines",
      "mob_machine",
      "model.tla",
    ),
    contractPath: path.join(
      repoRoot,
      "specs",
      "machines",
      "mob_machine",
      "contract.md",
    ),
    catalogPath: path.join(
      repoRoot,
      "crates",
      "meerkat-machine-schema",
      "src",
      "catalog",
      "dsl",
      "mob_machine.rs",
    ),
    accent: "#6d8fa0",
    layout: {
      plate: { width: 1880, height: 1220 },
      phases: {
        Running: {
          x: 760,
          y: 350,
          w: 420,
          h: 190,
          subtitle: "active members / runs / loops / subscriptions",
          emphasis: true,
        },
        Stopped: {
          x: 1210,
          y: 790,
          w: 300,
          h: 92,
          subtitle: "runtime stopped / state retained",
        },
        Completed: {
          x: 1430,
          y: 530,
          w: 290,
          h: 92,
          subtitle: "mob terminalized",
        },
        Destroyed: {
          x: 800,
          y: 1040,
          w: 340,
          h: 110,
          subtitle: "terminal sink",
          sink: true,
        },
      },
      statePanels: {
        left: [
          {
            title: "Identity Runtime Plane",
            note: "Stable identity, active runtime incarnation, fence, generation, and inflight work.",
            fields: [
              "active_identity",
              "active_runtime_id",
              "active_fence_token",
              "current_generation",
              "inflight_work_id",
            ],
          },
          {
            title: "Operator + Orchestrator Counters",
            note: "Membership, spawn pressure, retirement pressure, and kickoff intent.",
            fields: [
              "active_member_count",
              "pending_spawn_count",
              "retiring_member_count",
              "coordinator_bound",
              "kickoff_pending",
            ],
          },
        ],
        right: [
          {
            title: "Execution Fabric",
            note: "Run, frame, loop, and wiring occupancy inside the orchestration core.",
            fields: [
              "active_run_count",
              "active_frame_count",
              "active_loop_count",
              "wiring_edge_count",
            ],
          },
          {
            title: "Task + Event Surface",
            note: "Task board volume and event subscription pressure.",
            fields: ["task_count", "event_subscription_count"],
          },
        ],
      },
      groups: [
        {
          id: "lifecycle-ops",
          title: "Lifecycle + Operator Control",
          note: "Direct operator/runtime commands that alter mob lifecycle and runtime ownership.",
          x: 32,
          y: 60,
          w: 430,
          columns: 1,
          anchors: ["Running", "Stopped", "Completed", "Destroyed"],
          triggers: [
            "BeginSpawnExec",
            "Retire",
            "Respawn",
            "RetireAll",
            "Stop",
            "Resume",
            "Complete",
            "Reset",
            "Destroy",
            "Shutdown",
            "ForceCancel",
          ],
        },
        {
          id: "runtime-bridge",
          title: "Runtime Bridge Observations",
          note: "Seam-fed runtime notices and member-lifecycle proxy signals that keep the mob model honest.",
          x: 520,
          y: 62,
          w: 620,
          columns: 2,
          anchors: ["Running", "Stopped", "Completed", "Destroyed"],
          triggers: [
            "ObserveRuntimeReady",
            "SubmitWork",
            "CancelWork",
            "CancelAllWork",
            "AdmitDestroyMemberRetire",
            "ObserveRuntimeRetired",
            "DestroyMob",
            "ObserveRuntimeDestroyed",
          ],
        },
        {
          id: "orchestrator",
          title: "Orchestrator Control Matrix",
          note: "Coordinator lifecycle, kickoff choreography, peer exposure, and runtime stop/failure handling.",
          x: 1340,
          y: 58,
          w: 500,
          columns: 2,
          anchors: ["Running", "Completed", "Destroyed"],
          triggers: [
            "MarkCompleted",
            "BeginCleanup",
            "FinishCleanup",
            "InitializeOrchestrator",
            "BindCoordinator",
            "UnbindCoordinator",
            "StageSpawn",
            "CompleteSpawn",
            "StopOrchestrator",
            "ResumeOrchestrator",
            "DestroyOrchestrator",
            "ForceCancelMember",
            "MemberPeerExposed",
            "MemberTerminalized",
            "OperationPeerTrusted",
            "PeerInputAdmitted",
            "KickoffMarkPending",
            "KickoffMarkStarting",
            "KickoffResolveStarted",
            "KickoffResolveCallbackPending",
            "KickoffResolveFailed",
            "KickoffCancelRequested",
            "KickoffClear",
          ],
        },
        {
          id: "topology-turns",
          title: "Topology + Turn Surface",
          note: "Wiring graph changes, external/internal turns, and spawn policy.",
          x: 34,
          y: 470,
          w: 430,
          columns: 1,
          anchors: ["Running"],
          triggers: [
            "WireMembers",
            "WireMembersWithTrust",
            "UnwireMembers",
            "WireExternalPeer",
            "UnwireExternalPeer",
            "SetSpawnPolicy",
          ],
        },
        {
          id: "event-surface",
          title: "Event Surface",
          note: "Query/control slab for rosters, streams, snapshots, and provenance recording.",
          x: 1380,
          y: 430,
          w: 460,
          columns: 2,
          anchors: ["Running"],
          triggers: [
            "RosterSnapshot",
            "ListMembers",
            "ListMembersIncludingRetiring",
            "ListAllMembers",
            "MemberStatus",
            "SubscribeAgentEvents",
            "SubscribeAllAgentEvents",
            "SubscribeMobEvents",
            "PollEvents",
            "ReplayAllEvents",
            "RecordOperatorActionProvenance",
            "GetMember",
          ],
        },
        {
          id: "flow-engine",
          title: "Flow Engine Plate",
          note: "Run creation, dispatch, target outcomes, and step-level control semantics.",
          x: 430,
          y: 760,
          w: 630,
          columns: 2,
          anchors: ["Running"],
          triggers: [
            "RunFlow",
            "CancelFlow",
            "FlowStatus",
            "StartFlow",
            "CompleteFlow",
            "CreateRun",
            "StartRun",
            "FinishRun",
            "CreateRunSeed",
            "ClassifyFlowRunTerminality",
            "ClassifyFlowRunPublicResult",
            "ClassifyFlowStepTerminality",
            "ClassifyStepOutputFault",
            "AuthorizeFlowRunReducerCommand",
            "ResolveFlowDelegationEdgeAdmission",
          ],
        },
        {
          id: "frame-loop",
          title: "Frame + Loop Fabric",
          note: "Ready/pending frame queues, root/body frame lifecycles, node terminals, and loop control.",
          x: 1080,
          y: 820,
          w: 760,
          columns: 2,
          anchors: ["Running", "Completed"],
          triggers: [
            "CreateFrameSeed",
            "ClassifyFlowFrameTerminalStatus",
            "AuthorizeFlowFrameReducerCommand",
            "CreateLoopSeed",
            "RecordLoopBodyFrameCompleted",
            "RecordLoopUntilConditionMet",
            "RecordLoopUntilConditionFailed",
            "AuthorizeLoopIterationReducerCommand",
          ],
        },
      ],
    },
  },
  {
    id: "grant_authority",
    title: "GrantAuthorityMachine",
    canonicalFn: "dsl_grant_authority_machine",
    subtitle: "Host-authenticated grants / optional durable journal / exact consumption receipts",
    tlaPath: path.join(repoRoot, "specs", "machines", "grant_authority", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "grant_authority", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "grant_authority.rs"),
    accent: "#8cbe95",
    layout: {
      plate: { width: 1800, height: 1010 },
      phases: {
        Unconfigured: {
          x: 710,
          y: 110,
          w: 380,
          h: 100,
          subtitle: "no configured root or namespace",
        },
        Active: {
          x: 730,
          y: 400,
          w: 340,
          h: 130,
          subtitle: "retained grant records and revocations",
          emphasis: true,
        },
        Uncertain: {
          x: 420,
          y: 660,
          w: 320,
          h: 110,
          subtitle: "an append's outcome is unknown; changes and use refused",
        },
        Released: {
          x: 1060,
          y: 660,
          w: 320,
          h: 110,
          subtitle: "terminal: custody ended at the host's close",
        },
      },
      statePanels: {
        left: [
          {
            title: "Configured Owner Identity",
            note: "The host selects the root, namespace and generation; these fields do not authenticate a caller.",
            fields: ["root", "namespace", "generation", "revision"],
          },
        ],
        right: [
          {
            title: "Immutable Grant Facts",
            note: "Records remain after revocation; descendants are checked against the retained chain at issue and use.",
            fields: ["records", "revoked"],
          },
        ],
      },
      groups: [
        {
          id: "configuration",
          title: "Host-selected Root + Namespace",
          note: "Configure once from Unconfigured; positive generation is required. This is not an authentication operation.",
          x: 40,
          y: 70,
          w: 510,
          columns: 1,
          anchors: ["Unconfigured", "Active"],
          triggers: ["Configure"],
        },
        {
          id: "issuance",
          title: "Issuance + Exact Attenuation",
          note: "IssueRoot binds the configured root. IssueChild checks the actual unrevoked chain at current host time and the checked restriction relation.",
          x: 1250,
          y: 70,
          w: 510,
          columns: 1,
          anchors: ["Active"],
          triggers: ["IssueRoot", "IssueChild"],
        },
        {
          id: "revocation",
          title: "Revocation / Retained Record Identity",
          note: "Root or original issuer may revoke an exact retained record; repeated revoke is idempotent. Use checks every ancestor.",
          x: 40,
          y: 470,
          w: 340,
          columns: 1,
          anchors: ["Active"],
          triggers: ["Revoke"],
        },
        {
          id: "resolution",
          title: "Resolve and Consume",
          note: "ResolveUse checks the retained chain. ConsumeUse emits a verdict for the exact leaf. Durable admission also needs journal acknowledgement.",
          x: 1420,
          y: 470,
          w: 340,
          columns: 1,
          anchors: ["Active"],
          triggers: ["ResolveUse", "ConsumeUse"],
        },
        {
          id: "custody-end",
          title: "Custody End / Close Or Uncertain Append",
          note: "The host's close releases custody after its last change; the owner frees the store's lease. An uncertain append ends it too. Every later change and use is refused; a successor restores what the store retained.",
          x: 440,
          y: 820,
          w: 920,
          columns: 2,
          anchors: ["Active", "Uncertain", "Released"],
          triggers: ["ReleaseCustody", "RecordUncertainAppend"],
        },
      ],
    },
  },
  {
    id: "tool_grant_lifecycle",
    title: "ToolGrantLifecycleMachine",
    canonicalFn: "dsl_tool_grant_lifecycle_machine",
    subtitle: "One scoped tool grant / clock-free / expiry, revocation and run end are terminal / use is admitted per call, in its run",
    tlaPath: path.join(repoRoot, "specs", "machines", "tool_grant_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "tool_grant_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "tool_grant_lifecycle.rs"),
    accent: "#d9a95f",
    layout: {
      plate: { width: 1800, height: 1110 },
      phases: {
        Unissued: {
          x: 710,
          y: 110,
          w: 380,
          h: 100,
          subtitle: "no grant issued on this record",
        },
        Active: {
          x: 730,
          y: 380,
          w: 340,
          h: 130,
          subtitle: "issued, deadline not yet observed",
          emphasis: true,
        },
        Expired: {
          x: 420,
          y: 650,
          w: 320,
          h: 110,
          subtitle: "terminal: observed at or after the deadline",
        },
        Revoked: {
          x: 1060,
          y: 650,
          w: 320,
          h: 110,
          subtitle: "terminal: revoked before the deadline",
        },
        RunEnded: {
          x: 740,
          y: 880,
          w: 320,
          h: 110,
          subtitle: "terminal: its run ended before the deadline",
        },
      },
      statePanels: {
        left: [
          {
            title: "Fixed Window",
            note: "Issued once; the deadline never moves. Every input carries the host's time observation.",
            fields: ["grant_id", "issued_at_ms", "expires_at_ms"],
          },
          {
            title: "Run Scope",
            note: "Set only by Issue, never moved: the run a run-scoped grant admits uses of.",
            fields: ["run_scope"],
          },
        ],
        right: [
          {
            title: "Latched End",
            note: "An ended grant records when and why it ended; no input revives it, a clock rollback included.",
            fields: ["ended_at_ms", "end_reason"],
          },
        ],
      },
      groups: [
        {
          id: "issuance",
          title: "Issue Against The Maximum Lifetime",
          note: "A non-empty future window no longer than the host maximum. An issued record refuses a second issue.",
          x: 40,
          y: 70,
          w: 510,
          columns: 1,
          anchors: ["Unissued", "Active"],
          triggers: ["Issue"],
        },
        {
          id: "use-admission",
          title: "Per-call Use Admission",
          note: "A use before the deadline is admitted; the first use at or after it records the expiry and is refused.",
          x: 1250,
          y: 70,
          w: 510,
          columns: 1,
          anchors: ["Active", "Expired", "Revoked"],
          triggers: ["AdmitUse"],
        },
        {
          id: "deadline",
          title: "Deadline Drivers",
          note: "The deadline timer and list or audit reads apply Expire; an early fire is a byte-identical no-op. Boundaries and dispatches apply AdmitUse.",
          x: 40,
          y: 470,
          w: 340,
          columns: 1,
          anchors: ["Active", "Expired"],
          triggers: ["Expire"],
        },
        {
          id: "revocation",
          title: "Revocation Before The Deadline",
          note: "An operator's revoke, or the end of the grant's subject (end reason SubjectEnded, whose uses are refused as ended with it). Either at or after the deadline records expiry instead; settled grants ignore both.",
          x: 1420,
          y: 470,
          w: 340,
          columns: 1,
          anchors: ["Active", "Revoked"],
          triggers: ["Revoke", "EndWithSubject"],
        },
        {
          id: "run-scope",
          title: "Run Scope",
          note: "A run-scoped grant admits uses of its own run only. The end of its run, or a use of a later run, ends it; a use outside any run is refused and ends nothing. At or after the deadline a run end records the expiry.",
          x: 40,
          y: 820,
          w: 600,
          columns: 1,
          anchors: ["Active", "RunEnded"],
          triggers: ["EndRun", "AdmitUse"],
        },
      ],
    },
  },
  {
    id: "durable_decision",
    title: "DurableDecisionMachine",
    canonicalFn: "dsl_durable_decision_machine",
    subtitle: "One durable decision / sealed binding / attested decision / permit settles across the deadline / one owed notice",
    tlaPath: path.join(repoRoot, "specs", "machines", "durable_decision", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "durable_decision", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "durable_decision.rs"),
    accent: "#b79ad6",
    layout: {
      plate: { width: 1800, height: 1170 },
      phases: {
        Unheld: {
          x: 720,
          y: 60,
          w: 360,
          h: 96,
          subtitle: "no decision held on this record",
        },
        Open: {
          x: 720,
          y: 300,
          w: 360,
          h: 128,
          subtitle: "binding sealed; awaiting an attested decision",
          emphasis: true,
        },
        Approved: {
          x: 720,
          y: 560,
          w: 360,
          h: 128,
          subtitle: "attested approval; held request not yet executed",
          emphasis: true,
        },
        Rejected: {
          x: 60,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "attested rejection",
        },
        Withdrawn: {
          x: 400,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "requester or host withdrew it",
        },
        Expired: {
          x: 740,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "deadline passed with nothing executed",
        },
        ExecutionRefused: {
          x: 1080,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "owner refused it, or its approver is no longer current",
        },
        Executed: {
          x: 1420,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "held request executed once",
        },
      },
      statePanels: {
        left: [
          {
            title: "Sealed Binding",
            note: "Set once by Hold and compared by every later input; a replayed hold must match it exactly.",
            fields: [
              "decision_id",
              "deadline_at_ms",
              "subject_digest",
              "operation_id",
              "request_digest",
              "requester",
              "approver_id",
              "reviewer",
            ],
          },
          {
            title: "Stage + Presentation",
            note: "Who decides now, and whether a complete presentation of the held subject reached them; a human decision observed before the approver's first presentation is refused.",
            fields: ["stage", "first_presented_to_approver_at_ms", "presented_to_reviewer"],
          },
        ],
        right: [
          {
            title: "Attested Outcome",
            note: "Evidence and decision time are recorded together; every end records its time.",
            fields: ["evidence_digest", "decided_at_ms", "ended_at_ms"],
          },
          {
            title: "Permit + Executed Fact",
            note: "A permit is issued only before the deadline and only while the approver who decided is still current; while one is outstanding the decision waits for the owner's settlement.",
            fields: ["permit_issued", "executed_request_digest"],
          },
          {
            title: "Owed Requester Notice",
            note: "Owed once when a decision with a routable requester ends; settled by its receipt.",
            fields: ["notice"],
          },
        ],
      },
      groups: [
        {
          id: "hold",
          title: "Hold + Sealed Binding",
          note: "Hold opens the decision in its human or review stage; the same binding replays, another one conflicts.",
          x: 40,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Unheld", "Open"],
          triggers: ["Hold"],
        },
        {
          id: "presentation",
          title: "Presentation of the Held Subject",
          note: "Only a complete presentation of the held digest to the party that decides now counts.",
          x: 40,
          y: 330,
          w: 540,
          columns: 1,
          anchors: ["Open"],
          triggers: ["Present"],
        },
        {
          id: "decision",
          title: "Attested Decision + Review",
          note: "An eligible human other than the requester, or the sealed reviewer, decides with evidence; the first valid decision wins.",
          x: 40,
          y: 600,
          w: 540,
          columns: 1,
          anchors: ["Open", "Approved", "Rejected"],
          triggers: ["Decide", "Review"],
        },
        {
          id: "execution",
          title: "Execution Permit + Executed Fact",
          note: "The machine plans execution and issues a permit for the held request. An unreadable receipt keeps the permit outstanding past its deadline. Only matching evidence settles it.",
          x: 1220,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Approved", "Executed", "ExecutionRefused", "Expired"],
          triggers: ["PlanExecutor", "AuthorizeExecution", "ObserveExecution"],
        },
        {
          id: "deadline",
          title: "Deadline + Withdrawal",
          note: "Any touch at or after the deadline records the expiry, unless a permit is outstanding. Only the requester or the host withdraws.",
          x: 1220,
          y: 430,
          w: 540,
          columns: 1,
          anchors: ["Open", "Approved", "Expired", "Withdrawn"],
          triggers: ["Expire", "Withdraw"],
        },
        {
          id: "notice",
          title: "Owed Notice, Cleanup + Reply",
          note: "Ended decisions owe one notice; its receipt settles it, and a replayed receipt is idempotent. An owner opens a cleanup under its permit and settles it after the end; an executed decision settles one reply by digest.",
          x: 1220,
          y: 730,
          w: 540,
          columns: 1,
          anchors: ["Approved", "Rejected", "Expired", "Withdrawn", "Executed", "ExecutionRefused"],
          triggers: ["SettleNotice", "OweCleanup", "SettleCleanup", "SettleReply"],
        },
      ],
    },
  },
  {
    id: "work_order_lifecycle",
    title: "WorkOrderLifecycleMachine",
    canonicalFn: "dsl_work_order_lifecycle_machine",
    subtitle: "One work order / clock-free and host-free / every refusal an existing wire code / a fact not read is asked for by name",
    tlaPath: path.join(repoRoot, "specs", "machines", "work_order_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "work_order_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "work_order_lifecycle.rs"),
    accent: "#7fb6a4",
    layout: {
      plate: { width: 1800, height: 1310 },
      phases: {
        Absent: {
          x: 720,
          y: 60,
          w: 360,
          h: 96,
          subtitle: "no order stands under this id",
        },
        Offered: {
          x: 720,
          y: 300,
          w: 360,
          h: 128,
          subtitle: "version 1; the intended acceptor has not decided",
          emphasis: true,
        },
        Accepted: {
          x: 720,
          y: 560,
          w: 360,
          h: 128,
          subtitle: "version 2; the acceptor holds the subject until closure",
          emphasis: true,
        },
        Declined: {
          x: 60,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "terminal: the intended acceptor declined",
        },
        Withdrawn: {
          x: 400,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "terminal: the offerer took the offer back",
        },
        Superseded: {
          x: 740,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "terminal: the offerer replaced it",
        },
        Expired: {
          x: 1080,
          y: 1010,
          w: 300,
          h: 110,
          subtitle: "terminal: the offer's stated time ran out",
        },
        Closed: {
          x: 400,
          y: 1160,
          w: 300,
          h: 110,
          subtitle: "terminal: closed by the holder, or handed on",
        },
        Lapsed: {
          x: 740,
          y: 1160,
          w: 300,
          h: 110,
          subtitle: "terminal: the holder holds the subject no longer",
        },
        Severed: {
          x: 1080,
          y: 1160,
          w: 300,
          h: 110,
          subtitle: "terminal: the holder's pinned seat ended",
        },
      },
      statePanels: {
        left: [
          {
            title: "The Version Fence",
            note: "1 at the offer, one more at every move. An input of a party states the version it read; another version is refused before the phase is looked at.",
            fields: ["version"],
          },
          {
            title: "The Offer's Stated Time",
            note: "Set by the offer, never moved. An offer stands until its stated instant and not at it.",
            fields: ["offer_expires_at_utc_ms"],
          },
        ],
        right: [
          {
            title: "The Two Parties' Kinds",
            note: "Pinned by the offer: an owner of the graph without a seat, a mob member with one, or the counterpart of an exchange. Who the parties are is the shell's comparison, reported as the actor's relation.",
            fields: ["offerer_kind", "acceptor_kind"],
          },
        ],
      },
      groups: [
        {
          id: "offer",
          title: "Offer: The Offerer First, Then The Acceptor",
          note: "The bound actor, the stated time, the offerer's own standing and the two parties answer before anything is asked about the acceptor. A mob member needs a seat and an apply to exactly that seat; whatever else is wrong on its side is the one refusal.",
          x: 40,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Absent", "Offered"],
          triggers: ["Offer"],
        },
        {
          id: "decision",
          title: "One Decision Ends An Offer",
          note: "The acceptor accepts or declines, the offerer withdraws or replaces: the party, then the version, then the phase. An accept stands on the acceptor's standing with the host; a decline and a withdrawal only release. An offer to the other side of an exchange is decided there.",
          x: 40,
          y: 330,
          w: 540,
          columns: 1,
          anchors: ["Offered", "Accepted", "Declined", "Withdrawn", "Superseded"],
          triggers: ["Accept", "Decline", "Withdraw", "Supersede"],
        },
        {
          id: "offer-time",
          title: "The Offer's Time",
          note: "No timer ends an offer. The accept, decline or withdrawal that meets an offer past its time records the expiry and is refused; an expiry reported before the time is no input.",
          x: 40,
          y: 710,
          w: 540,
          columns: 1,
          anchors: ["Offered", "Expired"],
          triggers: ["Expire"],
        },
        {
          id: "closure",
          title: "Closure By The Holder",
          note: "The holder closes while it holds the subject and its standing holds. A holder that holds no longer cannot close: its closure records the lapse and is refused. A successor the holder offered hands the order over.",
          x: 1220,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Accepted", "Closed", "Lapsed"],
          triggers: ["Close", "HandOver"],
        },
        {
          id: "holder-gone",
          title: "A Holder That Is Gone",
          note: "The offerer, or a principal the host marked as an operator that is no party of the order, ends an accepted order. A holder that holds no longer is a lapse. A holder that still has the claim is severed only where the host knows its pinned seat to have ended: refused against a seat that stands, nothing ended where the host cannot tell.",
          x: 1220,
          y: 380,
          w: 540,
          columns: 1,
          anchors: ["Accepted", "Lapsed", "Severed"],
          triggers: ["Sever", "Lapse"],
        },
        {
          id: "read",
          title: "How A Read Stands",
          note: "A read moves nothing: an offer past its time, a subject ended outside the order and a holder that holds no longer are read as such while the stored phase stands.",
          x: 1220,
          y: 710,
          w: 540,
          columns: 1,
          anchors: ["Offered", "Accepted"],
          triggers: ["ClassifyStanding"],
        },
      ],
    },
  },
  {
    id: "work_ruling_lifecycle",
    title: "WorkRulingLifecycleMachine",
    canonicalFn: "dsl_work_ruling_lifecycle_machine",
    subtitle: "One proposal and the ruling on it / host-free and store-free / only the bound decider rules / history survives withdrawal",
    tlaPath: path.join(repoRoot, "specs", "machines", "work_ruling_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "work_ruling_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "work_ruling_lifecycle.rs"),
    accent: "#b6a47f",
    layout: {
      plate: { width: 1800, height: 1500 },
      phases: {
        Absent: {
          x: 720,
          y: 60,
          w: 360,
          h: 96,
          subtitle: "no proposal stands under this id",
        },
        Proposed: {
          x: 720,
          y: 280,
          w: 360,
          h: 128,
          subtitle: "put to the decider; answers are taken",
          emphasis: true,
        },
        Ruled: {
          x: 720,
          y: 520,
          w: 360,
          h: 128,
          subtitle: "the decider ruled; the ruling is operative",
          emphasis: true,
        },
        Superseded: {
          x: 720,
          y: 780,
          w: 360,
          h: 110,
          subtitle: "a later ruling replaced it",
        },
        Revoked: {
          x: 720,
          y: 950,
          w: 360,
          h: 110,
          subtitle: "the original decider revoked the ruling",
        },
        Spent: {
          x: 720,
          y: 1120,
          w: 360,
          h: 110,
          subtitle: "one identified action used the approval",
        },
        Deleted: {
          x: 720,
          y: 1290,
          w: 360,
          h: 110,
          subtitle: "soft deletion keeps the audit history",
        },
      },
      statePanels: {
        left: [
          {
            title: "What The Ruling Replaced",
            note: "Set by the ruling and never moved: whether it replaced another ruling. Before a ruling nothing was replaced.",
            fields: ["replaced_another"],
          },
        ],
        right: [],
      },
      groups: [
        {
          id: "voices",
          title: "Propose And Answer: Every Party That Takes Part",
          note: "The responsible party, the decider, a consulted and an informed participant propose and answer: the party, then the version of the responsibility, then the proposal's state. An answer leaves the proposal as it is. It tells, and decides nothing.",
          x: 40,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Absent", "Proposed"],
          triggers: ["Propose", "Answer"],
        },
        {
          id: "ruling",
          title: "Rule: The Bound Decider, And Nobody Else",
          note: "A party that is not the decider is told so in every phase, before the version, the proposal and the host. Then the proposal within the decider's bound scope, the exceptions within the affected work, what the ruling replaces, and the host's grant answer last, asked for by name.",
          x: 1220,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Proposed", "Ruled"],
          triggers: ["Rule"],
        },
        {
          id: "replacement",
          title: "A Replaced Ruling Stays",
          note: "Only an operative ruling of the same responsibility is replaced, by the commit of the ruling that names it. The replaced ruling can never become operative again.",
          x: 1220,
          y: 620,
          w: 540,
          columns: 1,
          anchors: ["Ruled", "Superseded"],
          triggers: ["Supersede"],
        },
        {
          id: "withdrawal",
          title: "Revoke, Spend Or Delete",
          note: "The original decider needs the current binding, version and grant. Only an eligible one-time approval can be spent. Soft deletion preserves every prior step.",
          x: 40,
          y: 880,
          w: 540,
          columns: 1,
          anchors: ["Ruled", "Revoked", "Spent", "Deleted"],
          triggers: ["Withdraw"],
        },
      ],
    },
  },
  {
    id: "work_responsibility_lifecycle",
    title: "WorkResponsibilityLifecycleMachine",
    canonicalFn: "dsl_work_responsibility_lifecycle_machine",
    subtitle: "One responsibility / host-free and store-free / opened by the seat the host seats now / taken over on the host's answer, after the host wrote the use",
    tlaPath: path.join(repoRoot, "specs", "machines", "work_responsibility_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "work_responsibility_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "work_responsibility_lifecycle.rs"),
    accent: "#a47fb6",
    layout: {
      plate: { width: 1800, height: 1000 },
      phases: {
        Absent: {
          x: 720,
          y: 80,
          w: 360,
          h: 96,
          subtitle: "no responsibility stands under this id",
        },
        Held: {
          x: 720,
          y: 420,
          w: 360,
          h: 128,
          subtitle: "a party answers for the work; one version more at every move",
          emphasis: true,
        },
      },
      statePanels: {
        left: [
          {
            title: "The Version Fence",
            note: "1 when it is opened, one more at every committed input on it and on its proposals. An input of a party states the version it read; a take-over's version is looked at only once the host answered that the party succeeds, and the use of its succession is asked only at the version that stands.",
            fields: ["version"],
          },
        ],
        right: [
          {
            title: "What Was Recorded",
            note: "Whether a decider is recorded (set by the first binding, on the host's grant answer) and whether the record was created as the child of a delegation (set at its creation, never moved).",
            fields: ["decider_bound", "delegated"],
          },
        ],
      },
      groups: [
        {
          id: "opening",
          title: "Open: The Seat The Host Seats Now",
          note: "A bound owner of this graph that holds the work, and only where no responsibility stands for it. A mob member opens only as the seat the host seats now: the work is held under its key, which names no seat. The child of a delegation is created by the delegation's commit.",
          x: 40,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Absent", "Held"],
          triggers: ["Open", "OpenDelegated"],
        },
        {
          id: "responsible",
          title: "The Responsible Party's Inputs",
          note: "Delegating, naming a consulted or an informed participant and recording the decider: the responsible party alone, at the version it read. A named party is pinned first, a mob member on the seat the host answers; a decider is recorded only on the host's grant answer.",
          x: 1220,
          y: 60,
          w: 540,
          columns: 1,
          anchors: ["Held"],
          triggers: ["Delegate", "Name", "BindDecider"],
        },
        {
          id: "succession",
          title: "Take-Over And The Next Version",
          note: "Only the member the host seated on the responsibility takes it over, and where none stands the answer is the one a party that does not succeed gets. The host writes the use of the succession in its record before the take-over is made: the take-over is made only on a use that is written, a used row with no take-over made on it is completed with no second use, and one with a take-over made on it is spent. A committed step of one of its proposals takes the responsibility's next version.",
          x: 1220,
          y: 600,
          w: 540,
          columns: 1,
          anchors: ["Held"],
          triggers: ["TakeOver", "RecordProposalStep"],
        },
      ],
    },
  },
  {
    id: "work_exchange_lifecycle",
    title: "WorkExchangeLifecycleMachine",
    canonicalFn: "dsl_work_exchange_lifecycle_machine",
    subtitle: "The applied exchange declaration of one host realm / host-free and store-free / a row admits a use only in a run that declared the table / no way out of the marked phase without an input",
    tlaPath: path.join(repoRoot, "specs", "machines", "work_exchange_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "work_exchange_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "work_exchange_lifecycle.rs"),
    accent: "#7f93b6",
    layout: {
      plate: { width: 1800, height: 1460 },
      phases: {
        Closed: {
          x: 720,
          y: 60,
          w: 360,
          h: 96,
          subtitle: "the run is not opened",
        },
        Candidate: {
          x: 520,
          y: 240,
          w: 340,
          h: 110,
          subtitle: "speaks for no composition: reads once, applies nothing; its only way out is a refused launch",
        },
        Refused: {
          x: 940,
          y: 240,
          w: 340,
          h: 110,
          subtitle: "terminal: the launch was refused",
        },
        Idle: {
          x: 720,
          y: 440,
          w: 360,
          h: 128,
          subtitle: "the run speaks; no change is under way",
          emphasis: true,
        },
        Reading: {
          x: 720,
          y: 660,
          w: 360,
          h: 110,
          subtitle: "a read of the record is handed in, row by row",
        },
        Declaring: {
          x: 720,
          y: 860,
          w: 360,
          h: 110,
          subtitle: "a declaration is handed in over the record as read",
        },
        Marked: {
          x: 720,
          y: 1060,
          w: 360,
          h: 128,
          subtitle: "an apply or the launch marked its rows and is inside its record's write",
          emphasis: true,
        },
        Unresolved: {
          x: 520,
          y: 1280,
          w: 340,
          h: 110,
          subtitle: "a write of no known outcome: the marks stand, and a newly named member is not known, until the record is read again",
        },
        Settling: {
          x: 940,
          y: 1280,
          w: 340,
          h: 110,
          subtitle: "a settle is inside its record's write",
        },
      },
      statePanels: {
        left: [
          {
            title: "Fixed At The Open",
            note: "Whether the launch speaks for its composition, whether the host's records keep the realm's document, and the number of withdrawn rows over which no row of a new generation is put in force.",
            fields: ["speaks", "keeps_document", "withdrawn_limit"],
          },
          {
            title: "The Table",
            note: "What the record holds, as read in this run: the applied revision and every row by its reference, with its pair id, its generation and its authority; in force, withdrawn (and since which revision) or staged by a declaration under way; and the settled entries: for each pair id the highest generation of it that was settled, and nothing else.",
            fields: [
              "record",
              "read_malformed",
              "revision",
              "row_pair",
              "row_generation",
              "row_offering_mob",
              "row_accepting_mob",
              "row_offerers",
              "row_offerer_members",
              "row_acceptor",
              "row_route",
              "row_route_name",
              "row_withdrawn_at",
              "in_force_set",
              "withdrawn_set",
              "staged_set",
              "in_force_row",
              "settled_generation",
            ],
          },
        ],
        right: [
          {
            title: "The Launch",
            note: "What became of the declaration the launch carried and at which revision it was declared, and the revision the latest apply answered at in this run (0 while none did). A row admits a use only where the table stands at one of the two revisions; a seat mark answers a new offer as applied, and admits a member's own offer, only by a row in force that stood at that apply's pin.",
            fields: ["launch", "launch_revision", "pinned_revision"],
          },
          {
            title: "A Declaration Under Way",
            note: "Its revision, whose it is, the pairs it declared, the rows in force it does not keep, the rows it keeps with other content and the members its new rows newly name. Empty outside a declaration and its write.",
            fields: [
              "staged_revision",
              "for_launch",
              "declared_pairs",
              "declaration_differs",
              "to_withdraw",
              "content_changed",
              "staged_naming",
              "staged_naming_mobs",
              "staged_naming_mob",
              "staged_naming_name",
            ],
          },
          {
            title: "Marks",
            note: "The rows an apply or the launch changes or removes and the members it newly names, from its mark until the record is read again; the row a settle writes out; and the seat an apply pinned for each member a row names, forgotten at every load of the member's mob. For a new offer a withdrawn row names nobody.",
            fields: [
              "marked_rows",
              "naming",
              "naming_mobs",
              "naming_mob",
              "naming_name",
              "settling",
              "accepting_seat",
              "accepting_mob",
              "accepting_name",
              "offering_seat",
              "offering_mob",
              "offering_name",
            ],
          },
        ],
      },
      groups: [
        {
          id: "record",
          title: "The Run And The Record",
          note: "The run is opened once. Every read exchanges the whole table for the record, row by row, and clears what an apply marked; a record that is no table of this release puts no row in force and keeps no mark. A launch that speaks for no composition reads once.",
          x: 40,
          y: 60,
          w: 440,
          columns: 1,
          anchors: ["Closed", "Idle", "Reading"],
          triggers: ["Open", "BeginRecordRead", "AdoptRow", "AdoptSettled", "EndRecordRead"],
        },
        {
          id: "declaration",
          title: "A Declaration: The Table's Step",
          note: "A lower revision is a rollback. At the applied revision it is the same declaration or a conflict. At a higher one a row with the same authority keeps its generation, every other declared row starts a new one, and a row in force that is not kept is withdrawn; a new row is refused over too many withdrawn rows, a removal never.",
          x: 40,
          y: 660,
          w: 440,
          columns: 1,
          anchors: ["Idle", "Declaring"],
          triggers: ["BeginDeclaration", "DeclareRow", "JudgeDeclaration", "AbandonDeclaration"],
        },
        {
          id: "apply",
          title: "An Apply: Mark, Write, Swap",
          note: "The applied declaration is pinned and writes nothing. A step marks its rows before the record is written; written, the table is swapped and every seat mark replaced in one transition; not written, the marks are cleared; with no known outcome they stand until the record is read again.",
          x: 1320,
          y: 60,
          w: 440,
          columns: 1,
          anchors: ["Declaring", "Marked", "Unresolved"],
          triggers: ["MarkApply", "PinUnchanged", "ApplyWritten", "ApplyNotWritten", "ApplyOutcomeNotKnown"],
        },
        {
          id: "launch",
          title: "The Launch's Declaration",
          note: "Taken once, and given one of eight standings. A newer one is applied by its record's write and marks its rows and its newly named members before it, as an apply does; written, what it marked is cleared and no seat is pinned. A launch whose declaration was not recorded, or holds a row of another gateway, is refused.",
          x: 1320,
          y: 520,
          w: 440,
          columns: 1,
          anchors: ["Idle", "Marked", "Refused"],
          triggers: ["ConcludeLaunch", "LaunchWritten"],
        },
        {
          id: "settle",
          title: "The Settle And A Mob's Load",
          note: "A withdrawn row is settled only where no graph this host can read holds an open half of it; it leaves the table and stays as a settled row. Every mark of a member is forgotten when a load of its mob begins and when the mob is loaded.",
          x: 1320,
          y: 860,
          w: 440,
          columns: 1,
          anchors: ["Idle", "Settling"],
          triggers: ["SettleWithdrawn", "SettleWritten", "SettleNotSettled", "MobLoadBegan", "MobLoaded"],
        },
        {
          id: "questions",
          title: "Questions: They Change Nothing",
          note: "How a row stands, whether the pair's row in force admits a use, how a member stands for a new offer, whether the host may ask to end an open half, whether a change may begin, whether this run declared the table, and whether the launch's declaration stands as the applied one. A question that meets a read is no input of the lifecycle.",
          x: 1320,
          y: 1180,
          w: 440,
          columns: 1,
          anchors: ["Idle"],
          triggers: ["ClassifyRow", "ClassifyUse", "ClassifyOffer", "ClassifySever", "ClassifyChange", "ClassifyTable", "ClassifyLaunch"],
        },
      ],
    },
  },
  {
    id: "work_declared_rows_lifecycle",
    title: "WorkDeclaredRowsLifecycleMachine",
    canonicalFn: "dsl_work_declared_rows_lifecycle_machine",
    subtitle: "A host's record of declared register rows, one host realm / host-free and store-free / a row leaves the image where the write that takes it out begins / no image while the record is not read",
    tlaPath: path.join(repoRoot, "specs", "machines", "work_declared_rows_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "work_declared_rows_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "work_declared_rows_lifecycle.rs"),
    accent: "#8fa37a",
    layout: {
      plate: { width: 1800, height: 1240 },
      phases: {
        Closed: {
          x: 720,
          y: 60,
          w: 360,
          h: 96,
          subtitle: "the run is not opened",
        },
        NotRead: {
          x: 720,
          y: 230,
          w: 360,
          h: 96,
          subtitle: "opened; the record was not read in this run",
        },
        Reading: {
          x: 720,
          y: 400,
          w: 360,
          h: 110,
          subtitle: "a read of the record is handed in, row by row; no image is stated",
        },
        Read: {
          x: 720,
          y: 590,
          w: 360,
          h: 128,
          subtitle: "the rows are the record; the image is stated where the read stated whether the launch speaks",
          emphasis: true,
        },
        NotReadable: {
          x: 520,
          y: 800,
          w: 340,
          h: 110,
          subtitle: "the latest read failed or is no record: no row is known and no image is stated",
        },
        Writing: {
          x: 940,
          y: 800,
          w: 340,
          h: 110,
          subtitle: "a change is inside its record's write; its rows are open",
          emphasis: true,
        },
        Unresolved: {
          x: 720,
          y: 1000,
          w: 360,
          h: 110,
          subtitle: "a write of no known outcome: its rows stay open, and nothing but a read is taken, until the record is read again",
        },
      },
      statePanels: {
        left: [
          {
            title: "Fixed At The Open",
            note: "Whether the host's records keep the realm's document, and the number of rows of one kind at which no further row of that kind is declared. Nothing of the launch is fixed here.",
            fields: ["keeps_document", "row_limit"],
          },
          {
            title: "What The Latest Read Stated Of The Launch",
            note: "Whether the launch speaks for its composition, as the end of the latest read stated it: it speaks, it does not, or that was not read. It is dropped where the next read begins, so no value holds an older answer.",
            fields: ["speaking"],
          },
          {
            title: "The Record",
            note: "What the record holds, as read or written in this run: its revision and every row by its reference, with its slot, its kind, its mob, the mob incarnation of the seat it records, its authority and its generation; the rows by kind; the row each slot holds; and the succession rows a take-over has used. Beside it the highest revision this run read as a record or wrote, kept across the begin of a read: a read that ends below it is no record of this run.",
            fields: [
              "read_malformed",
              "revision",
              "highest_revision",
              "row_slot",
              "row_kind",
              "row_mob",
              "row_incarnation",
              "row_authority",
              "row_generation",
              "declared_set",
              "grant_rows",
              "succession_rows",
              "slot_row",
              "used_rows",
            ],
          },
        ],
        right: [
          {
            title: "A Write Under Way Or Open",
            note: "The revision the write is made at, the row it makes, the rows it takes out and the row it records as used. They are open from the begin of the write until it is known to have written or not, and after a write of no known outcome until the record is read again.",
            fields: ["staged_revision", "open_declared", "open_withdrawn", "open_used"],
          },
          {
            title: "Releases Owed",
            note: "The rows of an ended incarnation whose release could not read whether a mob stands under the id. They are kept in the record and are in no image until a release that reads the standing takes them out or finds their incarnation standing, or a withdrawal or a replacement removes them.",
            fields: ["release_owed"],
          },
          {
            title: "The Image",
            note: "The rows the loads of the host's mobs answer from: the record's rows without the rows a write takes out or uses, from the begin of that write, without the used rows and without the rows whose release is owed. A row a write makes enters only when the write is known to have written. None is stated, and none is held, while the record is not read or it was not read whether the launch speaks.",
            fields: ["image_known", "image"],
          },
        ],
      },
      groups: [
        {
          id: "record",
          title: "The Run And The Record",
          note: "The run is opened once. Every read exchanges every row for the record, row by row, clears what a write of no known outcome left open, and states at its end whether the launch speaks. A read is taken over a write under way as that write's end with no known outcome. A read that failed, and a record that is no record of this release, leaves no row known and no image stated. A launch that speaks for no composition reads and is stated an image of no row; where that was not read no image is stated.",
          x: 40,
          y: 60,
          w: 440,
          columns: 1,
          anchors: ["Closed", "NotRead", "Reading", "Read", "NotReadable"],
          triggers: ["Open", "BeginRecordRead", "AdoptRow", "EndRecordRead"],
        },
        {
          id: "changes",
          title: "A Declaration, A Withdrawal, A Use, A Release",
          note: "A declaration is refused for a member that is not seated or whose seat could not be read, for a succession that rests on the end of an earlier seat not known to have ended, under a name whose other row's seat stands, and over the limit of rows of its kind; unchanged for the authority its slot holds in a row that is not used; a replacement where that row's seat ended or the row is used. A withdrawal takes the slot's row out. A take-over uses a succession row once. A mob's end takes out its rows of the incarnation that ended, except a row whose own incarnation stands now; where that could not be read the rows are kept and their release is owed.",
          x: 40,
          y: 620,
          w: 440,
          columns: 1,
          anchors: ["Read", "Writing"],
          triggers: ["Declare", "Withdraw", "UseRow", "ReleaseWithMob"],
        },
        {
          id: "write",
          title: "The Three Ends Of A Write",
          note: "Every change is one write of the record at the next revision. Known to have written, the rows it takes out leave the record, the row it makes enters it and the image, and the row it uses is used. Known not to have written, nothing changed and the rows it would have taken out or used are in the image again. With no known outcome its rows stay open until the record is read again.",
          x: 1320,
          y: 60,
          w: 440,
          columns: 1,
          anchors: ["Writing", "Read", "Unresolved"],
          triggers: ["WriteWritten", "WriteNotWritten", "WriteOutcomeNotKnown"],
        },
      ],
    },
  },
  {
    id: "file_upload_lifecycle",
    title: "FileUploadLifecycleMachine",
    canonicalFn: "dsl_file_upload_lifecycle_machine",
    subtitle: "One file upload from reservation through verification, publication and retirement",
    tlaPath: path.join(repoRoot, "specs", "machines", "file_upload_lifecycle", "model.tla"),
    contractPath: path.join(repoRoot, "specs", "machines", "file_upload_lifecycle", "contract.md"),
    catalogPath: path.join(repoRoot, "crates", "meerkat-machine-schema", "src", "catalog", "dsl", "file_upload_lifecycle.rs"),
    accent: "#4ab5b0",
    layout: {
      plate: { width: 1800, height: 990 },
      sourceColumnWidth: 440,
      metricWidth: 88,
      phases: {
        New: { x: 720, y: 50, w: 360, h: 104, subtitle: "No reservation yet" },
        Staging: { x: 720, y: 220, w: 360, h: 104, subtitle: "Accept chunks or restart", emphasis: true },
        Verifying: { x: 720, y: 390, w: 360, h: 104, subtitle: "Freeze bytes and verify integrity", emphasis: true },
        Committed: { x: 720, y: 560, w: 360, h: 104, subtitle: "The immutable revision is published" },
        Cancelled: { x: 475, y: 770, w: 270, h: 115, subtitle: "Cancelled or failed verification", sink: true },
        Expired: { x: 765, y: 770, w: 270, h: 115, subtitle: "The deadline passed", sink: true },
        Deleted: { x: 1055, y: 770, w: 270, h: 115, subtitle: "The revision was deleted", sink: true },
      },
      statePanels: { left: [], right: [] },
      groups: [
        {
          id: "staging",
          title: "Reserve and stage",
          note: "A repeated reservation returns the same upload identity in every recorded phase. Only staging accepts new bytes.",
          x: 40, y: 50, w: 410, columns: 1,
          anchors: ["New", "Staging"],
          triggers: ["Reserve", "Append", "Restart"],
        },
        {
          id: "verification",
          title: "Freeze and publish",
          note: "A matching retry resumes verification after interruption or returns the original receipt after publication.",
          x: 1350, y: 50, w: 410, columns: 1,
          anchors: ["Verifying", "Committed"],
          triggers: ["Verify", "Publish", "Reject"],
        },
        {
          id: "closure",
          title: "End access",
          note: "Late verification cannot publish after cancellation or expiry. Deletion applies only to a committed revision.",
          x: 40, y: 485, w: 410, columns: 1,
          anchors: ["Cancelled", "Expired", "Deleted"],
          triggers: ["Cancel", "Expire", "Delete"],
        },
      ],
    },
  },
];

// Parse the `dsl::dsl_<fn>()` calls inside `canonical_machine_schemas()` in
// crates/meerkat-machine-schema/src/catalog/mod.rs. This is the canonical machine
// authority; the posters are a hand-authored, NON-AUTHORITATIVE internal
// rendering and must stay coverage-aligned with it.
function canonicalMachineFns() {
  const catalogModPath = path.join(
    repoRoot,
    "crates",
    "meerkat-machine-schema",
    "src",
    "catalog",
    "mod.rs",
  );
  const text = fs.readFileSync(catalogModPath, "utf8");
  const fnMatch = text.match(
    /pub fn canonical_machine_schemas\(\)\s*->\s*Vec<MachineSchema>\s*\{([\s\S]*?)\n\}/,
  );
  if (!fnMatch) {
    throw new Error(
      `could not locate canonical_machine_schemas() in ${path.relative(repoRoot, catalogModPath)}`,
    );
  }
  return unique(
    [...fnMatch[1].matchAll(/dsl::(dsl_[a-z0-9_]+)\(\)/g)].map((m) => m[1]),
  );
}

// Canonical machines that are intentionally NOT yet rendered as posters.
//
// The posters are hand-authored visual artifacts (per-machine SVG layouts with
// explicit coordinates), not a catalog projection, so they cannot be
// auto-generated for every machine. This is the EXPLICIT, reviewed gap: every
// canonical machine must be either covered by a MACHINE_SPECS entry or listed
// here. A NEW canonical machine that appears in neither fails `--check` — which
// forces a deliberate decision (author a poster, or extend this allow-list)
// instead of the coverage silently drifting.
//
// This allow-list is SHRINK-ONLY: it exempts a machine from poster COVERAGE,
// never from poster CONTENT validation (a gap machine has no poster, so there
// is no content to exempt). `--check` fails when an entry stops being
// canonical or gains a poster — in both cases the entry must be deleted.
const POSTER_COVERAGE_KNOWN_GAPS = new Set([
  "dsl_schedule_lifecycle_machine",
  "dsl_occurrence_lifecycle_machine",
  "dsl_auth_machine",
  "dsl_approval_lifecycle_machine",
  "dsl_detached_job_machine",
  "dsl_runtime_delivery_machine",
  "dsl_session_document_machine",
  "dsl_session_turn_admission_machine",
  "dsl_workgraph_lifecycle_machine",
  "dsl_work_attention_lifecycle_machine",
  "dsl_work_execution_lifecycle_machine",
  "dsl_work_item_admission_machine",
  "dsl_forked_participant_lifecycle_machine",
  "dsl_temporary_council_lifecycle_machine",
  "dsl_mob_store_restore_lifecycle_machine",
  "dsl_mob_hosted_set_lifecycle_machine",
  "dsl_host_store_writer_fence_machine",
  "dsl_work_wait_lifecycle_machine",
  "dsl_work_attention_continuity_witness_machine",
]);

// `--check` drift gate, part 1 (COVERAGE): every canonical machine must be
// either covered by a poster spec or listed in POSTER_COVERAGE_KNOWN_GAPS.
// Fails (non-zero exit) when a canonical machine is added without either,
// when a poster names a `canonicalFn` that no longer exists, when a known-gap
// entry is no longer canonical (stale allow-list), or when a known-gap entry
// is also postered (the gap entry is no longer needed — delete it; the
// allow-list is shrink-only).
function checkCoverage() {
  const canonical = canonicalMachineFns();
  const covered = MACHINE_SPECS.map((spec) => spec.canonicalFn);

  const missingFn = MACHINE_SPECS.filter((spec) => !spec.canonicalFn).map(
    (spec) => spec.id,
  );
  if (missingFn.length > 0) {
    console.error(
      `machine-poster --check: poster specs missing a canonicalFn binding: ${missingFn.join(", ")}`,
    );
    return 1;
  }

  const coveredSet = new Set(covered);
  const canonicalSet = new Set(canonical);
  const accounted = new Set([...coveredSet, ...POSTER_COVERAGE_KNOWN_GAPS]);

  const uncovered = canonical.filter((fn) => !accounted.has(fn));
  const staleSpecs = covered.filter((fn) => !canonicalSet.has(fn));
  const staleGaps = [...POSTER_COVERAGE_KNOWN_GAPS].filter(
    (fn) => !canonicalSet.has(fn),
  );
  const obsoleteGaps = [...POSTER_COVERAGE_KNOWN_GAPS].filter((fn) =>
    coveredSet.has(fn),
  );

  if (
    uncovered.length === 0 &&
    staleSpecs.length === 0 &&
    staleGaps.length === 0 &&
    obsoleteGaps.length === 0
  ) {
    console.log(
      `machine-poster --check: all ${canonical.length} canonical machines accounted for ` +
        `(${coveredSet.size} postered, ${POSTER_COVERAGE_KNOWN_GAPS.size} known-gap).`,
    );
    return 0;
  }

  if (uncovered.length > 0) {
    console.error(
      "machine-poster --check: canonical machines neither postered nor in POSTER_COVERAGE_KNOWN_GAPS " +
        "(author a poster, or add an explicit known-gap entry):",
    );
    for (const fn of uncovered) {
      console.error(`  - ${fn}`);
    }
  }
  if (staleSpecs.length > 0) {
    console.error(
      "machine-poster --check: poster canonicalFn bindings that are no longer canonical:",
    );
    for (const fn of staleSpecs) {
      console.error(`  - ${fn}`);
    }
  }
  if (staleGaps.length > 0) {
    console.error(
      "machine-poster --check: POSTER_COVERAGE_KNOWN_GAPS entries that are no longer canonical:",
    );
    for (const fn of staleGaps) {
      console.error(`  - ${fn}`);
    }
  }
  if (obsoleteGaps.length > 0) {
    console.error(
      "machine-poster --check: POSTER_COVERAGE_KNOWN_GAPS entries that now have a poster " +
        "(shrink-only allow-list — delete these entries):",
    );
    for (const fn of obsoleteGaps) {
      console.error(`  - ${fn}`);
    }
  }
  return 1;
}

// `--check` drift gate, part 2 (CONTENT): every poster spec may only
// advertise alphabet the canonical machine actually owns. The canonical
// alphabet is emitted at check time by
// `cargo run -p xtask -- machine-alphabet --emit <path>` from the compiled
// `meerkat_machine_schema::canonical_machine_schemas()` catalog (no committed
// artifact, so it cannot go stale). Asserts, per poster spec:
//   - every `layout.phases` box names a canonical state (phase enum variant);
//   - every canonical state has a `layout.phases` box (rendering walks the
//     canonical phase list and would crash on a missing box);
//   - every group anchor names a canonical state;
//   - every group trigger names a canonical input or signal variant.
function validateContent(canonicalFns, alphabetPath) {
  const failures = [];
  const alphabetByFn = loadAlphabetByCanonicalFn(canonicalFns, alphabetPath);

  for (const spec of MACHINE_SPECS) {
    const alphabet = alphabetByFn.get(spec.canonicalFn);
    if (!alphabet) {
      // Stale canonicalFn binding — already reported by checkCoverage().
      continue;
    }
    const declared = declaredMachineId(spec.catalogPath);
    if (declared !== alphabet.machine) {
      failures.push(
        `poster "${spec.id}": catalog ${path.relative(repoRoot, spec.catalogPath)} declares ` +
          `machine "${declared}" but the canonical alphabet entry paired with ${spec.canonicalFn} ` +
          `is "${alphabet.machine}" — canonicalFn/catalogPath/alphabet binding is inconsistent`,
      );
      continue;
    }

    const states = new Set(alphabet.states);
    const triggers = new Set([...alphabet.triggers, ...alphabet.signals]);
    const machineFailures = [];

    const phaseBoxes = Object.keys(spec.layout.phases);
    for (const box of phaseBoxes) {
      if (!states.has(box)) {
        machineFailures.push(
          `layout phase box "${box}" is not a canonical state`,
        );
      }
    }
    for (const state of alphabet.states) {
      if (!phaseBoxes.includes(state)) {
        machineFailures.push(
          `canonical state "${state}" has no layout phase box (poster cannot render)`,
        );
      }
    }

    for (const group of spec.layout.groups) {
      for (const anchor of group.anchors) {
        if (!states.has(anchor)) {
          machineFailures.push(
            `group "${group.id}" anchor "${anchor}" is not a canonical state`,
          );
        }
      }
      for (const trigger of group.triggers) {
        if (!triggers.has(trigger)) {
          machineFailures.push(
            `group "${group.id}" trigger "${trigger}" is not a canonical input or signal variant`,
          );
        }
      }
    }

    if (machineFailures.length > 0) {
      failures.push(
        `poster "${spec.id}" (${alphabet.machine}) advertises alphabet the canonical machine does not own:`,
      );
      for (const failure of machineFailures) {
        failures.push(`  - ${failure}`);
      }
      failures.push(
        `  allowed states: ${alphabet.states.join(", ")}`,
      );
      failures.push(
        `  allowed triggers (${alphabet.triggers.length} inputs): ${alphabet.triggers.join(", ")}`,
      );
      failures.push(
        `  allowed triggers (${alphabet.signals.length} signals): ${alphabet.signals.join(", ")}`,
      );
    }
  }

  return failures;
}

// Load the alphabet JSON and bind each entry to its `dsl_<fn>` name. The
// emitted `machines` array and `canonicalMachineFns()` both come from the
// same `canonical_machine_schemas()` vec (compiled body and parsed source
// respectively), so they share length and order; the pairing is additionally
// verified per spec against the `machine <Name>` declaration in the spec's
// own catalog file (see validateContent), so a silent mis-pair is impossible.
function loadAlphabetByCanonicalFn(canonicalFns, alphabetPath) {
  let document;
  try {
    document = JSON.parse(fs.readFileSync(alphabetPath, "utf8"));
  } catch (error) {
    throw new Error(
      `machine-poster --check: could not read alphabet JSON at ${alphabetPath}: ${error.message}`,
    );
  }
  const machines = document?.machines;
  if (!Array.isArray(machines)) {
    throw new Error(
      `machine-poster --check: alphabet JSON at ${alphabetPath} has no "machines" array`,
    );
  }
  if (machines.length !== canonicalFns.length) {
    throw new Error(
      `machine-poster --check: alphabet JSON lists ${machines.length} machines but ` +
        `canonical_machine_schemas() lists ${canonicalFns.length} — stale alphabet emit?`,
    );
  }
  for (const entry of machines) {
    if (
      typeof entry?.machine !== "string" ||
      !Array.isArray(entry?.states) ||
      !Array.isArray(entry?.triggers) ||
      !Array.isArray(entry?.signals)
    ) {
      throw new Error(
        `machine-poster --check: malformed alphabet entry in ${alphabetPath}: ${JSON.stringify(entry)}`,
      );
    }
  }
  return new Map(canonicalFns.map((fn, index) => [fn, machines[index]]));
}

// Parse the `machine <Name> {` declaration out of a poster spec's bound DSL
// catalog file. Independent route to the machine identity, used to verify
// the canonicalFn→alphabet pairing.
function declaredMachineId(catalogPath) {
  const text = fs.readFileSync(catalogPath, "utf8");
  const match = text.match(/\bmachine\s+([A-Z][A-Za-z0-9_]*)\s*\{/);
  return match ? match[1] : null;
}

function runCheck(argv) {
  const coverageStatus = checkCoverage();

  const alphabetIndex = argv.indexOf("--alphabet");
  const alphabetPath = alphabetIndex >= 0 ? argv[alphabetIndex + 1] : undefined;
  if (!alphabetPath) {
    console.error(
      "machine-poster --check: missing --alphabet <path>. Run the gate via " +
        "`make verify-machine-poster-coverage`, which emits the canonical machine " +
        "alphabet (cargo run -p xtask -- machine-alphabet) at check time.",
    );
    return 1;
  }

  let contentFailures;
  try {
    contentFailures = validateContent(canonicalMachineFns(), alphabetPath);
  } catch (error) {
    console.error(error.message);
    return 1;
  }
  if (contentFailures.length > 0) {
    console.error("machine-poster --check: CONTENT drift detected:");
    for (const failure of contentFailures) {
      console.error(failure);
    }
    return 1;
  }

  if (checkFreshness("--check") !== 0) {
    return 1;
  }
  console.log(
    `machine-poster --check: poster content (phase boxes, group anchors, triggers) ` +
      `matches the canonical machine alphabet for all ${MACHINE_SPECS.length} postered machines, ` +
      `and the checked-in HTML byte-matches a fresh render.`,
  );
  return coverageStatus;
}

function checkFreshness(mode) {
  // FRESHNESS: the checked-in HTML must byte-equal a fresh render. The
  // generator output is deterministic (no wall-clock stamp), so a diff here
  // means the posters predate the current TLA/contract/catalog artifacts.
  const stale = [];
  const posters = MACHINE_SPECS.map((spec) => buildPoster(spec));
  for (const poster of posters) {
    const outPath = path.join(outputDir, `${poster.id}.html`);
    const fresh = cleanGeneratedText(renderPosterHtml(poster));
    let onDisk = null;
    try {
      onDisk = fs.readFileSync(outPath, "utf8");
    } catch {
      // missing file: report as stale below.
    }
    if (onDisk !== fresh) {
      stale.push(path.relative(repoRoot, outPath));
    }
  }
  const indexPath = path.join(outputDir, "index.html");
  const freshIndex = cleanGeneratedText(renderIndexHtml(posters));
  let onDiskIndex = null;
  try {
    onDiskIndex = fs.readFileSync(indexPath, "utf8");
  } catch {
    // missing file: report as stale below.
  }
  if (onDiskIndex !== freshIndex) {
    stale.push(path.relative(repoRoot, indexPath));
  }
  if (stale.length > 0) {
    console.error(
      `machine-poster ${mode}: FRESHNESS drift detected; the checked-in posters do not ` +
        "match a fresh render of the current artifacts. Regenerate with " +
        "`node scripts/machine-posters/generate-machine-posters.mjs`:",
    );
    for (const file of stale) {
      console.error(`  stale: ${file}`);
    }
    return 1;
  }
  return 0;
}

function main() {
  if (process.argv.includes("--check")) {
    process.exit(runCheck(process.argv.slice(2)));
  }
  if (process.argv.includes("--check-freshness")) {
    const status = checkFreshness("--check-freshness");
    if (status === 0) {
      console.log("machine-poster --check-freshness: checked-in HTML byte-matches a fresh render.");
    }
    process.exit(status);
  }

  fs.mkdirSync(outputDir, { recursive: true });

  const posters = MACHINE_SPECS.map((spec) => buildPoster(spec));
  for (const poster of posters) {
    fs.writeFileSync(
      path.join(outputDir, `${poster.id}.html`),
      cleanGeneratedText(renderPosterHtml(poster)),
      "utf8",
    );
  }
  fs.writeFileSync(
    path.join(outputDir, "index.html"),
    cleanGeneratedText(renderIndexHtml(posters)),
    "utf8",
  );

  for (const poster of posters) {
    console.log(
      `generated ${path.relative(repoRoot, path.join(outputDir, `${poster.id}.html`))}`,
    );
  }
  console.log(`generated ${path.relative(repoRoot, path.join(outputDir, "index.html"))}`);
}

function buildPoster(spec) {
  const contract = parseContract(fs.readFileSync(spec.contractPath, "utf8"));
  const tla = parseTla(fs.readFileSync(spec.tlaPath, "utf8"));
  const effectDispositions = parseEffectDispositions(
    fs.readFileSync(spec.catalogPath, "utf8"),
  );
  const triggerRecords = aggregateTriggers(contract, tla);
  const groupedTriggers = buildTriggerGroups(
    spec.layout.groups,
    triggerRecords,
    contract.phases,
  );
  const statePanels = buildStatePanels(spec.layout.statePanels, contract.stateFields);
  const effectBus = buildEffectBus(contract.effects, effectDispositions);
  const invariants = contract.invariants.map((name) => ({
    name,
    formula: tla.invariants.get(name) ?? "—",
  }));
  const phaseStats = buildPhaseStats(contract.phases, contract.transitions, contract.inputNames);
  const schematicSvg = renderSchematicSvg(spec.layout, groupedTriggers, phaseStats, spec.accent);

  return {
    ...spec,
    contract,
    tla,
    triggerRecords,
    groupedTriggers,
    statePanels,
    effectBus,
    invariants,
    phaseStats,
    schematicSvg,
  };
}

function parseContract(text) {
  const lines = text.split(/\r?\n/);
  let section = "";
  let index = 0;
  const stateFields = [];
  const inputs = [];
  const signals = [];
  const effects = [];
  const invariants = [];
  const transitions = [];
  let phases = [];

  while (index < lines.length) {
    const line = lines[index];
    if (line.startsWith("## ")) {
      section = line.slice(3).trim();
      index += 1;
      continue;
    }

    if (section === "State") {
      if (line.startsWith("- Phase enum:")) {
        phases = extractBackticked(line)[0]
          .split("|")
          .map((item) => item.trim())
          .filter(Boolean);
      } else if (line.startsWith("- `")) {
        const match = line.match(/^- `([^`]+)`: `([^`]+)`/);
        if (match) {
          stateFields.push({ name: match[1], type: match[2] });
        }
      }
    } else if (section === "Inputs") {
      const item = parseSignatureBullet(line);
      if (item) inputs.push(item);
    } else if (section === "Signals") {
      const item = parseSignatureBullet(line);
      if (item) signals.push(item);
    } else if (section === "Effects") {
      const item = parseSignatureBullet(line);
      if (item) effects.push(item);
    } else if (section === "Invariants") {
      const item = parseSignatureBullet(line);
      if (item) invariants.push(item.name);
    } else if (section === "Transitions" && line.startsWith("### `")) {
      const [transition, nextIndex] = parseTransitionBlock(lines, index);
      transitions.push(transition);
      index = nextIndex;
      continue;
    }

    index += 1;
  }

  return {
    phases,
    stateFields,
    inputs,
    signals,
    effects,
    invariants,
    transitions,
    inputNames: new Set(inputs.map((item) => item.name)),
    signalNames: new Set(signals.map((item) => item.name)),
  };
}

function parseTransitionBlock(lines, start) {
  const name = lines[start].match(/^### `([^`]+)`$/)?.[1] ?? "Unknown";
  const transition = {
    name,
    from: [],
    onName: "",
    onSignature: "",
    onArgs: [],
    to: "",
    emits: [],
    guards: [],
  };

  let index = start + 1;
  while (index < lines.length) {
    const line = lines[index];
    if (line.startsWith("### `") || line.startsWith("## ")) {
      break;
    }
    if (line.startsWith("- From:")) {
      transition.from = extractBackticked(line);
    } else if (line.startsWith("- On:")) {
      const match = line.match(/^- On: `([^`]+)`(?:\((.*)\))?/);
      if (match) {
        transition.onName = match[1];
        transition.onSignature = `${match[1]}(${match[2] ?? ""})`;
        transition.onArgs = match[2]
          ? match[2]
              .split(",")
              .map((part) => part.trim())
              .filter(Boolean)
          : [];
      }
    } else if (line.startsWith("- Emits:")) {
      transition.emits = extractBackticked(line);
    } else if (line.startsWith("- To:")) {
      transition.to = extractBackticked(line)[0] ?? "";
    } else if (line.startsWith("- Guards:")) {
      index += 1;
      while (index < lines.length && lines[index].startsWith("  - ")) {
        const guardMatch = lines[index].match(/^  - `([^`]+)`$/);
        transition.guards.push(
          guardMatch ? guardMatch[1] : lines[index].replace(/^  - /, "").trim(),
        );
        index += 1;
      }
      continue;
    }
    index += 1;
  }

  return [transition, index];
}

function parseTla(text) {
  const lines = text.split(/\r?\n/);
  const variableLine = lines.find((line) => line.startsWith("VARIABLES ")) ?? "";
  const variables = variableLine
    .replace(/^VARIABLES /, "")
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);

  const definitions = new Map();
  const defIndices = [];
  for (let index = 0; index < lines.length; index += 1) {
    const match = lines[index].match(/^([A-Za-z][A-Za-z0-9_]*)(?:\((.*?)\))? ==$/);
    if (match) {
      defIndices.push({
        index,
        name: match[1],
        params: match[2]
          ? match[2]
              .split(",")
              .map((part) => part.trim())
              .filter(Boolean)
          : [],
      });
    }
  }
  for (let index = 0; index < defIndices.length; index += 1) {
    const current = defIndices[index];
    const end = index + 1 < defIndices.length ? defIndices[index + 1].index : lines.length;
    definitions.set(current.name, {
      params: current.params,
      body: lines.slice(current.index + 1, end).join("\n").trimEnd(),
    });
  }

  const invariants = new Map();
  const theoremStart = lines.findIndex((line) => line.startsWith("THEOREM "));
  const invariantZone = theoremStart >= 0 ? lines.slice(0, theoremStart) : lines;
  for (const line of invariantZone) {
    const match = line.match(/^([a-z_][A-Za-z0-9_]*) == (.*)$/);
    if (match) {
      invariants.set(match[1], match[2]);
    }
  }

  return { variables, definitions, invariants };
}

function parseEffectDispositions(text) {
  const effectMap = new Map();
  // Native DSL local dispositions have the same rendering meaning as the
  // catalog helper form retained below. Read the owner declaration directly.
  for (const match of text.matchAll(/\bdisposition\s+([A-Za-z][A-Za-z0-9_]*)\s*=>\s*local\s+seam\s+[A-Za-z][A-Za-z0-9_]*\s*,/g)) {
    effectMap.set(match[1], { kind: "local", consumers: [] });
  }
  for (const match of text.matchAll(/\blocal_disposition\("([^"]+)"\)/g)) {
    effectMap.set(match[1], { kind: "local", consumers: [] });
  }
  for (const match of text.matchAll(/\bexternal_disposition\("([^"]+)"\)/g)) {
    effectMap.set(match[1], { kind: "external", consumers: [] });
  }
  for (const match of text.matchAll(/\brouted_disposition\("([^"]+)",\s*&\[(.*?)\]\)/gs)) {
    const consumers = [...match[2].matchAll(/"([^"]+)"/g)].map((item) => item[1]);
    effectMap.set(match[1], { kind: "routed", consumers });
  }
  return effectMap;
}

function aggregateTriggers(contract, tla) {
  const grouped = new Map();
  for (const transition of contract.transitions) {
    const tlaDef = tla.definitions.get(transition.name);
    const record =
      grouped.get(transition.onName) ??
      {
        name: transition.onName,
        kind: contract.inputNames.has(transition.onName) ? "input" : "signal",
        transitions: [],
        from: new Set(),
        to: new Set(),
        effects: new Set(),
        guards: new Set(),
        writes: new Set(),
      };
    record.transitions.push({
      name: transition.name,
      from: transition.from,
      to: transition.to,
      emits: transition.emits,
      guards: transition.guards,
      signature: transition.onSignature,
    });
    for (const phase of transition.from) record.from.add(phase);
    if (transition.to) record.to.add(transition.to);
    for (const effect of transition.emits) record.effects.add(effect);
    for (const guard of transition.guards) record.guards.add(guard);
    if (tlaDef) {
      for (const write of extractWrites(tlaDef.body)) {
        if (write !== "model_step_count") {
          record.writes.add(write);
        }
      }
    }
    grouped.set(transition.onName, record);
  }

  return [...grouped.values()]
    .map((record) => ({
      name: record.name,
      kind: record.kind,
      transitions: record.transitions,
      from: [...record.from],
      to: [...record.to],
      effects: [...record.effects],
      guards: [...record.guards],
      writes: [...record.writes],
      pathLabel: renderTriggerPath(record.transitions),
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

function buildTriggerGroups(layoutGroups, triggerRecords, phases) {
  const triggerMap = new Map(triggerRecords.map((record) => [record.name, record]));
  const assigned = new Set();
  const groups = [];

  for (const config of layoutGroups) {
    const records = config.triggers
      .map((name) => triggerMap.get(name))
      .filter(Boolean);
    for (const record of records) {
      assigned.add(record.name);
    }
    groups.push(finalizeGroup(config, records, phases));
  }

  const leftovers = triggerRecords.filter((record) => !assigned.has(record.name));
  if (leftovers.length > 0) {
    console.warn(
      `[posters] ${leftovers.length} unassigned triggers fell into Emergent Surfaces: ${leftovers
        .map((item) => item.name)
        .join(", ")}`,
    );
    groups.push(
      finalizeGroup(
        {
          id: "emergent",
          title: "Emergent / Unassigned Surfaces",
          note: "Schema changed without an explicit visual assignment. Review this cluster and reclassify it deliberately.",
          x: 40,
          y: 1120,
          w: 520,
          columns: 2,
          anchors: [phases[phases.length - 1]],
        },
        leftovers,
        phases,
      ),
    );
  }

  return groups;
}

function finalizeGroup(config, records, phaseOrder) {
  const columns = config.columns ?? (records.length > 12 ? 2 : 1);
  const rowCount = Math.max(1, Math.ceil(records.length / columns));
  const height = 88 + rowCount * 34 + 108;
  const inputCount = records.filter((item) => item.kind === "input").length;
  const signalCount = records.length - inputCount;
  const writes = unique(records.flatMap((item) => item.writes));
  const guards = unique(records.flatMap((item) => item.guards));
  const effects = unique(records.flatMap((item) => item.effects));

  return {
    ...config,
    records: records.map((record) => ({
      ...record,
      pathLabel: normalizePhaseList(record.pathLabel, phaseOrder),
    })),
    columns,
    height,
    stats: { total: records.length, inputCount, signalCount },
    writes,
    guards,
    effects,
    tone:
      inputCount === 0 ? "signal" : signalCount === 0 ? "input" : "hybrid",
  };
}

function buildStatePanels(panelConfig, stateFields) {
  const stateFieldMap = new Map(stateFields.map((field) => [field.name, field]));
  return {
    left: buildStatePanelList(panelConfig.left, stateFieldMap),
    right: buildStatePanelList(panelConfig.right, stateFieldMap),
  };
}

function buildStatePanelList(panels, stateFieldMap) {
  const used = new Set();
  const realized = panels.map((panel) => {
    const fields = panel.fields
      .map((name) => stateFieldMap.get(name))
      .filter(Boolean);
    for (const field of fields) used.add(field.name);
    return { ...panel, fields };
  });
  const leftover = [...stateFieldMap.values()].filter((field) => !used.has(field.name));
  if (leftover.length > 0) {
    realized.push({
      title: "Residual Registers",
      note: "Fields not explicitly assigned to a poster subsystem.",
      fields: leftover,
    });
  }
  return realized;
}

function buildEffectBus(effects, dispositionMap) {
  const lanes = {
    routed: [],
    external: [],
    local: [],
    unknown: [],
  };
  for (const effect of effects) {
    const info = dispositionMap.get(effect.name);
    if (!info) {
      lanes.unknown.push({ name: effect.name, consumers: [] });
      continue;
    }
    lanes[info.kind].push({ name: effect.name, consumers: info.consumers });
  }
  return lanes;
}

function buildPhaseStats(phases, transitions, inputNames) {
  const stats = new Map();
  for (const phase of phases) {
    stats.set(phase, {
      loopCount: 0,
      exitCount: 0,
      entryCount: 0,
      inputLegs: 0,
      signalLegs: 0,
    });
  }

  for (const transition of transitions) {
    const isInput = inputNames.has(transition.onName);
    for (const from of transition.from) {
      const phaseStats = stats.get(from);
      if (transition.to === from) {
        phaseStats.loopCount += 1;
      } else {
        phaseStats.exitCount += 1;
      }
      if (isInput) {
        phaseStats.inputLegs += 1;
      } else {
        phaseStats.signalLegs += 1;
      }
    }
    if (transition.to && !transition.from.includes(transition.to)) {
      stats.get(transition.to).entryCount += 1;
    }
  }
  return stats;
}

function renderPosterHtml(poster) {
  const outerPad = 24;
  const leftRail = 304;
  const rightRail = 316;
  const railGap = 18;
  const headerHeight = 202;
  const footerHeight = 262;
  const canvasWidth =
    outerPad * 2 + leftRail + railGap + poster.layout.plate.width + railGap + rightRail;
  const canvasHeight = headerHeight + poster.layout.plate.height + footerHeight;
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>${escapeHtml(poster.title)} architectural plate</title>
    <style>${renderStyles(poster)}</style>
  </head>
  <body>
    <main class="page-shell">
      <a class="page-index-link" href="./index.html">← Poster index</a>
      <article class="architectural-plate">
        <svg class="poster-svg" viewBox="0 0 ${canvasWidth} ${canvasHeight}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="${escapeHtml(
          poster.title,
        )} architectural plate">
          ${renderPosterPlateSvg(poster, {
            outerPad,
            leftRail,
            rightRail,
            railGap,
            headerHeight,
            footerHeight,
            canvasWidth,
            canvasHeight,
          })}
        </svg>
      </article>
    </main>
  </body>
</html>`;
}

function renderPosterPlateSvg(poster, dims) {
  const { outerPad, leftRail, rightRail, railGap, headerHeight, canvasWidth, canvasHeight } = dims;
  const plateX = outerPad + leftRail + railGap;
  const plateY = headerHeight;
  const plateW = poster.layout.plate.width;
  const plateH = poster.layout.plate.height;
  const leftX = outerPad;
  const rightX = canvasWidth - outerPad - rightRail;
  const bottomY = plateY + plateH + 26;
  const effectW = 1020;
  const invariantW = canvasWidth - outerPad - (leftX + effectW + 22);

  return `
    <defs>
      <linearGradient id="pageFade" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="rgba(255,255,255,0.03)" />
        <stop offset="100%" stop-color="rgba(255,255,255,0.01)" />
      </linearGradient>
      <marker id="plateArrow" markerWidth="14" markerHeight="14" refX="11" refY="7" orient="auto">
        <path d="M0,0 L14,7 L0,14 z" fill="${poster.accent}" />
      </marker>
      <marker id="ghostArrow" markerWidth="12" markerHeight="12" refX="9" refY="6" orient="auto">
        <path d="M0,0 L12,6 L0,12 z" fill="rgba(244,239,229,0.3)" />
      </marker>
    </defs>
    <rect x="0" y="0" width="${canvasWidth}" height="${canvasHeight}" rx="28" fill="${THEME.shell}" stroke="rgba(255,255,255,0.12)" />
    <rect x="1" y="1" width="${canvasWidth - 2}" height="${canvasHeight - 2}" rx="27" fill="url(#pageFade)" opacity="0.9" />
    ${renderSvgHeader(poster, canvasWidth)}
    ${renderSvgMetricRack(poster, 48, 164)}
    ${renderSvgPanelStack(poster.statePanels.left, leftX, plateY + 26, leftRail)}
    ${renderSvgPanelStack(poster.statePanels.right, rightX, plateY + 26, rightRail)}
    <g transform="translate(${plateX}, ${plateY})">
      ${renderSchematicSvg(poster.layout, poster.groupedTriggers, poster.phaseStats, poster.accent)}
      ${renderSvgPhaseCards(poster)}
      ${poster.groupedTriggers.map((group) => renderSvgGroupCard(group)).join("")}
    </g>
    ${renderSvgEffectBus(poster.effectBus, leftX, bottomY, effectW)}
    ${renderSvgInvariantPlate(poster.invariants, leftX + effectW + 22, bottomY, invariantW)}
    <text x="${canvasWidth - 48}" y="${canvasHeight - 18}" text-anchor="end" fill="${THEME.faint}" font-size="10" letter-spacing="2" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">REGENERATE WITH NODE SCRIPTS/MACHINE-POSTERS/GENERATE-MACHINE-POSTERS.MJS</text>
  `;
}

function renderSvgHeader(poster, canvasWidth) {
  const titleX = 48;
  const columnWidth = poster.layout.sourceColumnWidth ?? 220;
  const plaqueWidth = 2 * columnWidth + 32;
  const plaqueX = canvasWidth - plaqueWidth - 48;
  const meta = [
    ["TLA", path.relative(repoRoot, poster.tlaPath)],
    ["contract", path.relative(repoRoot, poster.contractPath)],
    ["catalog", path.relative(repoRoot, poster.catalogPath)],
  ];
  return `
    <text x="${titleX}" y="44" fill="${THEME.faint}" font-size="11" letter-spacing="3" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">CANONICAL MACHINE PLATE / GENERATED FROM TLA + CONTRACT ARTIFACTS</text>
    <text x="${titleX}" y="106" fill="${THEME.ink}" font-size="66" font-weight="600" letter-spacing="-5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${escapeHtml(
      poster.title,
    )}</text>
    <text x="${titleX}" y="140" fill="${THEME.muted}" font-size="16" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${escapeHtml(
      poster.subtitle,
    )}</text>
    <g transform="translate(${plaqueX}, 26)">
      <rect x="0" y="0" width="${plaqueWidth}" height="112" rx="16" fill="${THEME.panel}" stroke="rgba(255,255,255,0.09)" />
      ${meta
        .map((item, index) => {
          const x = index % 2 === 0 ? 14 : columnWidth + 18;
          const y = 14 + Math.floor(index / 2) * 40;
          return `
            <rect x="${x}" y="${y}" width="${columnWidth}" height="28" rx="8" fill="rgba(255,255,255,0.02)" stroke="rgba(255,255,255,0.06)" />
            <text x="${x + 10}" y="${y + 10}" fill="${THEME.faint}" font-size="9" letter-spacing="1.5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${escapeHtml(
              item[0].toUpperCase(),
            )}</text>
            <text x="${x + 10}" y="${y + 22}" fill="${THEME.ink}" font-size="10" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${escapeHtml(
              item[1],
            )}</text>`;
        })
        .join("")}
      <g transform="translate(14, 96)">
        ${[
          ["INPUT", THEME.input],
          ["SIGNAL", THEME.signal],
          ["EFFECT", THEME.effect],
        ]
          .map(
            ([label, color], index) => `
              <rect x="${index * 148}" y="-10" width="136" height="16" rx="8" fill="rgba(255,255,255,0.02)" stroke="rgba(255,255,255,0.05)" />
              <rect x="${index * 148 + 8}" y="-5" width="8" height="8" rx="2" fill="${color}" />
              <text x="${index * 148 + 24}" y="2" fill="${THEME.ink}" font-size="10" letter-spacing="1.6" font-weight="600" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${label}</text>`,
          )
          .join("")}
      </g>
    </g>
  `;
}

function renderSvgMetricRack(poster, x, y) {
  const width = poster.layout.metricWidth ?? 54;
  const items = [
    ["PHASES", poster.contract.phases.length],
    ["DOMAINS", poster.groupedTriggers.length],
    ["INPUTS", poster.contract.inputs.length],
    ["SIGNALS", poster.contract.signals.length],
    ["EFFECTS", poster.contract.effects.length],
    ["INVARIANTS", poster.invariants.length],
    ["STATE", poster.contract.stateFields.length],
  ];
  return `<g transform="translate(${x}, ${y})">
    ${items
      .map(
        ([label, value], index) => `
          <rect x="${index * (width + 8)}" y="0" width="${width}" height="28" rx="8" fill="rgba(255,255,255,0.03)" stroke="rgba(255,255,255,0.07)" />
          <text x="${index * (width + 8) + 8}" y="10" fill="${THEME.faint}" font-size="8" letter-spacing="1.4" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${label}</text>
          <text x="${index * (width + 8) + 8}" y="22" fill="${THEME.ink}" font-size="11" font-weight="600" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${value}</text>`,
      )
      .join("")}
  </g>`;
}

function renderSvgPanelStack(panels, x, startY, width) {
  let y = startY;
  return panels
    .map((panel) => {
      const columns = 2;
      const cellW = Math.floor((width - 18 - 8) / 2);
      const rows = Math.max(1, Math.ceil(panel.fields.length / columns));
      const height = 34 + rows * 34 + 14;
      const svg = `<g transform="translate(${x}, ${y})">
        <rect x="0" y="0" width="${width}" height="${height}" rx="12" fill="${THEME.panel}" stroke="rgba(255,255,255,0.08)" />
        <text x="12" y="14" fill="${THEME.faint}" font-size="8" letter-spacing="1.5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">SUBSYSTEM</text>
        <text x="12" y="28" fill="${THEME.ink}" font-size="13" font-weight="600" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${escapeHtml(
          panel.title,
        )}</text>
        ${panel.fields
          .map((field, index) => {
            const col = index % columns;
            const row = Math.floor(index / columns);
            const cellX = 10 + col * (cellW + 8);
            const cellY = 40 + row * 34;
            return `
              <rect x="${cellX}" y="${cellY}" width="${cellW}" height="26" rx="7" fill="rgba(255,255,255,0.03)" stroke="rgba(255,255,255,0.05)" />
              <text x="${cellX + 7}" y="${cellY + 16}" fill="${THEME.ink}" font-size="9" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${escapeHtml(
                field.name,
              )}</text>`;
          })
          .join("")}
      </g>`;
      y += height + 12;
      return svg;
    })
    .join("");
}

function renderSvgPhaseCards(poster) {
  return poster.contract.phases
    .map((phase) => {
      const layout = poster.layout.phases[phase];
      const stats = poster.phaseStats.get(phase);
      const fill = layout.sink
        ? "rgba(68,18,18,0.88)"
        : layout.emphasis
          ? "rgba(201,109,84,0.18)"
          : "rgba(132,191,215,0.08)";
      const stroke = layout.sink
        ? "rgba(201,109,84,0.55)"
        : layout.emphasis
          ? "rgba(201,109,84,0.42)"
          : "rgba(255,255,255,0.12)";
      return `
        <g transform="translate(${layout.x}, ${layout.y})">
          <rect x="0" y="0" width="${layout.w}" height="${layout.h}" rx="14" fill="${fill}" stroke="${stroke}" />
          <text x="16" y="16" fill="${THEME.faint}" font-size="8" letter-spacing="1.8" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">PHASE</text>
          <text x="16" y="42" fill="${THEME.ink}" font-size="${layout.emphasis ? 32 : 24}" font-weight="600" letter-spacing="-1.5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${escapeHtml(
            phase,
          )}</text>
          <text x="16" y="${layout.h - 22}" fill="${THEME.muted}" font-size="9" letter-spacing="1" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">L:${stats.loopCount} E:${stats.exitCount} I:${stats.entryCount}</text>
        </g>`;
    })
    .join("");
}

function renderSvgGroupCard(group) {
  const cols = group.columns;
  const innerX = 12;
  const headerH = 34;
  const gap = 6;
  const cellW = Math.floor((group.w - innerX * 2 - gap * (cols - 1)) / cols);
  const cellH = 18;
  return `<g transform="translate(${group.x}, ${group.y})">
    <rect x="0" y="0" width="${group.w}" height="${group.height}" rx="14" fill="rgba(20,26,31,0.82)" stroke="${
      group.tone === "input" ? THEME.input : group.tone === "signal" ? THEME.signal : posterAccent(group)
    }" stroke-opacity="0.28" />
    <text x="14" y="15" fill="${THEME.faint}" font-size="8" letter-spacing="1.8" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">CONTROL DOMAIN</text>
    <text x="14" y="30" fill="${THEME.ink}" font-size="13" font-weight="600" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${escapeHtml(
      group.title,
    )}</text>
    <text x="${group.w - 14}" y="15" text-anchor="end" fill="${THEME.faint}" font-size="8" letter-spacing="1.5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${group.stats.total} TRIGGERS</text>
    ${group.records
      .map((record, index) => {
        const col = index % cols;
        const row = Math.floor(index / cols);
        const x = innerX + col * (cellW + gap);
        const y = headerH + row * (cellH + 4);
        const color = record.kind === "input" ? THEME.input : THEME.signal;
        return `
          <rect x="${x}" y="${y}" width="${cellW}" height="${cellH}" rx="5" fill="rgba(255,255,255,0.018)" stroke="rgba(255,255,255,0.05)" />
          <rect x="${x + 6}" y="${y + 6}" width="6" height="6" rx="1" fill="${color}" />
          <text x="${x + 18}" y="${y + 12.5}" fill="${THEME.ink}" font-size="8.6" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${escapeHtml(
            record.name,
          )}</text>`;
      })
      .join("")}
  </g>`;
}

function posterAccent(group) {
  return "rgba(201,109,84,0.28)";
}

function renderSvgEffectBus(effectBus, x, y, width) {
  const laneDefs = [
    ["ROUTED EFFECTS", THEME.routed, effectBus.routed],
    ["EXTERNAL EFFECTS", THEME.external, effectBus.external],
    ["LOCAL EFFECTS", THEME.local, effectBus.local],
  ];
  let offsetY = y;
  return laneDefs
    .map(([title, color, effects]) => {
      let chipX = 12;
      let chipY = 18;
      const chips = effects.slice(0, 12).map((effect) => {
        // Conservative width for the existing 7.4px monospace label. Keep the
        // full semantic name and wrap chips instead of overlapping neighbors.
        const chipWidth = Math.ceil(effect.name.length * 5.2) + 14;
        if (chipX > 12 && chipX + chipWidth > width - 12) {
          chipX = 12;
          chipY += 18;
        }
        const chip = { effect, x: chipX, y: chipY, width: chipWidth };
        chipX += chipWidth + 6;
        return chip;
      });
      const laneHeight = Math.max(40, chipY + 22);
      const label = effects.length > chips.length
        ? `${title} (${chips.length} OF ${effects.length} SHOWN)`
        : title;
      const lane = `<g transform="translate(${x}, ${offsetY})">
        <rect x="0" y="0" width="${width}" height="${laneHeight}" rx="10" fill="${THEME.panel}" stroke="rgba(255,255,255,0.08)" />
        <rect x="0" y="0" width="4" height="${laneHeight}" rx="4" fill="${color}" />
        <text x="12" y="13" fill="${THEME.faint}" font-size="8" letter-spacing="1.5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">${label}</text>
        ${chips
          .map(({ effect, x: chipX, y: chipY, width: chipWidth }) => `
              <rect x="${chipX}" y="${chipY}" width="${chipWidth}" height="14" rx="7" fill="rgba(255,255,255,0.03)" stroke="rgba(255,255,255,0.05)" />
              <text x="${chipX + 6}" y="${chipY + 9.5}" fill="${THEME.ink}" font-size="7.4" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${escapeHtml(
                effect.name,
              )}</text>`)
          .join("")}
      </g>`;
      offsetY += laneHeight + 6;
      return lane;
    })
    .join("");
}

function renderSvgInvariantPlate(invariants, x, y, width) {
  const cols = 2;
  const gap = 8;
  const cellW = Math.floor((width - 18 - gap) / cols);
  return `<g transform="translate(${x}, ${y})">
    <rect x="0" y="0" width="${width}" height="${Math.max(146, 30 + Math.ceil(invariants.length / cols) * 26)}" rx="12" fill="${THEME.panel}" stroke="rgba(255,255,255,0.08)" />
    <text x="12" y="14" fill="${THEME.faint}" font-size="8" letter-spacing="1.5" font-family="Avenir Next, Helvetica Neue, Arial, sans-serif">INVARIANT PLATE</text>
    ${invariants
      .map((inv, index) => {
        const col = index % cols;
        const row = Math.floor(index / cols);
        const cx = 10 + col * (cellW + gap);
        const cy = 22 + row * 26;
        return `
          <rect x="${cx}" y="${cy}" width="${cellW}" height="20" rx="8" fill="rgba(255,255,255,0.03)" stroke="rgba(255,255,255,0.05)" />
          <text x="${cx + 8}" y="${cy + 13}" fill="${THEME.ink}" font-size="8" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${escapeHtml(
            inv.name,
          )}</text>`;
      })
      .join("")}
  </g>`;
}

function renderSchematicPlate(poster) {
  const { width, height } = poster.layout.plate;
  return `<section class="schematic-plate" style="width:${width}px; height:${height}px;">
    <svg class="schematic-svg" viewBox="0 0 ${width} ${height}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="${escapeHtml(
      poster.title,
    )} schematic">${poster.schematicSvg}</svg>
    ${renderPhaseCards(poster)}
    ${poster.groupedTriggers.map((group) => renderGroupCard(group)).join("")}
  </section>`;
}

function renderPhaseCards(poster) {
  return poster.contract.phases
    .map((phase) => {
      const layout = poster.layout.phases[phase];
      const stats = poster.phaseStats.get(phase);
      return `<article class="phase-card ${layout.emphasis ? "phase-card--emphasis" : ""} ${
        layout.sink ? "phase-card--sink" : ""
      }" style="left:${layout.x}px; top:${layout.y}px; width:${layout.w}px; height:${layout.h}px;">
        <div class="phase-card__eyebrow">phase</div>
        <h2>${escapeHtml(phase)}</h2>
        <div class="phase-card__subtitle">${escapeHtml(layout.subtitle ?? "")}</div>
        <div class="phase-card__stats">
          <span>loops ${stats.loopCount}</span>
          <span>exits ${stats.exitCount}</span>
          <span>entries ${stats.entryCount}</span>
        </div>
        <div class="phase-card__stats phase-card__stats--secondary">
          <span>input legs ${stats.inputLegs}</span>
          <span>signal legs ${stats.signalLegs}</span>
        </div>
      </article>`;
    })
    .join("");
}

function renderGroupCard(group) {
  return `<section class="cluster cluster--${group.tone}" style="left:${group.x}px; top:${group.y}px; width:${group.w}px; height:${group.height}px; --cols:${group.columns};">
    <header class="cluster__header">
      <div>
        <div class="cluster__eyebrow">control domain</div>
        <h3>${escapeHtml(group.title)}</h3>
      </div>
      <div class="cluster__counts">
        <span>${group.stats.total} triggers</span>
        <span>${group.stats.inputCount} input</span>
        <span>${group.stats.signalCount} signal</span>
      </div>
    </header>
    <div class="cluster__grid">
      ${group.records
        .map(
          (record) => `<div class="trigger-row trigger-row--${record.kind}">
            <span class="trigger-row__kind"></span>
            <div class="trigger-row__body">
              <div class="trigger-row__name">${escapeHtml(record.name)}</div>
              <div class="trigger-row__path">${escapeHtml(record.pathLabel)}</div>
            </div>
          </div>`,
        )
        .join("")}
    </div>
    <footer class="cluster__footer">
      ${renderTokenLane("writes", group.writes, 9)}
      ${renderTokenLane("guards", group.guards, 6)}
      ${renderTokenLane("effects", group.effects, 6)}
    </footer>
  </section>`;
}

function renderStatePanel(panel) {
  return `<section class="state-panel">
    <div class="section-label">Subsystem</div>
    <h3 class="state-panel__title">${escapeHtml(panel.title)}</h3>
    <div class="state-field-list">
      ${panel.fields
        .map(
          (field) => `<div class="state-field">
            <strong>${escapeHtml(field.name)}</strong>
            <span>${escapeHtml(field.type)}</span>
          </div>`,
        )
        .join("")}
    </div>
  </section>`;
}

function renderEffectLane(kind, title, effects) {
  return `<article class="effect-lane effect-lane--${kind}">
    <div class="effect-lane__title">${escapeHtml(title)}</div>
    <div class="effect-chip-list">
      ${effects
        .map((effect) => {
          const label =
            effect.consumers && effect.consumers.length > 0
              ? `${effect.name} → ${effect.consumers.join(", ")}`
              : effect.name;
          return `<span class="effect-chip">${escapeHtml(label)}</span>`;
        })
        .join("")}
    </div>
  </article>`;
}

function renderTokenLane(label, items, limit) {
  if (items.length === 0) {
    return "";
  }
  const shown = items.slice(0, limit);
  const hidden = items.length - shown.length;
  return `<div class="token-lane">
    <span class="token-lane__label">${escapeHtml(label)}</span>
    <div class="token-lane__tokens">
      ${shown.map((item) => `<span class="token-chip">${escapeHtml(item)}</span>`).join("")}
      ${hidden > 0 ? `<span class="token-chip token-chip--overflow">+${hidden}</span>` : ""}
    </div>
  </div>`;
}

function renderMetaChip(label, value) {
  return `<div class="meta-chip"><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></div>`;
}

function renderStatChip(label, value) {
  return `<div class="stat-chip"><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></div>`;
}

function renderSchematicSvg(layout, groups, phaseStats, accent) {
  const { width, height } = layout.plate;
  const phaseEntries = Object.entries(layout.phases).map(([name, box]) => ({
    name,
    ...box,
    cx: box.x + box.w / 2,
    cy: box.y + box.h / 2,
  }));

  const svg = [];
  svg.push(
    `<defs>
      <marker id="phase-arrow" markerWidth="12" markerHeight="12" refX="10" refY="6" orient="auto">
        <path d="M0,0 L12,6 L0,12 z" fill="${accent}" />
      </marker>
      <marker id="ghost-arrow" markerWidth="10" markerHeight="10" refX="8" refY="5" orient="auto">
        <path d="M0,0 L10,5 L0,10 z" fill="rgba(244,239,229,0.28)" />
      </marker>
    </defs>`,
  );
  svg.push(
    `<rect x="0" y="0" width="${width}" height="${height}" fill="${THEME.plate}" stroke="${THEME.border}" rx="28" />`,
  );
  svg.push(renderGrid(width, height));

  const phaseEdgeMap = buildPhaseEdgeMap(phaseEntries.map((item) => item.name), groups);
  for (const edge of phaseEdgeMap) {
    const from = phaseEntries.find((item) => item.name === edge.from);
    const to = phaseEntries.find((item) => item.name === edge.to);
    if (!from || !to || edge.from === edge.to) continue;
    const [sx, sy] = anchorPoint(from, to);
    const [ex, ey] = anchorPoint(to, from);
    const midX = Math.round((sx + ex) / 2);
    const route = `M ${sx} ${sy} L ${midX} ${sy} L ${midX} ${ey} L ${ex} ${ey}`;
    svg.push(
      `<path d="${route}" fill="none" stroke="${accent}" stroke-width="3" stroke-opacity="0.8" marker-end="url(#phase-arrow)" />`,
    );
    svg.push(
      `<text x="${midX + 10}" y="${Math.round((sy + ey) / 2) - 8}" fill="${accent}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13">${edge.count}</text>`,
    );
  }

  for (const group of groups) {
    const groupBox = {
      x: group.x,
      y: group.y,
      w: group.w,
      h: group.height,
      cx: group.x + group.w / 2,
      cy: group.y + group.height / 2,
    };
    for (const phaseName of group.anchors) {
      const phase = phaseEntries.find((entry) => entry.name === phaseName);
      if (!phase) continue;
      const [sx, sy] = anchorPoint(groupBox, phase);
      const [ex, ey] = anchorPoint(phase, groupBox);
      const horizontal = Math.abs(ex - sx) >= Math.abs(ey - sy);
      const mid = horizontal ? Math.round((sx + ex) / 2) : Math.round((sy + ey) / 2);
      const route = horizontal
        ? `M ${sx} ${sy} L ${mid} ${sy} L ${mid} ${ey} L ${ex} ${ey}`
        : `M ${sx} ${sy} L ${sx} ${mid} L ${ex} ${mid} L ${ex} ${ey}`;
      const stroke =
        group.tone === "input"
          ? THEME.input
          : group.tone === "signal"
            ? THEME.signal
            : "rgba(244,239,229,0.34)";
      svg.push(
        `<path d="${route}" fill="none" stroke="${stroke}" stroke-width="1.8" stroke-dasharray="8 7" marker-end="url(#ghost-arrow)" />`,
      );
    }
  }

  return svg.join("");
}

function buildPhaseEdgeMap(phases, groups) {
  const map = new Map();
  for (const group of groups) {
    for (const record of group.records) {
      for (const transition of record.transitions) {
        for (const from of transition.from) {
          const key = `${from}->${transition.to}`;
          map.set(key, {
            from,
            to: transition.to,
            count: (map.get(key)?.count ?? 0) + 1,
          });
        }
      }
    }
  }
  return [...map.values()].filter((edge) => phases.includes(edge.from) && phases.includes(edge.to));
}

function renderGrid(width, height) {
  const vertical = [];
  const horizontal = [];
  for (let x = 40; x < width; x += 40) {
    vertical.push(`<line x1="${x}" y1="0" x2="${x}" y2="${height}" />`);
  }
  for (let y = 40; y < height; y += 40) {
    horizontal.push(`<line x1="0" y1="${y}" x2="${width}" y2="${y}" />`);
  }
  return `<g stroke="${THEME.grid}" stroke-width="1">${vertical.join("")}${horizontal.join("")}</g>`;
}

function anchorPoint(source, target) {
  const dx = target.cx - source.cx;
  const dy = target.cy - source.cy;
  if (Math.abs(dx) > Math.abs(dy)) {
    return [
      dx >= 0 ? source.x + source.w : source.x,
      clamp(target.cy, source.y + 18, source.y + source.h - 18),
    ];
  }
  return [
    clamp(target.cx, source.x + 18, source.x + source.w - 18),
    dy >= 0 ? source.y + source.h : source.y,
  ];
}

function renderIndexHtml(posters) {
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>Machine architectural plates</title>
    <style>
      body {
        margin: 0;
        min-height: 100vh;
        background: ${THEME.bg};
        color: ${THEME.ink};
        font-family: "Avenir Next", "Helvetica Neue", Arial, sans-serif;
      }
      main {
        max-width: 1180px;
        margin: 0 auto;
        padding: 54px 32px 80px;
      }
      .eyebrow {
        color: ${THEME.muted};
        letter-spacing: 0.2em;
        text-transform: uppercase;
        font-size: 12px;
      }
      h1 {
        margin: 14px 0 12px;
        font-size: 54px;
        letter-spacing: -0.06em;
      }
      p {
        margin: 0 0 32px;
        max-width: 50rem;
        color: ${THEME.muted};
        line-height: 1.6;
      }
      .grid {
        display: grid;
        grid-template-columns: repeat(auto-fit, minmax(320px, 1fr));
        gap: 20px;
      }
      .card {
        display: block;
        padding: 28px;
        border-radius: 22px;
        background: ${THEME.panel};
        border: 1px solid ${THEME.border};
        color: inherit;
        text-decoration: none;
        box-shadow: 0 24px 42px rgba(0,0,0,0.25);
      }
      .card h2 {
        margin: 8px 0 10px;
        font-size: 32px;
        letter-spacing: -0.04em;
      }
      .card small {
        display: block;
        margin-top: 16px;
        color: ${THEME.faint};
        font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      }
    </style>
  </head>
  <body>
    <main>
      <div class="eyebrow">Generated architectural plates</div>
      <h1>Canonical machine posters</h1>
      <p>
        Large-format, regenerated plates built from the canonical TLA machine models
        and normalized contract metadata. Each poster is laid out as a phase core
        with subsystem halos, sidecar state blocks, and an effect bus.
      </p>
      <div class="grid">
        ${posters
          .map(
            (poster) => `<a class="card" href="./${poster.id}.html">
              <div class="eyebrow">${escapeHtml(poster.subtitle)}</div>
              <h2>${escapeHtml(poster.title)}</h2>
              <p>${poster.contract.inputs.length} inputs · ${poster.contract.signals.length} signals · ${poster.contract.effects.length} effects</p>
              <small>${escapeHtml(path.relative(repoRoot, poster.tlaPath))}</small>
            </a>`,
          )
          .join("")}
      </div>
    </main>
  </body>
</html>`;
}

function renderStyles(poster) {
  return `
    :root {
      --bg: ${THEME.bg};
      --shell: ${THEME.shell};
      --plate: ${THEME.plate};
      --panel: ${THEME.panel};
      --card: ${THEME.card};
      --border: ${THEME.border};
      --grid: ${THEME.grid};
      --ink: ${THEME.ink};
      --muted: ${THEME.muted};
      --faint: ${THEME.faint};
      --input: ${THEME.input};
      --signal: ${THEME.signal};
      --effect: ${THEME.effect};
      --routed: ${THEME.routed};
      --local: ${THEME.local};
      --external: ${THEME.external};
      --accent: ${poster.accent};
      --sink: ${THEME.sink};
    }
    * { box-sizing: border-box; }
    html, body { margin: 0; }
    body {
      background:
        radial-gradient(circle at 20% 0%, rgba(201, 109, 84, 0.08), transparent 30%),
        radial-gradient(circle at 90% 10%, rgba(132, 191, 215, 0.08), transparent 28%),
        linear-gradient(180deg, #090b0d 0%, #0b0d10 18%, #0b0d0f 100%);
      color: var(--ink);
      font-family: "Avenir Next", "Helvetica Neue", Arial, sans-serif;
    }
    code, pre, .mono {
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    .page-shell {
      min-height: 100vh;
      padding: 22px 24px 34px;
    }
    .page-index-link {
      display: inline-block;
      margin: 0 0 12px 6px;
      color: var(--accent);
      text-decoration: none;
      font-size: 11px;
      letter-spacing: 0.22em;
      text-transform: uppercase;
    }
    .architectural-plate {
      width: min(3520px, calc(100vw - 48px));
      max-width: 3520px;
      margin: 0 auto;
      padding: 10px;
      background:
        linear-gradient(180deg, rgba(255,255,255,0.02), transparent 24%),
        linear-gradient(90deg, rgba(255,255,255,0.01), transparent 22%, transparent 78%, rgba(255,255,255,0.01)),
        var(--shell);
      border: 1px solid rgba(255,255,255,0.11);
      border-radius: 24px;
      box-shadow:
        0 44px 120px rgba(0,0,0,0.5),
        inset 0 1px 0 rgba(255,255,255,0.05),
        inset 0 0 0 1px rgba(0,0,0,0.22);
    }
    .poster-svg {
      display: block;
      width: 100%;
      height: auto;
      border-radius: 18px;
    }
    .plate-header {
      display: flex;
      justify-content: space-between;
      gap: 18px;
      align-items: flex-end;
      padding: 2px 4px 10px;
      border-bottom: 1px solid rgba(255,255,255,0.08);
    }
    .title-plaque {
      flex: 1 1 auto;
      min-width: 0;
    }
    .eyebrow, .section-label, .cluster__eyebrow, .phase-card__eyebrow {
      color: var(--faint);
      font-size: 11px;
      letter-spacing: 0.2em;
      text-transform: uppercase;
    }
    h1 {
      margin: 6px 0 0;
      font-size: clamp(48px, 3.8vw, 84px);
      line-height: 0.94;
      letter-spacing: -0.07em;
      font-weight: 600;
    }
    .subtitle {
      margin: 8px 0 0;
      color: var(--muted);
      font-size: 14px;
      line-height: 1.35;
      max-width: 44rem;
    }
    .legend-plaque {
      width: 620px;
      display: grid;
      gap: 10px;
      padding: 12px 14px;
      border: 1px solid rgba(255,255,255,0.08);
      border-radius: 18px;
      background: rgba(255,255,255,0.025);
      box-shadow: inset 0 1px 0 rgba(255,255,255,0.04);
    }
    .legend-plaque__section {
      display: grid;
      gap: 10px;
    }
    .meta-grid {
      display: grid;
      grid-template-columns: repeat(2, minmax(220px, 1fr));
      gap: 8px;
      min-width: auto;
    }
    .meta-chip, .stat-chip {
      background: rgba(255,255,255,0.018);
      border: 1px solid rgba(255,255,255,0.08);
      border-radius: 12px;
      padding: 8px 10px;
    }
    .meta-chip span, .stat-chip span {
      display: block;
      color: var(--faint);
      text-transform: uppercase;
      letter-spacing: 0.14em;
      font-size: 10px;
    }
    .meta-chip strong, .stat-chip strong {
      display: block;
      margin-top: 3px;
      color: var(--ink);
      font-size: 11px;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      line-height: 1.35;
    }
    .legend-grid {
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      gap: 8px;
    }
    .legend-chip {
      display: flex;
      gap: 8px;
      align-items: center;
      padding: 8px 10px;
      border: 1px solid rgba(255,255,255,0.08);
      border-radius: 12px;
      background: rgba(255,255,255,0.018);
    }
    .legend-chip__swatch {
      width: 12px;
      height: 12px;
      border-radius: 2px;
      background: var(--accent);
      box-shadow: 0 0 0 1px rgba(255,255,255,0.08);
    }
    .legend-chip__swatch--input { background: var(--input); }
    .legend-chip__swatch--signal { background: var(--signal); }
    .legend-chip__swatch--effect { background: var(--effect); }
    .legend-chip strong {
      font-size: 12px;
      line-height: 1.2;
      text-transform: uppercase;
      letter-spacing: 0.08em;
    }
    .stat-band {
      display: grid;
      grid-template-columns: repeat(7, minmax(140px, 1fr));
      gap: 10px;
    }
    .canvas-surface {
      position: relative;
      width: calc(var(--canvas-width) * 1px - 52px);
      height: calc(var(--canvas-height) * 1px - 244px);
      margin-top: 18px;
    }
    .sidebar {
      position: absolute;
      display: grid;
      gap: 16px;
      align-content: start;
      z-index: 4;
    }
    .state-panel,
    .effect-panel,
    .invariant-panel {
      background: var(--panel);
      border: 1px solid rgba(255,255,255,0.08);
      border-radius: 14px;
      padding: 14px;
      box-shadow:
        inset 0 1px 0 rgba(255,255,255,0.03),
        0 10px 22px rgba(0,0,0,0.16);
      clip-path: polygon(10px 0, calc(100% - 10px) 0, 100% 10px, 100% calc(100% - 10px), calc(100% - 10px) 100%, 10px 100%, 0 calc(100% - 10px), 0 10px);
    }
    .state-panel__title {
      margin: 8px 0 0;
      font-size: 19px;
      letter-spacing: -0.035em;
      line-height: 1.05;
    }
    .state-field-list {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 6px;
      margin-top: 10px;
    }
    .state-field {
      min-height: 48px;
      padding: 8px 9px;
      border-radius: 10px;
      background: rgba(255,255,255,0.03);
      border: 1px solid rgba(255,255,255,0.06);
    }
    .state-field strong {
      display: block;
      font-size: 12px;
      line-height: 1.3;
    }
    .state-field span {
      display: block;
      margin-top: 4px;
      color: var(--muted);
      font-size: 10px;
      line-height: 1.4;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    .schematic-column {
      position: absolute;
      z-index: 3;
    }
    .schematic-plate {
      position: relative;
      background:
        radial-gradient(circle at 50% 0%, rgba(255,255,255,0.028), transparent 32%),
        linear-gradient(180deg, rgba(255,255,255,0.012), transparent 12%),
        var(--plate);
      border: 1px solid rgba(255,255,255,0.08);
      border-radius: 18px;
      box-shadow:
        inset 0 1px 0 rgba(255,255,255,0.04),
        inset 0 0 0 1px rgba(0,0,0,0.12),
        0 18px 42px rgba(0,0,0,0.22);
      overflow: hidden;
      clip-path: polygon(16px 0, calc(100% - 16px) 0, 100% 16px, 100% calc(100% - 16px), calc(100% - 16px) 100%, 16px 100%, 0 calc(100% - 16px), 0 16px);
    }
    .schematic-svg {
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
    }
    .phase-card,
    .cluster {
      position: absolute;
      overflow: hidden;
      border-radius: 14px;
      backdrop-filter: blur(3px);
      clip-path: polygon(10px 0, calc(100% - 10px) 0, 100% 10px, 100% calc(100% - 10px), calc(100% - 10px) 100%, 10px 100%, 0 calc(100% - 10px), 0 10px);
    }
    .phase-card {
      padding: 16px 18px 14px;
      border: 1px solid rgba(255,255,255,0.12);
      background: linear-gradient(180deg, rgba(109,143,160,0.11), rgba(255,255,255,0.03));
      box-shadow:
        0 14px 30px rgba(0,0,0,0.18),
        inset 0 1px 0 rgba(255,255,255,0.05);
    }
    .phase-card--emphasis {
      border-color: rgba(201,109,84,0.45);
      background: linear-gradient(180deg, rgba(201,109,84,0.16), rgba(255,255,255,0.04));
      box-shadow:
        0 24px 40px rgba(0,0,0,0.24),
        inset 0 1px 0 rgba(255,255,255,0.06);
    }
    .phase-card--sink {
      border-color: rgba(201,109,84,0.5);
      background: linear-gradient(180deg, rgba(68,18,18,0.8), rgba(25,12,12,0.95));
    }
    .phase-card h2 {
      margin: 8px 0 8px;
      font-size: 36px;
      line-height: 0.98;
      letter-spacing: -0.045em;
      font-weight: 600;
    }
    .phase-card__subtitle {
      color: var(--muted);
      font-size: 12px;
      line-height: 1.45;
    }
    .phase-card__stats {
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      margin-top: 12px;
      font-size: 11px;
      color: var(--ink);
      text-transform: uppercase;
      letter-spacing: 0.08em;
    }
    .phase-card__stats span {
      padding: 4px 8px;
      border-radius: 999px;
      background: rgba(255,255,255,0.08);
      border: 1px solid rgba(255,255,255,0.06);
    }
    .phase-card__stats--secondary span {
      color: var(--muted);
      background: rgba(255,255,255,0.04);
    }
    .cluster {
      padding: 14px 16px 14px;
      border: 1px solid rgba(255,255,255,0.08);
      background: linear-gradient(180deg, rgba(255,255,255,0.028), rgba(255,255,255,0.012));
      box-shadow: 0 16px 34px rgba(0,0,0,0.18);
    }
    .cluster--input {
      border-top: 3px solid var(--input);
    }
    .cluster--signal {
      border-top: 3px solid var(--signal);
    }
    .cluster--hybrid {
      border-top: 3px solid var(--accent);
    }
    .cluster__header {
      display: flex;
      justify-content: space-between;
      gap: 12px;
      align-items: flex-start;
    }
    .cluster__header h3 {
      margin: 8px 0 0;
      font-size: 20px;
      line-height: 1.05;
      letter-spacing: -0.035em;
      font-weight: 600;
    }
    .cluster__counts {
      display: grid;
      gap: 4px;
      color: var(--muted);
      font-size: 11px;
      text-transform: uppercase;
      letter-spacing: 0.12em;
      text-align: right;
    }
    .cluster__grid {
      display: grid;
      grid-template-columns: repeat(var(--cols), minmax(0, 1fr));
      gap: 7px 10px;
      margin-top: 10px;
    }
    .trigger-row {
      display: grid;
      grid-template-columns: 10px minmax(0, 1fr);
      gap: 10px;
      align-items: start;
      padding: 6px 0 6px;
      border-top: 1px solid rgba(255,255,255,0.05);
    }
    .trigger-row:first-child,
    .cluster__grid > .trigger-row:nth-child(-n + var(--cols)) {
      border-top: none;
    }
    .trigger-row__kind {
      width: 10px;
      height: 10px;
      margin-top: 5px;
      border-radius: 2px;
      background: var(--accent);
    }
    .trigger-row--input .trigger-row__kind {
      background: var(--input);
    }
    .trigger-row--signal .trigger-row__kind {
      background: var(--signal);
    }
    .trigger-row__name {
      font-size: 12px;
      font-weight: 700;
      line-height: 1.25;
      letter-spacing: 0.01em;
    }
    .trigger-row__path {
      margin-top: 2px;
      color: var(--muted);
      font-size: 9px;
      line-height: 1.3;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    .cluster__footer {
      display: grid;
      gap: 8px;
      margin-top: 10px;
      padding-top: 10px;
      border-top: 1px solid rgba(255,255,255,0.06);
      opacity: 0.72;
    }
    .token-lane {
      display: grid;
      grid-template-columns: 66px 1fr;
      gap: 10px;
      align-items: start;
    }
    .token-lane__label {
      color: var(--faint);
      text-transform: uppercase;
      letter-spacing: 0.14em;
      font-size: 10px;
      padding-top: 4px;
    }
    .token-lane__tokens,
    .effect-chip-list {
      display: flex;
      flex-wrap: wrap;
      gap: 6px;
    }
    .token-chip,
    .effect-chip {
      display: inline-flex;
      align-items: center;
      padding: 4px 8px;
      border-radius: 999px;
      font-size: 10px;
      line-height: 1.3;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      border: 1px solid rgba(255,255,255,0.08);
      background: rgba(255,255,255,0.04);
      color: var(--ink);
    }
    .token-chip--overflow {
      color: var(--muted);
    }
    .bottom-band {
      display: none;
    }
    .effect-lanes {
      display: grid;
      gap: 10px;
      margin-top: 14px;
    }
    .effect-lane {
      padding: 12px 12px 14px;
      border-radius: 12px;
      border: 1px solid rgba(255,255,255,0.07);
      background: rgba(255,255,255,0.03);
    }
    .effect-lane__title {
      margin-bottom: 10px;
      font-size: 12px;
      letter-spacing: 0.15em;
      text-transform: uppercase;
      color: var(--faint);
    }
    .effect-lane--routed { border-left: 4px solid var(--routed); }
    .effect-lane--external { border-left: 4px solid var(--external); }
    .effect-lane--local { border-left: 4px solid var(--local); }
    .invariant-grid {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 10px;
      margin-top: 14px;
    }
    .invariant-card {
      padding: 12px 14px;
      border-radius: 12px;
      border: 1px solid rgba(255,255,255,0.07);
      background: rgba(255,255,255,0.03);
    }
    .invariant-card h3 {
      margin: 0 0 8px;
      font-size: 15px;
      letter-spacing: -0.02em;
    }
    .invariant-card pre {
      margin: 0;
      color: var(--muted);
      font-size: 11px;
      line-height: 1.5;
      white-space: pre-wrap;
      word-break: break-word;
    }
    .footer-note {
      display: flex;
      justify-content: space-between;
      gap: 16px;
      margin-top: 16px;
      padding: 14px 4px 0;
      border-top: 1px solid rgba(255,255,255,0.08);
      color: var(--faint);
      font-size: 12px;
      line-height: 1.5;
    }
    .footer-note--plate {
      margin-top: 10px;
    }
    .metrics-rack {
      position: absolute;
      top: 0;
      left: 0;
      display: grid;
      grid-template-columns: repeat(7, minmax(72px, 1fr));
      gap: 8px;
      width: 600px;
      z-index: 5;
    }
    .effect-panel--canvas,
    .invariant-panel--canvas {
      position: absolute;
      z-index: 4;
    }
    @media (max-width: 2200px) {
      .meta-grid {
        grid-template-columns: 1fr 1fr;
        min-width: 480px;
      }
    }
    @media (max-width: 1680px) {
      .plate-header {
        flex-direction: column;
      }
      .legend-plaque {
        width: 100%;
      }
      .meta-grid {
        width: 100%;
      }
      .canvas-surface {
        overflow-x: auto;
        overflow-y: hidden;
      }
    }`;
}

function renderTriggerPath(transitions) {
  const segments = transitions.map((transition) => {
    const from = transition.from.join(" · ");
    if (transition.from.length === 1 && transition.from[0] === transition.to) {
      return `${from} ⟲`;
    }
    return `${from} → ${transition.to}`;
  });
  return segments.join(" / ");
}

function normalizePhaseList(label, phaseOrder) {
  const order = new Map(phaseOrder.map((phase, index) => [phase, index]));
  return label
    .split(" / ")
    .map((segment) => {
      if (!segment.includes("→") && !segment.includes("⟲")) {
        return segment;
      }
      const arrow = segment.includes("⟲") ? "⟲" : "→";
      const parts = segment.split(arrow);
      const left = parts[0]
        .split(" · ")
        .map((item) => item.trim())
        .sort((a, b) => (order.get(a) ?? 999) - (order.get(b) ?? 999))
        .join(" · ");
      const right = parts[1] ? parts[1].trim() : "";
      return arrow === "⟲" ? `${left} ⟲` : `${left} → ${right}`;
    })
    .join(" / ");
}

function extractWrites(body) {
  return unique(
    [...body.matchAll(/\b([A-Za-z_][A-Za-z0-9_]*)'\s*=/g)].map((match) => match[1]),
  );
}

function parseSignatureBullet(line) {
  const match = line.match(/^- `([^`]+)`(?:\((.*)\))?/);
  if (!match) return null;
  return {
    name: match[1],
    signature: `${match[1]}(${match[2] ?? ""})`,
  };
}

function extractBackticked(line) {
  return [...line.matchAll(/`([^`]+)`/g)].map((match) => match[1]);
}

function unique(items) {
  return [...new Set(items)];
}

function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

function escapeHtml(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

function cleanGeneratedText(text) {
  // Strip trailing intra-line whitespace and terminate with exactly one
  // newline so the rendered bytes are identical to the committed form
  // (end-of-file-fixer becomes a no-op and the byte-equality freshness
  // gate compares renderer truth, not hook-mutated bytes).
  return `${text.replace(/[ \t]+$/gm, "").replace(/\n*$/u, "")}\n`;
}

main();
