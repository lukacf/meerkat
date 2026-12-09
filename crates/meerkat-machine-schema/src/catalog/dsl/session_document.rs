//! SessionDocumentMachine — canonical session-document registry authority.
//!
//! This machine owns per-session "session document" lifecycle facts that are
//! consumed by every session path (`meerkat-core` session/recovery and
//! `meerkat-session` ephemeral service, including the runtime-less WASM
//! path). It is a true per-session REGISTRY keyed by `SessionId`, not a
//! stateless classifier: the canonical phase truth lives in the machine's
//! own `Map` state, and transitions compute from and mutate that map.
//!
//! For now it models only the FIRST-TURN region (ported verbatim from the
//! retired `SessionDeferredTurnAuthorityMachine`). The machine is named and
//! scoped for the broader session-document domain so later folds
//! (system-context, realtime-transcript, durable-config) can join the same
//! canonical machine.
#![allow(clippy::too_many_arguments)]

use meerkat_machine_dsl::machine;

use super::OptionValueExt;

/// Bridging key type for session identity. Maps to `meerkat_core::SessionId`.
///
/// The DSL needs `Ord + Hash + Clone` for `Map` keys; this newtype satisfies
/// that while staying a thin wrapper over the session id string.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct SessionId(pub String);

/// Opaque identity of one sealed recovery candidate. Binds the exact evidence
/// (session, runtime authority stamp, store-head digest, CAS token, observed
/// run identity) so a classification of one head can never authorize mutating
/// a later head. Derived by the shell as a digest over those facts; the
/// machine treats it as opaque.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct RecoveryCandidateId(pub String);

impl<T: Into<String>> From<T> for SessionId {
    fn from(value: T) -> Self {
        Self(value.into())
    }
}

impl SessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Per-session first-turn lifecycle phase.
///
/// `Inactive` is the Rust `Default`. The machine never reads an absent session:
/// its guards read `session_first_turn_phase` strictly (#1811), so the shell
/// recover-seeds the phase before driving any first-turn input, and an
/// unseeded session is refused (`AbsentMapKey`). `Pending` means the deferred first turn is
/// staged but not yet started, and `Consumed` is the absorbing terminal phase
/// once the first turn has started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SessionFirstTurnPhase {
    #[default]
    Inactive,
    Pending,
    Consumed,
}

/// Disposition for an initial-prompt staging decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SessionInitialPromptStageDecision {
    #[default]
    Clear,
    Store,
}

// ---------------------------------------------------------------------------
// Realtime-transcript region typed vocabulary (folded from the retired
// SessionRealtimeTranscriptAuthorityMachine).
//
// These are the SAME typed observation/decision enums the retired machine
// carried. The bulky per-item registry (`SessionRealtimeTranscriptState`,
// the content-segment maps, the causal ordering, message assembly) stays a
// NON-generated shell helper in meerkat-core: the DSL has no string-content
// op, no topological-order op, and no materialize-loop construct, so the
// shell computes those mechanical facts and feeds them as typed RAW
// observations. The machine decides the action vector / materialize verdict
// from those observations — never the other way around.
// ---------------------------------------------------------------------------

/// Provider-neutral role for a realtime transcript item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeTranscriptRoleKind {
    #[default]
    User,
    Assistant,
}

/// Output lane carried by an assistant realtime transcript item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeTranscriptLaneKind {
    #[default]
    Display,
    Spoken,
    SpokenUnmeasured,
}

/// Terminal-boundary stop-reason class observed for a realtime assistant turn.
///
/// `Failed` is a provider response that ended without completing (#1883). It
/// is never a `StopReason`: the shell resolves it only from
/// `AssistantTurnFailed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeTranscriptStopReasonKind {
    Cancelled,
    ToolUse,
    #[default]
    Other,
    Failed,
}

/// Per-item materialization verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeTranscriptMaterializeDecision {
    #[default]
    Wait,
    MarkSkipped,
    MaterializeUser,
    MaterializeAssistant,
}

/// Machine-owned disposition for a caller-stable non-text user-input
/// identity. The shell supplies only raw registry/materialization facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeUserContentIdentityDisposition {
    #[default]
    RejectInvalidIdentity,
    RejectUnmaterializedPredecessor,
    RejectConflict,
    AlreadyCommitted,
    CommitNew,
}

/// Machine-owned one-slot admission decision for a durable pending image-blob
/// anchor. The shell supplies only occupancy/exact-match observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeUserContentBlobStageDisposition {
    #[default]
    RejectOccupied,
    StageNew,
    ReuseExact,
}

/// Machine-owned recovery decision for the durable pending image-blob slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeUserContentBlobRecoveryDisposition {
    #[default]
    NoPending,
    RetryExact,
    CommitVerifiedBeforeCurrent,
    ClearInvalidBeforeCurrent,
}

/// Machine-owned legality decision for clearing the pending slot after a
/// reducer commit (or an exact already-committed replay).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RealtimeUserContentBlobFinalizeDisposition {
    #[default]
    RejectMismatch,
    NoPending,
    ClearCommitted,
}

/// Session-document disposition of authoritative final user input.
///
/// This machine owns whether canonical final input was committed or was
/// terminally missing. It deliberately does not classify compatibility with
/// the provisional handoff. MeerkatMachine derives Confirmed versus
/// MaterialConflict by comparing the sealed canonical digest with its exact
/// staged operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveTranscriptReconciliation {
    #[default]
    Provisional,
    Committed,
    Missing,
}

/// Closed row shape used for total live-context coverage classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveContextCommittedRowKind {
    #[default]
    UserText,
    AssistantText,
    /// Transcript-only assistant content with its original typed source.
    AssistantTranscript,
    NonText,
}

/// Closed ingress provenance for a committed transcript row considered for
/// live-context mirroring. Only the parent session's ordinary service-turn
/// commit is eligible. Same-shape text from live transcript and executor
/// mutation paths remains explicitly ineligible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveContextCommittedTextProvenance {
    #[default]
    ParentSessionServiceTurn,
    LiveRealtimeTranscript,
    ExecutorTrace,
}

/// Generated disposition for one exact canonical committed row. Every row
/// advances canonical coverage exactly once. Assistant observations make no
/// channel-presence claim; their optional quiet reassertion is runtime-owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveContextCommittedRowDisposition {
    #[default]
    MirrorParentText,
    AlreadyPresentInLiveChannel,
    AssistantObservation,
    ExcludedFromLiveContext,
}

/// Provider-neutral observation at the explicit terminal boundary for one
/// exact staged assistant playback target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveAssistantPlaybackTerminalObservation {
    #[default]
    Unmeasured,
    PlaybackComplete,
    ReportedPrefix,
}

/// SessionDocument-owned terminal decision for one exact staged assistant
/// playback target. `Unmeasured` is intentionally neither a delivery nor a
/// biological-hearing claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveAssistantPlaybackTerminalDisposition {
    #[default]
    Unmeasured,
    PlaybackComplete,
    TruncateToReportedPrefix,
    CallerConfirmedSnapshot,
}

// ---------------------------------------------------------------------------
// Durable-config region typed vocabulary (folded from the retired
// SessionDurableConfigAuthorityMachine).
//
// The metadata-persist / build-state-persist / build-state-restore admission
// verdicts branch only on a handful of decision-relevant facts (schema
// version, model presence, mob-tool authority context kind), so those are the
// only typed observations the inputs carry. The bulky `SessionMetadata` /
// `SessionBuildState` records stay in the meerkat-core shell; a config field
// the verdict never reads is not an authority input and is not modeled here.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Pending-continuation region typed vocabulary (folded from the retired
// non-canonical PendingContinuationAdmissionMachine).
//
// The pending-boundary is a session-document-tail-derived fact: given the
// typed `session_tail` class (the pure mechanical encoding of `messages.last()`
// produced by the `observe_session_tail` encoder, which stays a pure encoder)
// and the count of staged tool results, the machine decides whether a
// continuation has an effective pending boundary to run. This is the SAME
// `has_effective_pending_boundary` decision the retired machine carried; it now
// lives as a SessionDocumentMachine transition so both meerkat-core
// (`run_pending`) and meerkat-session (turn admission) drive the canonical
// machine and MIRROR the emitted disposition.
// ---------------------------------------------------------------------------

/// Provider-neutral class of the last message in a session's transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ObservedSessionTailKind {
    #[default]
    Empty,
    System,
    SystemNotice,
    User,
    BlockAssistant,
    ToolResults,
}

/// Disposition for a pending-continuation admission decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PendingContinuationDisposition {
    RunPending,
    #[default]
    NoPendingBoundary,
}

/// Public terminal witness emitted alongside a `NoPendingBoundary` disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PendingContinuationPublicTerminal {
    #[default]
    NoPendingBoundary,
}

// ---------------------------------------------------------------------------
// Resume-override-admission region (folded from the handwritten
// session_recovery.rs `resolve_effective_turn_config` override-admission and
// `resolve_resume_llm_binding` shell helpers under LUC-524 Dogma Invariant 1).
//
// The shell computes only typed presence/override observations against the
// surface recovery overrides and the durable session defaults (including the
// RAW first-turn phase — NOT the already-reduced overrides-allowed verdict). It
// carries NO pre-decided admission verdict. The machine decides the
// accept/reject verdict AND the effective LLM-binding selection below; the
// first-turn-overrides legality is re-derived here from the raw phase via the
// same `phase_allows_initial_turn_overrides` helper the first-turn region uses.
// ---------------------------------------------------------------------------

/// Typed reason a resume-override admission was rejected. The shell maps each
/// variant to its existing typed recovery-error message; the verdict is the
/// machine's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ResumeOverrideRejection {
    #[default]
    ProviderRequiresModel,
    BuildOnlyAfterFirstTurn,
}

/// Effective provider selection for a resumed turn's LLM binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ResumeProviderSelection {
    /// Recompute the provider from the (new) model — clear the stored provider.
    #[default]
    RecomputeFromModel,
    /// Use the explicit provider override.
    UseOverride,
    /// Retain the stored provider.
    UseStored,
}

/// Effective self-hosted-binding selection for a resumed turn's LLM binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ResumeSelfHostedSelection {
    /// Clear the persisted self-hosted server binding (model changed).
    #[default]
    Clear,
    /// Use the explicit self-hosted server route supplied for this recovery.
    UseOverride,
    /// Retain the persisted self-hosted server binding.
    Retain,
}

/// Machine-decided live-vs-durable session-document authority verdict. The
/// session-store shell extracts four pure boolean observations of session-
/// document divergence and mirrors this verdict: `LiveAuthoritative` keeps the
/// live (runtime) session document; `DurableAuthoritative` supersedes it with
/// the stored durable document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveSessionAuthorityKind {
    /// The live (runtime) session document remains authoritative.
    #[default]
    LiveAuthoritative,
    /// The durable (stored) session document supersedes the live one.
    DurableAuthoritative,
}

/// Typed reason the durable session document superseded the live one. The
/// machine — not the shell — encodes the precedence (archived > uncommitted
/// transcript > stored transcript-revision divergence) and mints this typed
/// reason, replacing the prior `&'static str` folklore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LiveSessionAuthorityReason {
    /// The stored session document is archived.
    #[default]
    StoredArchived,
    /// The live transcript carries uncommitted (ahead-of-durable) messages.
    LiveUncommittedTranscript,
    /// The stored transcript revision diverged from the live revision.
    StoredTranscriptRevisionDiverged,
}

/// How many distinct run identities the durable tail carries.
///
/// A recoverable lost boundary is exactly one run; zero means the tail's
/// messages carry no run identity to bind a recovery commit to, and more than
/// one means multiple boundary commits were lost — both unclassifiable for the
/// first cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RunIdCardinality {
    #[default]
    NoRunId,
    SingleRunId,
    MultipleRunIds,
    /// The tail holds no assistant message and no tool result, so no row of
    /// it could carry a run id: the first commit of a round whose assistant
    /// message only the run cursor holds (round zero, or the round after a
    /// rewrite), or a run's closing save before any assistant row, possibly
    /// with no new message at all. The shell has already checked that the
    /// store-issued provisional binding names the exact physical head. On a
    /// strict continuation that binding attributes the tail to its run; on a
    /// rewrite descendant only an agreeing run cursor does. Declared last so
    /// the earlier variants keep their positions.
    NoRunRows,
}

/// The terminal stop shape of the durable tail's last assistant message.
///
/// Coarse by design: the classifier needs "the provider ended the turn"
/// (EndTurn), "the turn stopped to run tools" (ToolUse), "no terminal was
/// recorded" (Absent — interrupted mid-stream), or "some other recorded stop"
/// (Other — refusals, token limits; unclassifiable for the first cut).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DurableTailStopReason {
    #[default]
    Absent,
    EndTurn,
    ToolUse,
    Other,
}

/// What kind of recovery the durable tail admits.
///
/// Classification only — authorization is MeerkatMachine's, and no class ever
/// authorizes discarding the tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DurableTailRecoveryClass {
    /// The tail is one complete turn whose boundary commit never landed:
    /// single run, EndTurn terminal, no dangling tool calls, no orphan
    /// results, nothing after the terminal.
    CompletedCandidate,
    /// The tail is one interrupted turn that recovery can close: single run,
    /// structurally coherent, but the turn never reached EndTurn (stopped at
    /// tool use or mid-stream).
    InterruptedRepairableCandidate,
    /// Anything else. Held intact; never served, never discarded.
    #[default]
    Ambiguous,
    /// The tail is a durable session's open run at a committed round: the
    /// repairable shape, with a run cursor that agrees with the transcript
    /// and names the tail's run, whose bound inputs are all still open. The
    /// run continues from its last committed round instead of closing.
    ///
    /// Declared last so the earlier variants keep their positions.
    ContinuableCandidate,
}

/// What the durable tail's run cursor says, compared with its transcript.
///
/// The shell extracts this MECHANICALLY; the machine assigns meaning. A
/// cursor agrees when it names the tail's run and, while its round's tool
/// calls are pending, the staged assistant message and its tool call ids are
/// absent from the transcript. Fail closed: the default is the value that
/// can only hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DurableTailRunCursor {
    /// The tail carries a cursor that does not agree with its transcript.
    #[default]
    Disagrees,
    /// The tail carries no run cursor.
    Absent,
    /// The tail carries a run cursor that agrees with its transcript.
    Agrees,
}

/// How a durable store row relates to the committed runtime authority
/// transcript.
///
/// The shell extracts this MECHANICALLY (digest-verified prefix comparison);
/// the machine assigns meaning. Replaces the pair of shell booleans
/// (`row_continues_authority`, `row_is_runtime_checkpoint`) whose conjunction
/// silently encoded a policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DurableHeadRelation {
    /// No durable row, or the row is byte-identical to the authority.
    #[default]
    AbsentOrExact,
    /// The runtime authority leads the durable row. Ordinary forward progress.
    RuntimeSnapshotAhead,
    /// The row contains the authority as a digest-verified exact prefix and
    /// holds additional durable content beyond it.
    VerifiedStrictDescendant,
    /// The row and the authority genuinely fork.
    Diverged,
    /// The relation could not be established from available evidence.
    Unverifiable,
    /// The row descends from the authority through store-proven transcript
    /// rewrite occurrences. The store-issued provisional names the authority,
    /// the persisted rewrite rows bridge both rewrite prefixes, and the
    /// authority's exact row prefix chains into the first post-authority
    /// occurrence. A rewrite replaced rows, so it is not a message-prefix
    /// extension.
    ///
    /// Declared last so the earlier variants keep their positions.
    VerifiedRewriteDescendant,
}

// ---------------------------------------------------------------------------
// Lifecycle-terminal region (LUC-524 R004 fold). Archive lifecycle truth was
// MODE-SPLIT: runtime-backed archived-ness was owned by MeerkatMachine
// `Retire` while store-only archived-ness was owned by the session document's
// `session_lifecycle_terminal` metadata key, with a warn-continue divergence
// window (machine retired -> projection save failed -> durable doc stayed
// Active -> standalone reopen resurrected the session). THIS machine now owns
// the `lifecycle_terminal` fact for ALL profiles: both the runtime-backed and
// the store-only archive paths drive `ArchiveSessionDocument`, and the shell
// realizes the machine's action vector fail-closed (durable document commit
// FIRST, runtime retire SECOND — a failure anywhere fails the archive
// operation, so `RuntimeState::Retired` implies the durable document is
// Archived and the divergence window is unrepresentable).
// ---------------------------------------------------------------------------

/// Canonical lifecycle-terminal class for a session document. `Active` is the
/// Rust `Default` and the value the shell recover-seeds for a document with no
/// terminal fact; the machine never reads an unseeded session (strict guard
/// reads, #1811), it refuses it;
/// `Archived` is the absorbing terminal class. Maps to
/// `meerkat_core::SessionLifecycleTerminal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SessionDocumentLifecycle {
    #[default]
    Active,
    Archived,
}

/// Machine-decided disposition for a session-document archive request.
///
/// Idempotence decision (documented contract): archiving an already-Archived
/// document resolves to the explicit `AlreadyArchived` verdict — a total
/// verdict, never a guard no-match — with an empty action vector (no document
/// re-write, no runtime retire). The public surface contract maps
/// `AlreadyArchived` to its existing `NotFound` error, so re-archive remains
/// observably idempotent at the API while the machine owns the decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SessionArchiveDisposition {
    #[default]
    Archive,
    AlreadyArchived,
}

/// Typed observation of the runtime half of a session archive.
///
/// The session-document snapshot and the runtime snapshot are independent
/// durable facts. In particular, a durable session document does not prove
/// that the runtime needs retirement, while a runtime session snapshot can
/// require retirement even when no lifecycle row has been written yet.
/// `QuiescentTerminal` covers the generated `Retired` and `Destroyed`
/// terminals, neither of which requires another Retire command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SessionArchiveRuntimeObservation {
    #[default]
    Absent,
    RetirementRequired,
    QuiescentTerminal,
}

/// Machine-owned disposition for realizing a committed runtime checkpoint as
/// a compatibility session-document projection.
///
/// `Archived` is absorbing: a delayed runtime-loop teardown checkpoint may
/// still carry valid committed runtime bytes, but it must not overwrite the
/// terminal document or invoke its downstream projection writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RuntimeCheckpointProjectionDisposition {
    #[default]
    IgnoreArchived,
    Project,
}

/// Machine-owned lifecycle merge for reconciling two verified session
/// documents.
///
/// The lifecycle terminal merges by AUTHORITY OWNER, never by transcript
/// election: `Archived` is an absorbing field-level fact, so when EITHER
/// verified document carries the Archived terminal, the reconciled result
/// must carry it too. `CarryArchived` is the fail-closed default;
/// `CarryAuthority` leaves the selected authority's lifecycle untouched
/// when neither observation is archived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SessionDocumentLifecycleMerge {
    #[default]
    CarryArchived,
    CarryAuthority,
}

// ---------------------------------------------------------------------------
// Transcript-edit region (folded from the meerkat-session persistent.rs
// `persist_transcript_fork` / `persist_transcript_rewrite` commit paths under
// LUC-524). The persist paths commit a fork or rewrite DIRECTLY via
// `save_normalized_session` / `commit_prepared_whole_blob_rewrite_boundary`
// with no machine authorization gate. This region authorizes the commit: the
// shell carries the typed `TranscriptEditKind` directive (fork vs rewrite) and
// drives the transition BEFORE persisting; `save_normalized_session` /
// `commit_prepared_whole_blob_rewrite_boundary` become the effect HANDLER, not
// the decision-maker.
// ---------------------------------------------------------------------------

/// Typed class of an authorized transcript-edit commit.
///
/// `Fork` covers `fork_session` / `fork_session_replace` (the
/// `persist_transcript_fork` path); `Rewrite` covers
/// `rewrite_session_transcript` / `restore_session_transcript_revision` (the
/// `persist_transcript_rewrite` path). The producer constructs the typed
/// directive at the seam — no shell code reclassifies an edit kind from a
/// string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum TranscriptEditKind {
    #[default]
    Fork,
    Rewrite,
}

// ---------------------------------------------------------------------------
// Operator-instruction region typed vocabulary.
//
// The machine holds each session's operator-instruction facts per slot: the
// recorded target (revision, effect, digest and body bytes per slot), its
// owner (and the mob a mob owner is) and generation, the slots in effect
// (the same per slot) and the target generation they realize, and the
// entry-sequence high-water. A slot key is the
// slot's canonical string; a digest is `sha256:<hex>`, and empty while the
// slot is Absent; a mob id is empty unless the owner is a mob. The slots in
// effect are Active slots only: an application puts the target's Active
// slots in effect, so a revoked slot leaves them exactly as the shell's
// recovery from entry rows leaves it. The shell
// recovers the target from its durable projection of this state and the
// slots in effect from the session's entry rows (a transcript fact), keeps
// the bodies by digest, and renders entries from this state. Ownership,
// revision order, the slot limit, the active budget, the application
// boundary, deferral, the entry sequence and the fold source are all decided
// here.
// ---------------------------------------------------------------------------

/// Who owns a session's recorded operator-instruction target. `Unowned` is
/// the Rust `Default`: no owner holds a target (none was recorded, or a mob
/// released it), and an unowned target is empty, so whatever is still in
/// effect is revoked at the next fresh run start. A session-owned target is
/// written slot by slot by the session's own host; a mob-owned one is a
/// whole member snapshot its mob delivers by generation, and the machine
/// records which mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionTargetOwner {
    #[default]
    Unowned,
    Session,
    Mob,
}

/// Whether a slot's body applies. Maps to `meerkat_core::InstructionEffect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionEffect {
    #[default]
    Absent,
    Active,
}

/// How a run starts, from the turn's resolved start disposition: a content
/// turn or a run of a pending tail starts fresh, a resumed run continues,
/// and a turn with no pending boundary runs nothing. `NoRun` is the Rust
/// `Default`: nothing applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionRunStart {
    FreshRun,
    ResumeRun,
    #[default]
    NoRun,
}

/// How the session's model carries a System row after conversation rows:
/// anywhere, only inside the leading System prefix, or not at all.
/// `Unavailable` is the fail-closed Rust `Default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionLowering {
    MidConversation,
    LeadingPrefixOnly,
    #[default]
    Unavailable,
}

/// Outcome of a recorded write or record: `Recorded` changed the target,
/// `Duplicate` is an exact retry or an already-recorded generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionWriteOutcome {
    Recorded,
    #[default]
    Duplicate,
}

/// Typed refusal of a write or record. Maps to the matching
/// `meerkat_core::InstructionSetErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionWriteRefusal {
    #[default]
    StaleRevision,
    RevisionConflict,
    OwnedByMob,
    OwnedBySession,
    SlotLimitExceeded,
    UnknownSlot,
    OwnedByOtherMob,
    ActiveSetBudgetExceeded,
}

/// Why a fresh run start leaves pending changes pending: the wire of the
/// session's model carries no System row an entry can take. A model that
/// carries System rows only inside the leading System prefix defers nothing:
/// its entry is appended like any other and its model request places it
/// inside that prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionDeferReason {
    #[default]
    LoweringUnavailable,
}

/// The set a compaction fold renders its snapshot from: what is in effect,
/// or the recorded target when the fold is at a run's first request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum InstructionFoldSource {
    #[default]
    Effective,
    Target,
}

// ---------------------------------------------------------------------------
// Activation-body retirement region typed vocabulary.
//
// The machine holds, per session and per instruction activation key (the
// key's canonical string), how many activation rows of the key the
// transcript holds (every origin), how many of them, oldest first, carry a
// retired body, and whether the key's newest row is the session's own. The
// shell recovers these counts from the session's transcript before a
// compaction, which asks the machine which bodies to retire, and maps "the
// first `retired` rows of a key" onto rows; a key's retired rows always
// precede its live ones, so the mapping is exact. Bodies, digests and
// offsets stay in the shell.
// ---------------------------------------------------------------------------

/// Whether an instruction activation key's newest row is the session's own
/// activation or a row a fork copied from its source. `Own` is the Rust
/// `Default`, the stricter case: it is the session's effective activation
/// of the key, whose body is never retired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ActivationHeadOrigin {
    #[default]
    Own,
    Copied,
}

// ---------------------------------------------------------------------------
// Product-guidance region typed vocabulary.
//
// Product guidance is a text of the product's own (a compiled-in skill) that
// a session is given when its build matched the text: the rule of the match
// is the product's, and the shell states its answer. The machine holds, per
// session and per guidance (the skill's name), the version and the digest
// of the text the session's status speaks of, and that status. The shell
// recovers them from its durable projection of this state, tells the
// machine what each build of the session observed, tells it at a run start
// that the text is in the input of the run that starts, and tells it when
// a compaction folded the text away. Whether the session was given the
// text, is owed it or cannot be given it, and that an existing session is
// given it only at a fresh run start, is decided here. The text, its
// resolution and its rendering stay in the shell.
// ---------------------------------------------------------------------------

/// Where a session stands with one guidance. `GivenAtBirth`: the first
/// prompt holds the text. `GivenAtRunStart`: a fresh run's input carried it.
/// `DeferredAwaitingRunStart` and `DeferredFolded`: the text is due at the
/// next fresh run start of a session that existed before (the latter after
/// a compaction folded it away); a road that is not open closes them.
/// `DeferredAwaitingFirstRun`: the session was created under the guidance
/// and its first prompt does not hold the text, so its first fresh run
/// start, which is its birth, gives it on every road.
/// `UnavailableGovernedHost`, `UnavailableSkillsUnavailable` and
/// `UnavailableUnresolved`: the text is due and cannot be given, with the
/// reason. `NotApplicable`: the guidance did not match the latest build,
/// and the session was never given it. `UnavailableUnresolved` is the
/// fail-closed Rust `Default`: no default ever reads as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum GuidanceStatus {
    GivenAtBirth,
    GivenAtRunStart,
    DeferredAwaitingRunStart,
    DeferredFolded,
    UnavailableGovernedHost,
    UnavailableSkillsUnavailable,
    #[default]
    UnavailableUnresolved,
    NotApplicable,
    DeferredAwaitingFirstRun,
}

/// What a build says of the road by which a session that existed before is
/// given a guidance at a fresh run start: open; closed because the
/// session's runtime is governed (content nobody authorized is not added to
/// a turn of a session that already exists); or closed because the build
/// has no skill engine. `SkillsUnavailable` is the fail-closed Rust
/// `Default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum GuidanceBuildRoad {
    Open,
    GovernedHost,
    #[default]
    SkillsUnavailable,
}

machine! {
    machine SessionDocumentMachine {
        version: 1,
        rust: "self" / "catalog::dsl::session_document",

        state {
            lifecycle_phase: SessionDocumentPhase,
            session_first_turn_phase: Map<SessionId, Enum<SessionFirstTurnPhase>>,
            session_pending_initial_prompt_present: Map<SessionId, bool>,
            session_pending_tool_results_count: Map<SessionId, u64>,
            session_lifecycle_terminal: Map<SessionId, Enum<SessionDocumentLifecycle>>,
            session_live_channel_id: Map<SessionId, String>,
            session_live_interaction_id: Map<SessionId, String>,
            session_live_transcript_reconciliation: Map<SessionId, Enum<LiveTranscriptReconciliation>>,
            session_live_provisional_transcript_present: Map<SessionId, bool>,
            session_live_assistant_playback_response_id: Map<SessionId, String>,
            session_live_assistant_playback_item_id: Map<SessionId, String>,
            session_live_assistant_playback_content_index: Map<SessionId, u64>,
            // Provider finality and playback terminality are independent
            // facts. Either may arrive first. SessionDocument owns their
            // one-use join so provider adapters never retain semantic pending
            // state while waiting for the other observation.
            session_live_assistant_final_chars: Map<SessionId, u64>,
            session_live_assistant_final_digest: Map<SessionId, String>,
            session_live_assistant_terminal_observation: Map<SessionId, Enum<LiveAssistantPlaybackTerminalObservation>>,
            session_live_assistant_terminal_prefix_chars: Map<SessionId, u64>,
            session_live_assistant_terminal_prefix_digest: Map<SessionId, String>,
            // Operator-instruction region. One entry per session the shell
            // recovered: the owner and the mob a mob owner is, the target
            // generation, the recorded target and the slots in effect per
            // slot (revision, effect, digest, body bytes), and the
            // entry-sequence high-water. The guards read these strictly, so
            // an unrecovered session is refused.
            session_instruction_owner: Map<SessionId, Enum<InstructionTargetOwner>>,
            session_instruction_owner_mob: Map<SessionId, String>,
            session_instruction_target_generation: Map<SessionId, u64>,
            session_instruction_target_revision: Map<SessionId, Map<String, u64>>,
            session_instruction_target_effect: Map<SessionId, Map<String, Enum<InstructionEffect>>>,
            session_instruction_target_digest: Map<SessionId, Map<String, String>>,
            session_instruction_target_bytes: Map<SessionId, Map<String, u64>>,
            session_instruction_effective_revision: Map<SessionId, Map<String, u64>>,
            session_instruction_effective_effect: Map<SessionId, Map<String, Enum<InstructionEffect>>>,
            session_instruction_effective_digest: Map<SessionId, Map<String, String>>,
            session_instruction_effective_bytes: Map<SessionId, Map<String, u64>>,
            session_instruction_effective_generation: Map<SessionId, u64>,
            session_instruction_entry_sequence: Map<SessionId, u64>,
            // Activation-body retirement region. One entry per session the
            // shell recovered, keyed by activation key: how many activation
            // rows of the key the transcript holds, how many of them, oldest
            // first, carry a retired body, and whether the key's newest row
            // is the session's own.
            session_activation_rows: Map<SessionId, Map<String, u64>>,
            session_activation_retired: Map<SessionId, Map<String, u64>>,
            session_activation_head_origin: Map<SessionId, Map<String, Enum<ActivationHeadOrigin>>>,
            // Product-guidance region. One entry per session the shell
            // recovered, keyed by guidance: the version and the digest of
            // the text the status speaks of, and the status.
            session_guidance_version: Map<SessionId, Map<String, u64>>,
            session_guidance_digest: Map<SessionId, Map<String, String>>,
            // Only an actual run-start delivery can bind this rendering. A
            // legacy given record without the witness cannot certify a block.
            session_guidance_rendering: Map<SessionId, Map<String, Option<String>>>,
            session_guidance_status: Map<SessionId, Map<String, Enum<GuidanceStatus>>>,
        }

        init(Ready) {
            session_first_turn_phase = EmptyMap,
            session_pending_initial_prompt_present = EmptyMap,
            session_pending_tool_results_count = EmptyMap,
            session_lifecycle_terminal = EmptyMap,
            session_live_channel_id = EmptyMap,
            session_live_interaction_id = EmptyMap,
            session_live_transcript_reconciliation = EmptyMap,
            session_live_provisional_transcript_present = EmptyMap,
            session_live_assistant_playback_response_id = EmptyMap,
            session_live_assistant_playback_item_id = EmptyMap,
            session_live_assistant_playback_content_index = EmptyMap,
            session_live_assistant_final_chars = EmptyMap,
            session_live_assistant_final_digest = EmptyMap,
            session_live_assistant_terminal_observation = EmptyMap,
            session_live_assistant_terminal_prefix_chars = EmptyMap,
            session_live_assistant_terminal_prefix_digest = EmptyMap,
            session_instruction_owner = EmptyMap,
            session_instruction_owner_mob = EmptyMap,
            session_instruction_target_generation = EmptyMap,
            session_instruction_target_revision = EmptyMap,
            session_instruction_target_effect = EmptyMap,
            session_instruction_target_digest = EmptyMap,
            session_instruction_target_bytes = EmptyMap,
            session_instruction_effective_revision = EmptyMap,
            session_instruction_effective_effect = EmptyMap,
            session_instruction_effective_digest = EmptyMap,
            session_instruction_effective_bytes = EmptyMap,
            session_instruction_effective_generation = EmptyMap,
            session_instruction_entry_sequence = EmptyMap,
            session_activation_rows = EmptyMap,
            session_activation_retired = EmptyMap,
            session_activation_head_origin = EmptyMap,
            session_guidance_version = EmptyMap,
            session_guidance_digest = EmptyMap,
            session_guidance_rendering = EmptyMap,
            session_guidance_status = EmptyMap,
        }

        terminal []

        phase SessionDocumentPhase {
            Ready,
        }

        input SessionDocumentInput {
            MarkSessionInitialTurnPending { session_id: SessionId },
            StartSessionInitialTurn { session_id: SessionId },
            StageSessionInitialPrompt { session_id: SessionId, prompt_has_content: bool },
            StageSessionToolResults { session_id: SessionId, result_count: u64 },
            ConsumeSessionDeferredInputs { session_id: SessionId },
            RestoreSessionConsumedInputs {
                session_id: SessionId,
                restore_first_turn_pending: bool,
                pending_initial_prompt_present: bool,
                pending_tool_result_message_count: u64,
            },
            RecoverSessionFirstTurnPhase {
                session_id: SessionId,
                phase: Enum<SessionFirstTurnPhase>,
                pending_initial_prompt_present: bool,
                pending_tool_result_message_count: u64,
            },
            ResolveSessionFirstTurnOverridesAllowed { session_id: SessionId },

            // -----------------------------------------------------------
            // Realtime-transcript region (folded from the retired
            // SessionRealtimeTranscriptAuthorityMachine).
            //
            // Each input carries only typed RAW observations the shell
            // computes mechanically against its bulky
            // `SessionRealtimeTranscriptState` (set membership, segment
            // concat emptiness, per-item flags). NONE carries a pre-decided
            // action. The machine resolves the action vector / materialize
            // verdict below.
            // -----------------------------------------------------------
            ResolveRealtimeItemObserved {
                role: Enum<RealtimeTranscriptRoleKind>,
                response_discarded: bool,
            },
            ResolveRealtimeItemSkipped,
            ResolveRealtimeUserTranscriptFinal {
                text_present: bool,
                segment_empty: bool,
                segment_matches: bool,
            },
            ResolveRealtimeUserContentFinal {
                content_present: bool,
                segment_empty: bool,
                segment_matches: bool,
            },
            ResolveRealtimeUserContentIdentity {
                identity_fields_valid: bool,
                key_tombstoned: bool,
                predecessor_materialized: bool,
                existing_identity_present: bool,
                existing_payload_matches: bool,
                target_item_id_available: bool,
                reducer_commit_proof_required: bool,
                reducer_commit_proof_present: bool,
            },
            ResolveRealtimeUserContentBlobStage {
                pending_present: bool,
                pending_matches_request: bool,
            },
            ResolveRealtimeUserContentBlobRecovery {
                pending_present: bool,
                request_matches_pending: bool,
                pending_blob_valid: bool,
            },
            ResolveRealtimeUserContentBlobFinalize {
                pending_present: bool,
                pending_matches_committed: bool,
            },
            ResolveRealtimeAssistantDelta {
                response_id_valid: bool,
                response_discarded: bool,
                delta_id_present: bool,
                delta_id_seen: bool,
                item_has_text: bool,
                current_lane: Enum<RealtimeTranscriptLaneKind>,
                requested_lane: Enum<RealtimeTranscriptLaneKind>,
                response_completed: bool,
                text_after_write_present: bool,
            },
            ResolveRealtimeAssistantTextReplacement {
                response_id_valid: bool,
                response_discarded: bool,
                item_materialized: bool,
                item_has_text: bool,
                current_lane: Enum<RealtimeTranscriptLaneKind>,
                requested_lane: Enum<RealtimeTranscriptLaneKind>,
                response_completed: bool,
                text_after_replace_present: bool,
            },
            ResolveRealtimeAssistantTurnCompleted {
                response_id_valid: bool,
                response_discarded: bool,
                stop_reason: Enum<RealtimeTranscriptStopReasonKind>,
            },
            ResolveRealtimeAssistantTurnInterrupted {
                response_id_valid: bool,
            },
            ResolveRealtimeAssistantPlaybackSnapshot {
                target_matches: bool,
                snapshot_present: bool,
                response_discarded: bool,
                item_materialized: bool,
                requested_lane: Enum<RealtimeTranscriptLaneKind>,
            },
            ResolveRealtimeMaterializeCandidate {
                item_materialized: bool,
                predecessor_materialized: bool,
                item_skipped: bool,
                item_ready: bool,
                item_text_present: bool,
                role: Enum<RealtimeTranscriptRoleKind>,
                response_id_present: bool,
                completion_present: bool,
                completion_usage_consumed: bool,
            },
            RestoreRealtimeTranscriptState {
                item_count: u64,
                first_seen_count: u64,
                first_seen_unique_count: u64,
                every_item_has_order_entry: bool,
                every_order_entry_has_item: bool,
                all_materialized_predecessor_references_exist: bool,
                no_self_predecessor_references: bool,
                causal_graph_acyclic: bool,
                all_materialized_items_have_materialized_ancestry: bool,
                all_identity_fields_valid: bool,
                all_user_content_identity_keys_match: bool,
                all_user_content_identity_fields_valid: bool,
                all_user_content_identity_item_ids_unique: bool,
                all_user_content_identities_reference_materialized_user_items: bool,
                all_user_content_tombstones_valid: bool,
                user_content_identities_and_tombstones_disjoint: bool,
                pending_user_content_blob_fields_valid: bool,
                pending_user_content_blob_uncommitted: bool,
                all_delta_ids_valid: bool,
                all_completion_response_ids_valid: bool,
                all_discarded_response_ids_valid: bool,
                all_materialized_items_were_ready_or_skipped: bool,
                all_assistant_items_have_response_unless_skipped: bool,
                all_ready_assistant_items_have_completion_or_are_skipped: bool,
                all_materialized_assistant_completions_consumed: bool,
                all_completed_assistant_text_items_are_ready_or_materialized_or_skipped: bool,
                all_discarded_assistant_items_are_skipped_or_materialized: bool,
            },
            AdmitLiveInteractionTranscript {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
            },
            StageLiveProvisionalUserTranscript {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                provisional_has_content: bool,
            },
            ReconcileLiveFinalUserTranscript {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                reconciliation: Enum<LiveTranscriptReconciliation>,
            },
            CompleteLiveInteractionTranscript {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
            },
            AdmitLiveAssistantPlaybackTarget {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
            },
            RecoverLiveAssistantPlaybackTarget {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
            },
            ResolveLiveAssistantPlaybackOnChannelClose {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
            },
            ObserveLiveAssistantPlaybackSnapshot {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                snapshot_chars: u64,
                snapshot_digest: String,
                canonical_chars: u64,
                canonical_digest: String,
                prefix_matches_snapshot: bool,
                observation_only: bool,
            },
            ObserveLiveAssistantPlaybackFinal {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                authoritative_assistant_chars: u64,
                authoritative_text_digest: String,
                pending_terminal_observation: Enum<LiveAssistantPlaybackTerminalObservation>,
                pending_reported_prefix_chars: u64,
                pending_reported_prefix_digest: String,
                reported_prefix_matches_authoritative: bool,
            },
            RecoverLiveAssistantPlaybackFinal {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                authoritative_assistant_chars: u64,
                authoritative_text_digest: String,
            },
            ObserveLiveAssistantPlaybackTerminal {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                observation: Enum<LiveAssistantPlaybackTerminalObservation>,
                reported_prefix_chars: u64,
                reported_prefix_digest: String,
                authoritative_assistant_chars: u64,
                authoritative_text_digest: String,
                authoritative_assistant_final: bool,
                reported_prefix_matches_authoritative: bool,
            },
            RecoverLiveAssistantPlaybackTerminal {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                observation: Enum<LiveAssistantPlaybackTerminalObservation>,
                reported_prefix_chars: u64,
                reported_prefix_digest: String,
            },
            ClassifyLiveContextCommittedRow {
                session_id: SessionId,
                canonical_row_sequence: u64,
                row_kind: Enum<LiveContextCommittedRowKind>,
                provenance: Enum<LiveContextCommittedTextProvenance>,
                content_digest: String,
                store_commit_authority: String,
            },

            // -----------------------------------------------------------
            // Durable-config region (folded from the retired
            // SessionDurableConfigAuthorityMachine).
            //
            // Each input carries ONLY the typed facts the machine's
            // authorization decision actually reads — it is NOT a mirror of
            // the shell's bulky `SessionMetadata` / `SessionBuildState` record.
            // The shell persists the full record; this machine owns the
            // admit/reject verdict over the decision-relevant facts alone
            // (modeling the full record as quantified inputs would be dead
            // weight here — the machine records none of it via `update {}` —
            // and an intractable TLC cross-product). NONE carries a
            // pre-decided verdict. Rejection surfaces as the input matching no
            // transition.
            // -----------------------------------------------------------
            AuthorizeSessionMetadataPersist {
                schema_version: u64,
                model_present: bool,
            },
            AuthorizeSessionBuildStatePersist {
                mob_tool_authority_context_present: bool,
                mob_tool_authority_context_generated: bool,
            },
            RestoreSessionBuildState,

            // -----------------------------------------------------------
            // Pending-continuation region (folded from the retired
            // PendingContinuationAdmissionMachine). The input carries only the
            // typed RAW observations the shell computes mechanically (the
            // session-tail class from the pure `observe_session_tail` encoder
            // and the staged tool-result count). It carries NO pre-decided
            // disposition. The machine resolves RunPending / NoPendingBoundary
            // below from those observations via `has_effective_pending_boundary`.
            // -----------------------------------------------------------
            ResolvePendingContinuation {
                session_tail: Enum<ObservedSessionTailKind>,
                staged_tool_result_count: u64,
            },

            // -----------------------------------------------------------
            // Resume-override-admission region. The input carries only typed
            // presence/override observations and the RAW first-turn phase the
            // shell read from durable session state. It carries NO pre-decided
            // verdict. The machine resolves accept (with the effective
            // LLM-binding selection) or a typed rejection below.
            // -----------------------------------------------------------
            AuthorizeSessionResumeOverrides {
                provider_override_present: bool,
                model_override_present: bool,
                self_hosted_server_override_present: bool,
                has_build_only_overrides: bool,
                first_turn_phase: Enum<SessionFirstTurnPhase>,
            },

            // -----------------------------------------------------------
            // Live-vs-durable session-document authority reconciliation. The
            // session-store shell extracts FOUR pure boolean observations of
            // session-document divergence (stored transcript revision diverged,
            // live transcript carries uncommitted messages, stored document
            // archived). It carries NO
            // pre-decided verdict and NO string reason. THIS machine — not a
            // handwritten boolean reducer — owns the LiveAuthoritative-vs-
            // DurableAuthoritative verdict AND the precedence (archived >
            // uncommitted transcript > revision) AND
            // the typed reason. The shell mirrors the verdict + typed reason and
            // decides nothing.
            // -----------------------------------------------------------
            ClassifyLiveSessionAuthority {
                stored_transcript_diverged: bool,
                live_has_uncommitted_transcript: bool,
                stored_is_archived: bool,
            },

            // -----------------------------------------------------------
            // Recovery-source-projection region (KEYSTONE, folded from the
            // meerkat-session persistent.rs shell predicate
            // `runtime_backed_store_projection_can_recover_authority`). When
            // the runtime snapshot is absent, the session-store projection may
            // stand in as the authoritative read source iff it carries
            // canonical session metadata, build state, or a generated runtime
            // projection quarantine fact. The shell extracts the typed
            // observations and drives this input; THIS
            // machine — not a handwritten shell `||` reducer — owns the
            // recoverable verdict. The shell mirrors `recoverable` onto its load
            // fallback (recoverable -> the projection is authoritative; not
            // recoverable -> `None`). Fails closed.
            // -----------------------------------------------------------
            RecoverSessionFromStore {
                session_id: SessionId,
                has_metadata: bool,
                has_build_state: bool,
                runtime_projection_quarantined: bool,
            },

            // -----------------------------------------------------------
            // Runtime-checkpoint projection region. A runtime-loop teardown
            // can finish a committed checkpoint after archive has made the
            // session-document lifecycle terminal. THIS machine owns whether
            // the compatibility projection is still enabled; the shell only
            // realizes Project or the absorbing IgnoreArchived no-op.
            // -----------------------------------------------------------
            ResolveRuntimeCheckpointProjection { session_id: SessionId },

            // -----------------------------------------------------------
            // Lifecycle merge for two verified session documents. Transcript
            // authority and lifecycle terminality are independent facts:
            // selecting content from an Active document must never resurrect
            // an Archived peer. The shell observes each lifecycle terminal
            // mechanically and THIS machine owns the merge.
            // -----------------------------------------------------------
            ResolveSessionDocumentLifecycleMerge {
                session_id: SessionId,
                authority_archived: bool,
                candidate_archived: bool,
            },

            // -----------------------------------------------------------
            // Durable-tail classification. The shell mechanically encodes
            // the tail's structure (run-id cardinality, terminal stop shape,
            // dangling/orphan tool counts); THIS machine assigns meaning.
            // candidate_id binds the exact evidence (session, store-issued
            // authority, head digest, CAS token, observed run identity) so
            // a classification of one head can never authorize mutating a
            // later head. Tool-use IDs deliberately stay OUT of the machine:
            // the sealed list rides in the candidate payload.
            // -----------------------------------------------------------
            ClassifyDurableTail {
                session_id: SessionId,
                candidate_id: RecoveryCandidateId,
                relation: Enum<DurableHeadRelation>,
                run_id_cardinality: Enum<RunIdCardinality>,
                terminal_stop_reason: Enum<DurableTailStopReason>,
                dangling_tool_use_count: u64,
                orphan_tool_result_count: u64,
                messages_after_terminal: bool,
                run_cursor: Enum<DurableTailRunCursor>,
                cursor_inputs_open: bool,
            },

            // -----------------------------------------------------------
            // Apply-pending-tool-results region (folded from the
            // meerkat-session ephemeral.rs `agent.apply_pending_tool_results`
            // call site). Staging already consults generated authority for the
            // accepted COUNT (StageSessionToolResults); the APPLY of those
            // staged results into the live transcript was still a direct
            // mutation outside the turn machine. This input authorizes the
            // apply: the shell carries the consumed result count and drives the
            // transition; `agent.apply_pending_tool_results` becomes the effect
            // HANDLER driven by the emitted `applied_count`, not the decision
            // point.
            // -----------------------------------------------------------
            ApplyPendingToolResults {
                session_id: SessionId,
                result_count: u64,
            },

            // -----------------------------------------------------------
            // Transcript-edit region. The shell carries the typed
            // `TranscriptEditKind` directive (fork vs rewrite) and drives this
            // input BEFORE persisting; THIS machine authorizes the commit and
            // emits `TranscriptRewriteCommitted`. The persist paths
            // (`save_normalized_session` for fork,
            // `commit_prepared_whole_blob_rewrite_boundary` for rewrite) become
            // the effect HANDLER driven by the verdict, not the decision-maker.
            // -----------------------------------------------------------
            TranscriptEdit {
                session_id: SessionId,
                fork_or_rewrite_directive: Enum<TranscriptEditKind>,
            },

            // -----------------------------------------------------------
            // Lifecycle-terminal region (LUC-524 R004 fold). The recover
            // input adopts the canonical current archived-ness observation
            // (runtime mode: the Retire realization; store-only mode: the
            // durable document's typed lifecycle-terminal fact) into the
            // machine-owned registry; the archive input then decides the
            // disposition and the realization action vector from the
            // machine-owned terminal state plus three pure mode
            // observations. Neither carries a pre-decided verdict.
            // -----------------------------------------------------------
            RecoverSessionLifecycleTerminal {
                session_id: SessionId,
                terminal: Enum<SessionDocumentLifecycle>,
            },
            ReviveArchivedSessionDocument {
                session_id: SessionId,
            },
            ArchiveSessionDocument {
                session_id: SessionId,
                runtime_backed: bool,
                durable_document_present: bool,
                runtime_observation: Enum<SessionArchiveRuntimeObservation>,
            },

            // -----------------------------------------------------------
            // Operator-instruction region. The shell recovers a session
            // before every operation, in three steps: the owner, the target
            // generation and the entry-sequence high-water (which empties
            // both slot sets), then the recorded target from its durable
            // projection, then the slots in effect from the session's own
            // entry rows (a transcript fact). Every other input carries the
            // request and transcript facts only; none carries a pre-decided
            // verdict or a shell-computed comparison.
            // -----------------------------------------------------------
            RecoverSessionInstructionState {
                session_id: SessionId,
                owner: Enum<InstructionTargetOwner>,
                owner_mob: String,
                target_generation: u64,
                entry_sequence: u64,
            },
            RecoverSessionInstructionTarget {
                session_id: SessionId,
                revision: Map<String, u64>,
                effect: Map<String, Enum<InstructionEffect>>,
                digest: Map<String, String>,
                bytes: Map<String, u64>,
            },
            // `generation` is the target generation the session's last entry
            // row realized and `last_entry_sequence` that row's sequence.
            RecoverSessionInstructionEffective {
                session_id: SessionId,
                revision: Map<String, u64>,
                effect: Map<String, Enum<InstructionEffect>>,
                digest: Map<String, String>,
                bytes: Map<String, u64>,
                generation: u64,
                last_entry_sequence: u64,
            },
            // A mob delivers a member's whole snapshot at its generation.
            // `member_bound` is the session's binding fact: its metadata
            // names a mob member binding, which a mob stamps when it seats
            // the session as a member's.
            RecordInstructionTarget {
                session_id: SessionId,
                mob_id: String,
                generation: u64,
                revision: Map<String, u64>,
                effect: Map<String, Enum<InstructionEffect>>,
                digest: Map<String, String>,
                bytes: Map<String, u64>,
                member_bound: bool,
            },
            // The session's own host writes one slot; a revoke is an Absent
            // effect with an empty digest and no body bytes. `member_bound`
            // is the binding fact a record reads.
            SetSessionInstruction {
                session_id: SessionId,
                slot: String,
                revision: u64,
                effect: Enum<InstructionEffect>,
                digest: String,
                body_bytes: u64,
                member_bound: bool,
            },
            // An explicit attach or a host's standalone adoption. `mob_id`
            // names the mob of a mob owner and is empty otherwise;
            // `member_bound` is the binding fact a record reads.
            RebindInstructionOwner {
                session_id: SessionId,
                owner: Enum<InstructionTargetOwner>,
                mob_id: String,
                member_bound: bool,
            },
            // The owning mob releases a member's target (a retire, a
            // destroy), so another owner may bind it.
            ReleaseInstructionTarget {
                session_id: SessionId,
                mob_id: String,
            },
            // A turn start, after its start disposition is resolved and
            // before any input of the run is appended.
            ResolveRunStartInstructions {
                session_id: SessionId,
                run_start: Enum<InstructionRunStart>,
                lowering: Enum<InstructionLowering>,
            },
            // A compaction that folds the entry rows into one snapshot.
            AuthorizeInstructionFold {
                session_id: SessionId,
                at_run_start: bool,
                lowering: Enum<InstructionLowering>,
            },

            // -----------------------------------------------------------
            // Activation-body retirement region. The shell recovers a
            // session's instruction activation rows per key from its
            // transcript (how many rows, how many of them carry a retired
            // body, whether the newest row is the session's own) and then
            // asks which bodies to retire. Neither input carries a verdict.
            // -----------------------------------------------------------
            RecoverSessionActivationBodies {
                session_id: SessionId,
                rows: Map<String, u64>,
                retired: Map<String, u64>,
                head_origin: Map<String, Enum<ActivationHeadOrigin>>,
            },
            AuthorizeActivationBodyRetirement {
                session_id: SessionId,
            },

            // -----------------------------------------------------------
            // Product-guidance region. The shell recovers a session's
            // guidance state from its durable projection, and then tells
            // the machine one fact: what a build observed, that a run
            // start carries the text, that a compaction folded it away, or
            // what a fork's rows hold. No input carries a verdict.
            // -----------------------------------------------------------
            // `records`: how many guidance records the shell recovers; the
            // maps must hold exactly that many.
            RecoverSessionGuidance {
                session_id: SessionId,
                records: u64,
                version: Map<String, u64>,
                digest: Map<String, String>,
                rendering: Map<String, Option<String>>,
                status: Map<String, Enum<GuidanceStatus>>,
            },
            // A build of the session. `applicable`: this build matched the
            // guidance. `born_with`: the build creates the session and its
            // first prompt holds the text. `road`: what the build says of
            // the run-start road. `creates`: the build creates the session
            // (it did not exist before), whether or not its first prompt
            // holds the text.
            ObserveGuidanceAtBuild {
                session_id: SessionId,
                guidance: String,
                version: u64,
                digest: String,
                applicable: bool,
                born_with: bool,
                road: Enum<GuidanceBuildRoad>,
                creates: bool,
            },
            // The digest of the complete rendering in this run's new input,
            // or None if its shell could not resolve it. `road`: the run-start road
            // of the build whose agent starts the run.
            GiveGuidanceAtRunStart {
                session_id: SessionId,
                guidance: String,
                run_start: Enum<InstructionRunStart>,
                rendering: Option<String>,
                road: Enum<GuidanceBuildRoad>,
            },
            // A compaction folded away the block that carried the text.
            FoldGuidance {
                session_id: SessionId,
                guidance: String,
            },
            // A fork copied the session's guidance state with its rows.
            // `carried`: the fork's rows hold what gave the text (the first
            // prompt for a text given at birth, the typed block for a text
            // given at a run start).
            CarryGuidanceAtFork {
                session_id: SessionId,
                guidance: String,
                carried: bool,
            },
            // A host replaced a system prompt of the session.
            // `birth_prompt`: the replaced prompt is the one the session
            // was born with, which holds a text given at birth.
            ReplaceGuidancePrompt {
                session_id: SessionId,
                guidance: String,
                birth_prompt: bool,
            },
            // A run is about to start, before anything is resolved for its
            // input. `road`: the run-start road of the build whose agent
            // starts the run. A road that is not open closes a text that is
            // due to a session which existed before.
            CloseGuidanceAtRunStart {
                session_id: SessionId,
                guidance: String,
                run_start: Enum<InstructionRunStart>,
                road: Enum<GuidanceBuildRoad>,
            },
        }

        effect SessionDocumentEffect {
            RealtimeAssistantSnapshotMaterializationAuthorized {
                lane: Enum<RealtimeTranscriptLaneKind>,
            },
            SessionFirstTurnPhaseResolved {
                phase: Enum<SessionFirstTurnPhase>,
                was_pending: bool,
            },
            SessionFirstTurnOverridesResolved { allowed: bool },
            SessionInitialPromptStageResolved { decision: Enum<SessionInitialPromptStageDecision> },
            SessionToolResultsStageResolved { accepted_count: u64 },
            SessionConsumedInputsRestoreResolved {
                restore_first_turn_pending: bool,
                restore_initial_prompt: bool,
                restore_tool_results: bool,
            },
            SessionFirstTurnPhaseRecovered,

            // Realtime-transcript region effects. The action vector is the
            // machine's decision; the shell mirrors each flag onto its bulky
            // `SessionRealtimeTranscriptState` and decides nothing.
            RealtimeTranscriptEventResolved {
                observe_item: bool,
                observe_skipped: bool,
                write_user_segment: bool,
                append_assistant_segment: bool,
                replace_assistant_segment: bool,
                promote_lane: bool,
                mark_item_ready: bool,
                record_delta_id: bool,
                remove_completion: bool,
                record_completion: bool,
                discard_response: bool,
                discard_response_by_lane: bool,
                mark_response_ready: bool,
                materialize_ready_items: bool,
            },
            RealtimeMaterializeCandidateResolved {
                decision: Enum<RealtimeTranscriptMaterializeDecision>,
                consume_usage: bool,
            },
            RealtimeUserContentIdentityResolved {
                disposition: Enum<RealtimeUserContentIdentityDisposition>,
            },
            RealtimeUserContentBlobStageResolved {
                disposition: Enum<RealtimeUserContentBlobStageDisposition>,
            },
            RealtimeUserContentBlobRecoveryResolved {
                disposition: Enum<RealtimeUserContentBlobRecoveryDisposition>,
            },
            RealtimeUserContentBlobFinalizeResolved {
                disposition: Enum<RealtimeUserContentBlobFinalizeDisposition>,
            },
            RealtimeTranscriptSnapshotRestoreAuthorized,
            LiveInteractionTranscriptAdmitted {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
            },
            LiveProvisionalUserTranscriptStaged {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
            },
            LiveFinalUserTranscriptReconciled {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                reconciliation: Enum<LiveTranscriptReconciliation>,
            },
            LiveInteractionTranscriptCompleted {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
            },
            LiveAssistantPlaybackTargetAdmitted {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
            },
            LiveAssistantPlaybackTargetRecovered {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
            },
            LiveAssistantPlaybackFinalObserved {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                authoritative_assistant_chars: u64,
                authoritative_text_digest: String,
            },
            LiveAssistantPlaybackFinalRecovered {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                authoritative_assistant_chars: u64,
                authoritative_text_digest: String,
            },
            LiveAssistantPlaybackTerminalObserved {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                observation: Enum<LiveAssistantPlaybackTerminalObservation>,
                reported_prefix_chars: u64,
                reported_prefix_digest: String,
            },
            LiveAssistantPlaybackTerminalRecovered {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                observation: Enum<LiveAssistantPlaybackTerminalObservation>,
                reported_prefix_chars: u64,
                reported_prefix_digest: String,
            },
            LiveAssistantPlaybackTerminalResolved {
                session_id: SessionId,
                channel_id: String,
                interaction_id: String,
                response_id: String,
                item_id: String,
                content_index: u64,
                disposition: Enum<LiveAssistantPlaybackTerminalDisposition>,
                canonical_chars: Option<u64>,
                canonical_text_digest: Option<String>,
                biological_hearing_claimed: bool,
                continues_provider_group: bool,
                observed_snapshot_digest: Option<String>,
            },
            LiveContextCommittedRowClassified {
                session_id: SessionId,
                canonical_row_sequence: u64,
                row_kind: Enum<LiveContextCommittedRowKind>,
                provenance: Enum<LiveContextCommittedTextProvenance>,
                disposition: Enum<LiveContextCommittedRowDisposition>,
                content_digest: String,
                store_commit_authority: String,
            },

            // Durable-config region effects. Each is a fieldless authorization
            // marker: the admission verdict is the machine's decision (a
            // rejected request matches no transition and surfaces as `Err`).
            // The original typed `SessionMetadata` / `SessionBuildState` /
            // prompt value is carried through unchanged by the meerkat-core
            // shell wrapper — there is nothing for the machine to echo, so no
            // fact is dead-carried back across the seam.
            SessionMetadataPersistAuthorized,
            SessionBuildStatePersistAuthorized,
            SessionBuildStateRestoreAuthorized,

            // Pending-continuation region effects. The disposition is the
            // machine's decision; the shell mirrors it onto its run-pending /
            // start-turn-disposition path and decides nothing. The public
            // terminal witness is emitted alongside `NoPendingBoundary` so the
            // shell can surface the typed terminal without re-deriving it.
            PendingContinuationResolved { disposition: Enum<PendingContinuationDisposition> },
            PendingContinuationPublicTerminalResolved { terminal: Enum<PendingContinuationPublicTerminal> },

            // Resume-override-admission region effects. On accept the machine
            // emits the verdict alongside the effective LLM-binding selection
            // (provider source, self-hosted source, provider_overridden flag);
            // the shell mirrors the selection and decides nothing. On reject the
            // machine emits the typed rejection reason; the shell maps it to its
            // typed recovery error.
            SessionResumeOverridesAuthorized {
                provider_selection: Enum<ResumeProviderSelection>,
                self_hosted_selection: Enum<ResumeSelfHostedSelection>,
                provider_overridden: bool,
            },
            SessionResumeOverridesRejected { reason: Enum<ResumeOverrideRejection> },

            // Live-vs-durable session-document authority verdict. The shell
            // mirrors `authority`: LiveAuthoritative keeps the live document;
            // DurableAuthoritative supersedes it with the stored document and
            // carries the typed precedence `reason`. On LiveAuthoritative the
            // emitted `reason` is a placeholder the shell must ignore.
            LiveSessionAuthorityClassified {
                authority: Enum<LiveSessionAuthorityKind>,
                reason: Enum<LiveSessionAuthorityReason>,
            },

            // Recovery-source-projection verdict (KEYSTONE). The shell mirrors
            // `recoverable`: true -> the store projection is an authoritative
            // read source; false -> it is not (fall through to quarantine /
            // `None`). This is a total verdict over the two typed presence
            // observations, so it is emitted on both branches (never a
            // no-match) — a store-only session that legitimately carries no
            // metadata or build state resolves to `recoverable: false`
            // explicitly rather than silently failing to load.
            SessionStoreRecoverySourceResolved { recoverable: bool },

            // Runtime-checkpoint compatibility-projection disposition.
            // Archived is an absorbing no-op: no downstream SessionStore
            // projection writer may be invoked for retained runtime bytes.
            RuntimeCheckpointProjectionResolved {
                disposition: Enum<RuntimeCheckpointProjectionDisposition>,
            },

            // Lifecycle-merge verdict. The shell mirrors this exactly:
            // CarryArchived installs the absorbing terminal before write-back;
            // CarryAuthority leaves the selected authority's lifecycle
            // untouched. Total over the observation.
            SessionDocumentLifecycleMergeResolved {
                merge: Enum<SessionDocumentLifecycleMerge>,
            },

            // Durable-tail classification verdict. Total over the
            // observation, so it is emitted on every branch.
            DurableTailClassified {
                candidate_id: RecoveryCandidateId,
                class: Enum<DurableTailRecoveryClass>,
            },

            // Apply-pending-tool-results verdict. The shell mirrors
            // `applied_count` onto its `agent.apply_pending_tool_results` call:
            // it applies exactly the machine-authorized count. The verdict is
            // vacuous-accept (it mirrors the consumed count), matching the
            // staging-side `SessionToolResultsStageResolved` shape.
            SessionToolResultsApplied {
                session_id: SessionId,
                applied_count: u64,
            },

            // Transcript-edit commit verdict. The shell mirrors `success` onto
            // its persist path: it commits the fork/rewrite only after the
            // machine authorizes it. The typed `kind` echoes the authorized
            // directive so the shell routes to the correct persist handler
            // without re-deriving it.
            TranscriptRewriteCommitted {
                kind: Enum<TranscriptEditKind>,
                success: bool,
            },

            // Lifecycle-terminal region effects. The recover marker witnesses
            // the registry adoption; the archive verdict carries the
            // disposition plus the realization action vector. The shell
            // realizes the vector fail-closed and IN ORDER — durable document
            // commit first, runtime retire second — and decides nothing: a
            // realization failure surfaces as the archive operation's error
            // with durable truth still convergent (`Retired` implies the
            // document is Archived; the converse failure window is retryable).
            SessionLifecycleTerminalRecovered,
            SessionRevivalResolved,
            SessionArchiveResolved {
                disposition: Enum<SessionArchiveDisposition>,
                write_document: bool,
                retire_runtime: bool,
            },

            // Operator-instruction region effects. A recorded verdict names
            // the target generation; a refusal names its typed reason; a
            // release names whether the releasing mob owned the target (an
            // unowned target answers "already unowned"); an authorized entry
            // or fold names the entry sequence the shell mints, and a fold
            // the set it renders and the generation that set realizes. The
            // shell persists the machine's state after each and decides
            // nothing.
            SessionInstructionStateRecovered,
            InstructionTargetRecorded {
                generation: u64,
                outcome: Enum<InstructionWriteOutcome>,
            },
            InstructionTargetRefused {
                refusal: Enum<InstructionWriteRefusal>,
            },
            InstructionOwnerRebound {
                owner: Enum<InstructionTargetOwner>,
            },
            InstructionTargetReleased {
                was_owned: bool,
            },
            InstructionEntryAuthorized {
                entry_sequence: u64,
                generation: u64,
            },
            InstructionEntryNotNeeded,
            InstructionApplicationDeferred {
                reason: Enum<InstructionDeferReason>,
            },
            InstructionFoldAuthorized {
                entry_sequence: u64,
                source: Enum<InstructionFoldSource>,
                generation: u64,
            },

            // Activation-body retirement region effect. The recovery arm
            // emits `SessionInstructionStateRecovered`; this verdict names
            // nothing, and the shell reads how many rows of each key are
            // retired from the machine's state.
            ActivationBodyRetirementAuthorized,

            // Product-guidance region effects. Each names the verdict and
            // nothing else: the shell reads the version, the digest and the
            // status of each guidance from the machine's state.
            SessionGuidanceRecovered,
            GuidanceGiven,
            GuidanceKept,
            GuidanceDeferred,
            GuidanceUnavailable,
            GuidanceNotApplicable,
            GuidanceNotNeeded,
        }

        helper phase_allows_initial_turn_overrides(phase: Enum<SessionFirstTurnPhase>) -> bool {
            phase == SessionFirstTurnPhase::Pending
        }

        helper should_store_initial_prompt(
            phase: Enum<SessionFirstTurnPhase>,
            prompt_has_content: bool
        ) -> bool {
            phase == SessionFirstTurnPhase::Pending && prompt_has_content
        }

        // Realtime-transcript region classification helpers (ported verbatim
        // from the retired SessionRealtimeTranscriptAuthorityMachine).
        helper realtime_delta_is_duplicate(delta_id_present: bool, delta_id_seen: bool) -> bool {
            delta_id_present && delta_id_seen
        }

        helper realtime_lane_accepts(
            item_has_text: bool,
            current_lane: Enum<RealtimeTranscriptLaneKind>,
            requested_lane: Enum<RealtimeTranscriptLaneKind>
        ) -> bool {
            current_lane == requested_lane || item_has_text == false
        }

        helper realtime_should_mark_ready_after_write(
            response_completed: bool,
            text_after_write_present: bool
        ) -> bool {
            response_completed && text_after_write_present
        }

        // A failed response (#1883) is discarded whole, display and spoken
        // lanes alike, and records no completion: Failed takes the Discard
        // transition only. It is deliberately absent from the
        // removes-completion helper: that would enable the ToolUse
        // transition beside Discard, and a completion entry an earlier
        // playback snapshot recorded must outlive the failure, because the
        // row that snapshot materialized needs it when the state restores.
        helper realtime_stop_reason_discards(
            stop_reason: Enum<RealtimeTranscriptStopReasonKind>
        ) -> bool {
            stop_reason == RealtimeTranscriptStopReasonKind::Cancelled
                || stop_reason == RealtimeTranscriptStopReasonKind::Failed
        }

        helper realtime_stop_reason_removes_completion(
            stop_reason: Enum<RealtimeTranscriptStopReasonKind>
        ) -> bool {
            stop_reason == RealtimeTranscriptStopReasonKind::ToolUse
        }

        helper realtime_stop_reason_records_completion(
            stop_reason: Enum<RealtimeTranscriptStopReasonKind>
        ) -> bool {
            stop_reason == RealtimeTranscriptStopReasonKind::Other
        }

        // Pending-continuation classification helpers (ported verbatim from the
        // retired PendingContinuationAdmissionMachine). A `User` or `ToolResults`
        // tail is itself a runnable continuation boundary; staged tool results
        // are a boundary even when the tail is something else.
        helper tail_has_pending_boundary(session_tail: Enum<ObservedSessionTailKind>) -> bool {
            session_tail == ObservedSessionTailKind::User
                || session_tail == ObservedSessionTailKind::ToolResults
        }

        helper has_effective_pending_boundary(
            session_tail: Enum<ObservedSessionTailKind>,
            staged_tool_result_count: u64
        ) -> bool {
            tail_has_pending_boundary(session_tail) || staged_tool_result_count > 0
        }

        // Resume-override-admission classification helpers (folded from the
        // handwritten session_recovery.rs shell). Each reject condition is the
        // verbatim port of the corresponding shell `if` guard; the LLM-binding
        // selection helpers port `resolve_resume_llm_binding`.
        helper resume_reject_provider_requires_model(
            provider_override_present: bool,
            model_override_present: bool
        ) -> bool {
            provider_override_present && model_override_present == false
        }

        helper resume_reject_build_only_after_first_turn(
            has_build_only_overrides: bool,
            first_turn_phase: Enum<SessionFirstTurnPhase>
        ) -> bool {
            has_build_only_overrides
                && phase_allows_initial_turn_overrides(first_turn_phase) == false
        }

        // A resume request is admissible iff neither reject condition fires.
        // Used as the guard prefix for every accept branch. The illegal
        // "clear + set" provider_params/auth_binding fourth state is no longer
        // representable at the shell seam (it carries a single
        // `Option<TurnMetadataOverride<T>>`), so the machine no longer observes
        // or rejects it.
        helper resume_overrides_admissible(
            provider_override_present: bool,
            model_override_present: bool,
            has_build_only_overrides: bool,
            first_turn_phase: Enum<SessionFirstTurnPhase>
        ) -> bool {
            resume_reject_provider_requires_model(
                provider_override_present,
                model_override_present
            ) == false
            && resume_reject_build_only_after_first_turn(
                has_build_only_overrides,
                first_turn_phase
            ) == false
        }

        // Provider selection (port of resolve_resume_llm_binding): a model
        // change without an explicit provider override recomputes the provider
        // from the new model; an explicit provider override is used directly;
        // otherwise the stored provider is retained.
        helper resume_provider_recompute_from_model(
            model_override_present: bool,
            provider_override_present: bool
        ) -> bool {
            model_override_present && provider_override_present == false
        }

        // Recovery-source-projection predicate (port of the retired shell
        // `runtime_backed_store_projection_can_recover_authority`): a persisted
        // store projection is a valid authoritative read source iff it carries
        // canonical session metadata, build state, OR a generated runtime
        // projection quarantine fact.
        helper store_projection_can_recover_authority(
            has_metadata: bool,
            has_build_state: bool,
            runtime_projection_quarantined: bool
        ) -> bool {
            has_metadata || has_build_state || runtime_projection_quarantined
        }

        // Lifecycle-terminal realization helper. RuntimeStore is the singular
        // lifecycle authority for runtime-backed sessions, so archiving a
        // durable body must establish an absorbing runtime terminal even when
        // no prior lifecycle row or live registration exists. A pre-existing
        // quiescent terminal is already converged and must not be rewritten.
        helper archive_should_retire_runtime(
            runtime_backed: bool,
            durable_document_present: bool,
            runtime_observation: Enum<SessionArchiveRuntimeObservation>
        ) -> bool {
            runtime_backed
                && runtime_observation
                    != SessionArchiveRuntimeObservation::QuiescentTerminal
                && (durable_document_present
                    || runtime_observation
                        == SessionArchiveRuntimeObservation::RetirementRequired)
        }

        // Operator-instruction region helpers.
        //
        // One slot set (a recorded target, the slots in effect or a mob
        // snapshot) is well formed when its four maps name the same slots,
        // every revision is at least 1, and a slot carries a digest exactly
        // while it is Active (an Absent slot has no body bytes either).
        helper instruction_slot_maps_consistent(
            revision: Map<String, u64>,
            effect: Map<String, Enum<InstructionEffect>>,
            digest: Map<String, String>,
            bytes: Map<String, u64>
        ) -> bool {
            revision.keys() == effect.keys()
                && revision.keys() == digest.keys()
                && revision.keys() == bytes.keys()
                && for_all(slot in revision.keys(),
                    revision.get_cloned(slot).get("value") >= 1
                    && ((effect.get_cloned(slot).get("value") == InstructionEffect::Active
                            && digest.get_cloned(slot).get("value") != "")
                        || (effect.get_cloned(slot).get("value") == InstructionEffect::Absent
                            && digest.get_cloned(slot).get("value") == ""
                            && bytes.get_cloned(slot).get("value") == 0)))
        }

        // A slot set within the slot limit.
        helper instruction_slot_count_within_limit(revision: Map<String, u64>) -> bool {
            revision.len() <= 64
        }

        helper instruction_slot_set_empty(revision: Map<String, u64>) -> bool {
            revision.len() == 0
        }

        // The recorded target differs from what is in effect: an Active
        // target slot not in effect at its revision and digest, an Absent
        // target slot still in effect, or a slot in effect the target no
        // longer names. One coalesced entry carries every such change.
        helper instruction_change_pending(
            target_revision: Map<String, u64>,
            target_effect: Map<String, Enum<InstructionEffect>>,
            target_digest: Map<String, String>,
            effective_revision: Map<String, u64>,
            effective_effect: Map<String, Enum<InstructionEffect>>,
            effective_digest: Map<String, String>
        ) -> bool {
            exists(slot in target_revision.keys(),
                (target_effect.get_cloned(slot).get("value") == InstructionEffect::Active
                    && (effective_effect.contains_key(slot) == false
                        || effective_effect.get_cloned(slot).get("value")
                            != InstructionEffect::Active
                        || effective_revision.get_cloned(slot).get("value")
                            != target_revision.get_cloned(slot).get("value")
                        || effective_digest.get_cloned(slot).get("value")
                            != target_digest.get_cloned(slot).get("value")))
                || (target_effect.get_cloned(slot).get("value") == InstructionEffect::Absent
                    && effective_effect.contains_key(slot)
                    && effective_effect.get_cloned(slot).get("value")
                        == InstructionEffect::Active))
            || exists(slot in effective_effect.keys(),
                effective_effect.get_cloned(slot).get("value") == InstructionEffect::Active
                && target_revision.contains_key(slot) == false)
        }

        // A run start may append an entry on this lowering: every model
        // whose wire carries an entry takes one. A model that lowers System
        // rows mid-conversation is asked with the entry where it stands; a
        // leading-prefix-only model is asked with the session's own entries
        // placed inside the leading System prefix, whatever the transcript
        // holds, so its entry is appended at the transcript tail like any
        // other. Only a wire that carries no entry takes none.
        helper instruction_entry_lowers(lowering: Enum<InstructionLowering>) -> bool {
            lowering != InstructionLowering::Unavailable
        }

        // Activation-body retirement region helper. One session's recovered
        // projection is consistent when its three maps name the same keys,
        // every key has a row, a key never has more retired rows than rows,
        // and a key whose newest row is the session's own keeps that row's
        // body.
        helper activation_body_maps_consistent(
            rows: Map<String, u64>,
            retired: Map<String, u64>,
            head_origin: Map<String, Enum<ActivationHeadOrigin>>
        ) -> bool {
            rows.keys() == retired.keys()
                && rows.keys() == head_origin.keys()
                && for_all(activation_key in rows.keys(),
                    rows.get_cloned(activation_key).get("value") >= 1
                    && retired.get_cloned(activation_key).get("value")
                        <= rows.get_cloned(activation_key).get("value")
                    && (head_origin.get_cloned(activation_key).get("value")
                            != ActivationHeadOrigin::Own
                        || retired.get_cloned(activation_key).get("value")
                            < rows.get_cloned(activation_key).get("value")))
        }

        // Product-guidance region helpers.
        //
        // One session's recovered guidance state is consistent when its
        // maps name the same guidance, every version is at least 1, each
        // source digest is set and only a run-start receipt names a rendering.
        helper guidance_maps_consistent(
            version: Map<String, u64>,
            digest: Map<String, String>,
            rendering: Map<String, Option<String>>,
            status: Map<String, Enum<GuidanceStatus>>
        ) -> bool {
            version.keys() == digest.keys()
                && version.keys() == rendering.keys()
                && version.keys() == status.keys()
                && for_all(guidance in version.keys(),
                    version.get_cloned(guidance).get("value") >= 1
                    && digest.get_cloned(guidance).get("value") != ""
                    && (rendering.get_cloned(guidance).get("value") == None
                        || (status.get_cloned(guidance).get("value") == GuidanceStatus::GivenAtRunStart
                            && rendering.get_cloned(guidance).get("value") != Some(""))))
        }

        // The session was given the text: in its first prompt, or at a
        // fresh run start.
        helper guidance_status_given(status: Enum<GuidanceStatus>) -> bool {
            status == GuidanceStatus::GivenAtBirth
                || status == GuidanceStatus::GivenAtRunStart
        }

        // The text is due to a session that existed before: a road that is
        // not open closes it. A text awaiting the first run of a session
        // created under the guidance is not of this kind.
        helper guidance_status_closable(status: Enum<GuidanceStatus>) -> bool {
            status == GuidanceStatus::DeferredAwaitingRunStart
                || status == GuidanceStatus::DeferredFolded
        }

        // A fresh run start on this road gives a text in this status: the
        // first run of a session created under the guidance on every road,
        // and a text due to a session that existed before on an open road
        // only.
        helper guidance_due_on_road(
            status: Enum<GuidanceStatus>,
            road: Enum<GuidanceBuildRoad>
        ) -> bool {
            status == GuidanceStatus::DeferredAwaitingFirstRun
                || (road == GuidanceBuildRoad::Open
                    && (status == GuidanceStatus::DeferredAwaitingRunStart
                        || status == GuidanceStatus::DeferredFolded))
        }

        disposition SessionFirstTurnPhaseResolved => local seam NoOwnerRealization,
        disposition SessionFirstTurnOverridesResolved => local seam NoOwnerRealization,
        disposition SessionInitialPromptStageResolved => local seam NoOwnerRealization,
        disposition SessionToolResultsStageResolved => local seam NoOwnerRealization,
        disposition SessionConsumedInputsRestoreResolved => local seam NoOwnerRealization,
        disposition SessionFirstTurnPhaseRecovered => local seam NoOwnerRealization,
        disposition RealtimeTranscriptEventResolved => local seam NoOwnerRealization,
        disposition RealtimeAssistantSnapshotMaterializationAuthorized => local seam NoOwnerRealization,
        disposition RealtimeMaterializeCandidateResolved => local seam NoOwnerRealization,
        disposition RealtimeUserContentIdentityResolved => local seam NoOwnerRealization,
        disposition RealtimeUserContentBlobStageResolved => local seam NoOwnerRealization,
        disposition RealtimeUserContentBlobRecoveryResolved => local seam NoOwnerRealization,
        disposition RealtimeUserContentBlobFinalizeResolved => local seam NoOwnerRealization,
        disposition RealtimeTranscriptSnapshotRestoreAuthorized => local seam NoOwnerRealization,
        disposition LiveInteractionTranscriptAdmitted => local seam OwnerRealizationOnly,
        disposition LiveProvisionalUserTranscriptStaged => local seam OwnerRealizationOnly,
        disposition LiveFinalUserTranscriptReconciled => local seam OwnerRealizationOnly,
        disposition LiveInteractionTranscriptCompleted => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackTargetAdmitted => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackTargetRecovered => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackFinalObserved => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackFinalRecovered => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackTerminalObserved => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackTerminalRecovered => local seam OwnerRealizationOnly,
        disposition LiveAssistantPlaybackTerminalResolved => local seam OwnerRealizationOnly,
        disposition LiveContextCommittedRowClassified => local seam OwnerRealizationOnly,
        disposition SessionMetadataPersistAuthorized => local seam NoOwnerRealization,
        disposition SessionBuildStatePersistAuthorized => local seam NoOwnerRealization,
        disposition SessionBuildStateRestoreAuthorized => local seam NoOwnerRealization,
        disposition PendingContinuationResolved => local seam NoOwnerRealization,
        disposition PendingContinuationPublicTerminalResolved => local seam NoOwnerRealization,
        disposition SessionResumeOverridesAuthorized => local seam NoOwnerRealization,
        disposition SessionResumeOverridesRejected => local seam NoOwnerRealization,
        disposition LiveSessionAuthorityClassified => local seam NoOwnerRealization,
        disposition SessionStoreRecoverySourceResolved => local seam NoOwnerRealization,
        disposition RuntimeCheckpointProjectionResolved => local seam NoOwnerRealization,
        disposition SessionDocumentLifecycleMergeResolved => local seam NoOwnerRealization,
        disposition DurableTailClassified => local seam NoOwnerRealization,
        disposition SessionToolResultsApplied => local seam NoOwnerRealization,
        disposition TranscriptRewriteCommitted => local seam NoOwnerRealization,
        disposition SessionLifecycleTerminalRecovered => local seam NoOwnerRealization,
        disposition SessionRevivalResolved => local seam NoOwnerRealization,
        disposition SessionArchiveResolved => local seam NoOwnerRealization,
        disposition SessionInstructionStateRecovered => local seam NoOwnerRealization,
        disposition InstructionTargetRecorded => local seam NoOwnerRealization,
        disposition InstructionTargetRefused => local seam NoOwnerRealization,
        disposition InstructionOwnerRebound => local seam NoOwnerRealization,
        disposition InstructionTargetReleased => local seam NoOwnerRealization,
        disposition InstructionEntryAuthorized => local seam NoOwnerRealization,
        disposition InstructionEntryNotNeeded => local seam NoOwnerRealization,
        disposition InstructionApplicationDeferred => local seam NoOwnerRealization,
        disposition InstructionFoldAuthorized => local seam NoOwnerRealization,
        disposition ActivationBodyRetirementAuthorized => local seam NoOwnerRealization,
        disposition SessionGuidanceRecovered => local seam NoOwnerRealization,
        disposition GuidanceGiven => local seam NoOwnerRealization,
        disposition GuidanceKept => local seam NoOwnerRealization,
        disposition GuidanceDeferred => local seam NoOwnerRealization,
        disposition GuidanceUnavailable => local seam NoOwnerRealization,
        disposition GuidanceNotApplicable => local seam NoOwnerRealization,
        disposition GuidanceNotNeeded => local seam NoOwnerRealization,

        invariant live_interaction_transcript_binding_is_complete {
            self.session_live_channel_id.keys() == self.session_live_interaction_id.keys()
            && self.session_live_channel_id.keys()
                == self.session_live_transcript_reconciliation.keys()
            && self.session_live_channel_id.keys()
                == self.session_live_provisional_transcript_present.keys()
        }

        invariant committed_live_transcript_had_provisional_admission {
            for_all(session_id in self.session_live_transcript_reconciliation.keys(),
                self.session_live_transcript_reconciliation.get_copied(session_id)
                    != Some(LiveTranscriptReconciliation::Committed)
                || self.session_live_provisional_transcript_present.get_copied(session_id)
                    == Some(true))
        }

        invariant live_assistant_playback_target_is_complete_and_interaction_bound {
            self.session_live_assistant_playback_response_id.keys()
                == self.session_live_assistant_playback_item_id.keys()
            && self.session_live_assistant_playback_response_id.keys()
                == self.session_live_assistant_playback_content_index.keys()
            && self.session_live_assistant_final_chars.keys()
                == self.session_live_assistant_final_digest.keys()
            && self.session_live_assistant_terminal_observation.keys()
                == self.session_live_assistant_terminal_prefix_chars.keys()
            && self.session_live_assistant_terminal_observation.keys()
                == self.session_live_assistant_terminal_prefix_digest.keys()
            && for_all(session_id in self.session_live_assistant_final_digest.keys(),
                self.session_live_assistant_playback_response_id.contains_key(session_id))
            && for_all(session_id in self.session_live_assistant_terminal_observation.keys(),
                self.session_live_assistant_playback_response_id.contains_key(session_id))
            && for_all(session_id in self.session_live_assistant_playback_response_id.keys(),
                self.session_live_channel_id.contains_key(session_id)
                && self.session_live_interaction_id.contains_key(session_id))
        }

        // Operator-instruction region invariants. A session's facts are
        // recovered together and never removed one by one, and each of its
        // slot sets (the target, the slots in effect) is well formed.
        invariant instruction_state_maps_lockstep {
            self.session_instruction_owner.keys()
                == self.session_instruction_owner_mob.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_target_generation.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_target_revision.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_target_effect.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_target_digest.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_target_bytes.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_effective_revision.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_effective_effect.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_effective_digest.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_effective_bytes.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_effective_generation.keys()
            && self.session_instruction_owner.keys()
                == self.session_instruction_entry_sequence.keys()
            && for_all(session_id in self.session_instruction_owner.keys(),
                instruction_slot_maps_consistent(
                    self.session_instruction_target_revision.get_cloned(session_id).get("value"),
                    self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                    self.session_instruction_target_digest.get_cloned(session_id).get("value"),
                    self.session_instruction_target_bytes.get_cloned(session_id).get("value"))
                && instruction_slot_maps_consistent(
                    self.session_instruction_effective_revision.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_effect.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_digest.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_bytes.get_cloned(session_id).get("value")))
        }

        // A recorded target always has an owner: only a session write, a mob
        // record or a rebind fills a target, and each names its owner; a
        // release empties it.
        invariant instruction_owner_present_with_target {
            for_all(session_id in self.session_instruction_owner.keys(),
                self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Unowned
                || (self.session_instruction_target_generation.get_cloned(session_id).get("value") == 0
                    && instruction_slot_set_empty(
                        self.session_instruction_target_revision.get_cloned(session_id).get("value"))))
        }

        invariant instruction_slot_count_bounded {
            for_all(session_id in self.session_instruction_target_revision.keys(),
                instruction_slot_count_within_limit(
                    self.session_instruction_target_revision.get_cloned(session_id).get("value")))
        }

        // The Active bodies of the target and of the slots in effect stay
        // within the active budget.
        invariant instruction_active_bytes_bounded {
            for_all(session_id in self.session_instruction_target_effect.keys(),
                1048576
                    >= session_document_instruction_active_bytes(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_bytes.get_cloned(session_id).get("value"))
                && 1048576
                    >= session_document_instruction_active_bytes(
                        self.session_instruction_effective_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_effective_bytes.get_cloned(session_id).get("value")))
        }

        // An Active effective slot was put there by an entry, so the
        // entry-sequence high-water is at least one.
        invariant instruction_entry_sequence_covers_effective {
            for_all(session_id in self.session_instruction_effective_effect.keys(),
                self.session_instruction_entry_sequence.get_cloned(session_id).get("value") >= 1
                || for_all(slot in self.session_instruction_effective_effect.get_cloned(session_id).get("value").keys(),
                    self.session_instruction_effective_effect.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value") != InstructionEffect::Active))
        }

        // A mob owner names its mob, and no other owner names one.
        invariant instruction_mob_owner_names_its_mob {
            for_all(session_id in self.session_instruction_owner.keys(),
                (self.session_instruction_owner.get_cloned(session_id).get("value")
                        == InstructionTargetOwner::Mob
                    && self.session_instruction_owner_mob.get_cloned(session_id).get("value") != "")
                || (self.session_instruction_owner.get_cloned(session_id).get("value")
                        != InstructionTargetOwner::Mob
                    && self.session_instruction_owner_mob.get_cloned(session_id).get("value") == ""))
        }

        // Activation-body retirement region invariants, each written out
        // here rather than through the recovery guard's helper, so a defect
        // in the helper cannot hide behind it. A session's three activation
        // maps are recovered together and name the same keys, each with at
        // least one row.
        invariant activation_body_maps_lockstep {
            self.session_activation_rows.keys() == self.session_activation_retired.keys()
            && self.session_activation_rows.keys() == self.session_activation_head_origin.keys()
            && for_all(session_id in self.session_activation_rows.keys(),
                self.session_activation_rows.get_cloned(session_id).get("value").keys()
                    == self.session_activation_retired.get_cloned(session_id).get("value").keys()
                && self.session_activation_rows.get_cloned(session_id).get("value").keys()
                    == self.session_activation_head_origin.get_cloned(session_id).get("value").keys()
                && for_all(activation_key in self.session_activation_rows.get_cloned(session_id).get("value").keys(),
                    self.session_activation_rows.get_cloned(session_id).get("value")
                        .get_cloned(activation_key).get("value") >= 1))
        }

        // A key's retired rows are never more than its rows, and never its
        // newest row while that row is the session's own: the session's
        // effective activation of a key keeps its body.
        invariant activation_effective_body_live {
            for_all(session_id in self.session_activation_rows.keys(),
                self.session_activation_retired.contains_key(session_id)
                && self.session_activation_head_origin.contains_key(session_id)
                && for_all(activation_key in self.session_activation_rows.get_cloned(session_id).get("value").keys(),
                    self.session_activation_retired.get_cloned(session_id).get("value")
                        .contains_key(activation_key)
                    && self.session_activation_head_origin.get_cloned(session_id).get("value")
                        .contains_key(activation_key)
                    && self.session_activation_retired.get_cloned(session_id).get("value")
                            .get_cloned(activation_key).get("value")
                        <= self.session_activation_rows.get_cloned(session_id).get("value")
                            .get_cloned(activation_key).get("value")
                    && (self.session_activation_head_origin.get_cloned(session_id).get("value")
                            .get_cloned(activation_key).get("value")
                            != ActivationHeadOrigin::Own
                        || self.session_activation_retired.get_cloned(session_id).get("value")
                                .get_cloned(activation_key).get("value")
                            < self.session_activation_rows.get_cloned(session_id).get("value")
                                .get_cloned(activation_key).get("value"))))
        }

        // Product-guidance region invariant, written out here rather than
        // through the recovery guard's helper. A session's guidance
        // maps are recovered and written together and name the same
        // guidance, each with a version of at least 1 and a digest.
        invariant guidance_state_maps_lockstep {
            self.session_guidance_version.keys() == self.session_guidance_digest.keys()
            && self.session_guidance_version.keys() == self.session_guidance_rendering.keys()
            && self.session_guidance_version.keys() == self.session_guidance_status.keys()
            && for_all(session_id in self.session_guidance_version.keys(),
                self.session_guidance_version.get_cloned(session_id).get("value").keys()
                    == self.session_guidance_digest.get_cloned(session_id).get("value").keys()
                && self.session_guidance_version.get_cloned(session_id).get("value").keys()
                    == self.session_guidance_status.get_cloned(session_id).get("value").keys()
                && self.session_guidance_version.get_cloned(session_id).get("value").keys()
                    == self.session_guidance_rendering.get_cloned(session_id).get("value").keys()
                && for_all(guidance in self.session_guidance_version.get_cloned(session_id).get("value").keys(),
                    self.session_guidance_version.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") >= 1
                    && self.session_guidance_digest.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") != ""
                    && (self.session_guidance_rendering.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value") == None
                        || (self.session_guidance_status.get_cloned(session_id).get("value")
                                .get_cloned(guidance).get("value") == GuidanceStatus::GivenAtRunStart
                            && self.session_guidance_rendering.get_cloned(session_id).get("value")
                                .get_cloned(guidance).get("value") != Some("")))))
        }

        // ---------------------------------------------------------------
        // MarkSessionInitialTurnPending
        //
        // Old legality (MarkInitialTurnPending): Inactive|Pending -> Pending
        // emit was_pending=false; Consumed stays Consumed emit was_pending=false.
        // ---------------------------------------------------------------
        transition MarkSessionInitialTurnPendingInactiveOrPending {
            on input MarkSessionInitialTurnPending { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (self.session_first_turn_phase.get_cloned(session_id).get("value")
                        == SessionFirstTurnPhase::Inactive
                    || self.session_first_turn_phase.get_cloned(session_id).get("value")
                        == SessionFirstTurnPhase::Pending)
            }
            update {
                self.session_first_turn_phase.insert(session_id, SessionFirstTurnPhase::Pending);
            }
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Pending,
                was_pending: false
            }
        }

        transition MarkSessionInitialTurnPendingConsumed {
            on input MarkSessionInitialTurnPending { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Consumed
            }
            update {}
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Consumed,
                was_pending: false
            }
        }

        // ---------------------------------------------------------------
        // StartSessionInitialTurn
        //
        // Old legality (StartInitialTurn): Pending -> Consumed emit
        // was_pending=true (load-bearing for rollback); Inactive stays
        // Inactive emit was_pending=false; Consumed stays Consumed emit
        // was_pending=false. `Consumed` is the absorbing phase.
        // ---------------------------------------------------------------
        transition StartSessionInitialTurnPending {
            on input StartSessionInitialTurn { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Pending
            }
            update {
                self.session_first_turn_phase.insert(session_id, SessionFirstTurnPhase::Consumed);
            }
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Consumed,
                was_pending: true
            }
        }

        transition StartSessionInitialTurnInactive {
            on input StartSessionInitialTurn { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Inactive
            }
            update {}
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Inactive,
                was_pending: false
            }
        }

        transition StartSessionInitialTurnConsumed {
            on input StartSessionInitialTurn { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Consumed
            }
            update {}
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Consumed,
                was_pending: false
            }
        }

        // ---------------------------------------------------------------
        // ResolveSessionFirstTurnOverridesAllowed
        //
        // Old legality (AllowsInitialTurnOverrides): allowed == (phase == Pending).
        // ---------------------------------------------------------------
        transition ResolveSessionFirstTurnOverridesAllowed {
            on input ResolveSessionFirstTurnOverridesAllowed { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && phase_allows_initial_turn_overrides(
                    self.session_first_turn_phase.get_cloned(session_id).get("value")
                )
            }
            update {}
            to Ready
            emit SessionFirstTurnOverridesResolved { allowed: true }
        }

        transition ResolveSessionFirstTurnOverridesDenied {
            on input ResolveSessionFirstTurnOverridesAllowed { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && phase_allows_initial_turn_overrides(
                    self.session_first_turn_phase.get_cloned(session_id).get("value")
                ) == false
            }
            update {}
            to Ready
            emit SessionFirstTurnOverridesResolved { allowed: false }
        }

        // ---------------------------------------------------------------
        // StageSessionInitialPrompt
        //
        // Old legality (ResolveInitialPromptStage): Store iff phase == Pending
        // && prompt_has_content; else Clear. The machine also tracks
        // presence in its own state for recovery legality.
        // ---------------------------------------------------------------
        transition StageSessionInitialPromptStore {
            on input StageSessionInitialPrompt { session_id, prompt_has_content }
            guard {
                self.lifecycle_phase == Phase::Ready
                && should_store_initial_prompt(
                    self.session_first_turn_phase.get_cloned(session_id).get("value"),
                    prompt_has_content
                )
            }
            update {
                self.session_pending_initial_prompt_present.insert(session_id, true);
            }
            to Ready
            emit SessionInitialPromptStageResolved {
                decision: SessionInitialPromptStageDecision::Store
            }
        }

        transition StageSessionInitialPromptClear {
            on input StageSessionInitialPrompt { session_id, prompt_has_content }
            guard {
                self.lifecycle_phase == Phase::Ready
                && should_store_initial_prompt(
                    self.session_first_turn_phase.get_cloned(session_id).get("value"),
                    prompt_has_content
                ) == false
            }
            update {
                self.session_pending_initial_prompt_present.insert(session_id, false);
            }
            to Ready
            emit SessionInitialPromptStageResolved {
                decision: SessionInitialPromptStageDecision::Clear
            }
        }

        // ---------------------------------------------------------------
        // StageSessionToolResults
        //
        // Old legality (ResolveToolResultsStage): vacuously accepts in every
        // phase, emitting accepted_count == result_count. The machine tracks
        // the count in its own state for recovery legality.
        // ---------------------------------------------------------------
        transition StageSessionToolResults {
            on input StageSessionToolResults { session_id, result_count }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (self.session_first_turn_phase.get_cloned(session_id).get("value")
                        == SessionFirstTurnPhase::Inactive
                    || self.session_first_turn_phase.get_cloned(session_id).get("value")
                        == SessionFirstTurnPhase::Pending
                    || self.session_first_turn_phase.get_cloned(session_id).get("value")
                        == SessionFirstTurnPhase::Consumed)
            }
            update {
                self.session_pending_tool_results_count.insert(session_id, result_count);
            }
            to Ready
            emit SessionToolResultsStageResolved { accepted_count: result_count }
        }

        // ---------------------------------------------------------------
        // ConsumeSessionDeferredInputs
        //
        // Old legality: consuming a started turn is `StartInitialTurn`
        // (Pending -> Consumed emit was_pending=true) followed by clearing
        // the bulky payload mirrors. The shell takes the actual payloads;
        // the machine clears its presence/count mirrors and absorbs the
        // first-turn phase.
        // ---------------------------------------------------------------
        transition ConsumeSessionDeferredInputsPending {
            on input ConsumeSessionDeferredInputs { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Pending
            }
            update {
                self.session_first_turn_phase.insert(session_id, SessionFirstTurnPhase::Consumed);
                self.session_pending_initial_prompt_present.insert(session_id, false);
                self.session_pending_tool_results_count.insert(session_id, 0);
            }
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Consumed,
                was_pending: true
            }
        }

        transition ConsumeSessionDeferredInputsInactive {
            on input ConsumeSessionDeferredInputs { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Inactive
            }
            update {
                self.session_pending_initial_prompt_present.insert(session_id, false);
                self.session_pending_tool_results_count.insert(session_id, 0);
            }
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Inactive,
                was_pending: false
            }
        }

        transition ConsumeSessionDeferredInputsConsumed {
            on input ConsumeSessionDeferredInputs { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_first_turn_phase.get_cloned(session_id).get("value")
                    == SessionFirstTurnPhase::Consumed
            }
            update {
                self.session_pending_initial_prompt_present.insert(session_id, false);
                self.session_pending_tool_results_count.insert(session_id, 0);
            }
            to Ready
            emit SessionFirstTurnPhaseResolved {
                phase: SessionFirstTurnPhase::Consumed,
                was_pending: false
            }
        }

        // ---------------------------------------------------------------
        // RestoreSessionConsumedInputs
        //
        // Old legality (ResolveConsumedInputsRestore): vacuously authorizes,
        // emitting restore_initial_prompt == pending_initial_prompt_present
        // and restore_tool_results == (pending_tool_result_message_count > 0).
        // On a Consumed session that is being rolled back to Pending, restore
        // the machine-owned phase + presence/count mirrors.
        // ---------------------------------------------------------------
        transition RestoreSessionConsumedInputs {
            on input RestoreSessionConsumedInputs {
                session_id,
                restore_first_turn_pending,
                pending_initial_prompt_present,
                pending_tool_result_message_count
            }
            guard { self.lifecycle_phase == Phase::Ready && restore_first_turn_pending }
            update {
                self.session_first_turn_phase.insert(session_id, SessionFirstTurnPhase::Pending);
                self.session_pending_initial_prompt_present
                    .insert(session_id, pending_initial_prompt_present);
                self.session_pending_tool_results_count
                    .insert(session_id, pending_tool_result_message_count);
            }
            to Ready
            emit SessionConsumedInputsRestoreResolved {
                restore_first_turn_pending: restore_first_turn_pending,
                restore_initial_prompt: pending_initial_prompt_present,
                restore_tool_results: pending_tool_result_message_count > 0
            }
        }

        transition RestoreSessionConsumedInputsNoPhaseRollback {
            on input RestoreSessionConsumedInputs {
                session_id,
                restore_first_turn_pending,
                pending_initial_prompt_present,
                pending_tool_result_message_count
            }
            guard { self.lifecycle_phase == Phase::Ready && restore_first_turn_pending == false }
            update {
                self.session_pending_initial_prompt_present
                    .insert(session_id, pending_initial_prompt_present);
                self.session_pending_tool_results_count
                    .insert(session_id, pending_tool_result_message_count);
            }
            to Ready
            emit SessionConsumedInputsRestoreResolved {
                restore_first_turn_pending: restore_first_turn_pending,
                restore_initial_prompt: pending_initial_prompt_present,
                restore_tool_results: pending_tool_result_message_count > 0
            }
        }

        // ---------------------------------------------------------------
        // RecoverSessionFirstTurnPhase
        //
        // Old legality (RestoreDeferredTurnState): authorize a durable
        // snapshot restore for any first-turn phase, then adopt the restored
        // phase + presence/count into the machine-owned registry.
        // ---------------------------------------------------------------
        transition RecoverSessionFirstTurnPhase {
            on input RecoverSessionFirstTurnPhase {
                session_id,
                phase,
                pending_initial_prompt_present,
                pending_tool_result_message_count
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (phase == SessionFirstTurnPhase::Inactive
                    || phase == SessionFirstTurnPhase::Pending
                    || phase == SessionFirstTurnPhase::Consumed)
            }
            update {
                self.session_first_turn_phase.insert(session_id, phase);
                self.session_pending_initial_prompt_present
                    .insert(session_id, pending_initial_prompt_present);
                self.session_pending_tool_results_count
                    .insert(session_id, pending_tool_result_message_count);
            }
            to Ready
            emit SessionFirstTurnPhaseRecovered
        }

        // ===============================================================
        // Realtime-transcript region (folded from the retired
        // SessionRealtimeTranscriptAuthorityMachine). Each transition is a
        // verbatim port: it reads only the typed RAW observations carried on
        // the input and resolves the action vector / materialize verdict.
        // The shell mirrors the emitted decision onto its bulky
        // `SessionRealtimeTranscriptState` and decides nothing.
        // ===============================================================

        transition ResolveRealtimeItemObservedDiscardedAssistant {
            on input ResolveRealtimeItemObserved { role, response_discarded }
            guard {
                self.lifecycle_phase == Phase::Ready
                && role == RealtimeTranscriptRoleKind::Assistant
                && response_discarded
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: true,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeItemObservedPresent {
            on input ResolveRealtimeItemObserved { role, response_discarded }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (role != RealtimeTranscriptRoleKind::Assistant || response_discarded == false)
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeItemSkipped {
            on input ResolveRealtimeItemSkipped
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: true,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeUserTranscriptFinalEmpty {
            on input ResolveRealtimeUserTranscriptFinal { text_present, segment_empty, segment_matches }
            guard {
                self.lifecycle_phase == Phase::Ready
                && text_present == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: true,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeUserTranscriptFinalStore {
            on input ResolveRealtimeUserTranscriptFinal { text_present, segment_empty, segment_matches }
            guard {
                self.lifecycle_phase == Phase::Ready
                && text_present
                && segment_empty
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: true,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: true,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeUserTranscriptFinalReplayOrConflict {
            on input ResolveRealtimeUserTranscriptFinal { text_present, segment_empty, segment_matches }
            guard {
                self.lifecycle_phase == Phase::Ready
                && text_present
                && segment_empty == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: true,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        // Caller-stable identity admission is a separate generated decision
        // from content-segment materialization. The shell computes only raw
        // validation/registry/predecessor observations and mirrors this
        // disposition onto its durable committed-only identity registry.
        transition ResolveRealtimeUserContentIdentityInvalid {
            on input ResolveRealtimeUserContentIdentity { identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (identity_fields_valid == false
                    || (key_tombstoned == false
                        && predecessor_materialized
                        && existing_identity_present == false
                        && target_item_id_available
                        && reducer_commit_proof_required
                        && reducer_commit_proof_present == false))
            }
            update {}
            to Ready
            emit RealtimeUserContentIdentityResolved {
                disposition: RealtimeUserContentIdentityDisposition::RejectInvalidIdentity
            }
        }

        transition ResolveRealtimeUserContentIdentityUnmaterializedPredecessor {
            on input ResolveRealtimeUserContentIdentity { identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present }
            guard {
                self.lifecycle_phase == Phase::Ready
                && identity_fields_valid
                && key_tombstoned == false
                && predecessor_materialized == false
            }
            update {}
            to Ready
            emit RealtimeUserContentIdentityResolved {
                disposition: RealtimeUserContentIdentityDisposition::RejectUnmaterializedPredecessor
            }
        }

        transition ResolveRealtimeUserContentIdentityConflict {
            on input ResolveRealtimeUserContentIdentity { identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present }
            guard {
                self.lifecycle_phase == Phase::Ready
                && identity_fields_valid
                && (key_tombstoned
                    || (predecessor_materialized
                        && ((existing_identity_present && existing_payload_matches == false)
                            || (existing_identity_present == false && target_item_id_available == false))))
            }
            update {}
            to Ready
            emit RealtimeUserContentIdentityResolved {
                disposition: RealtimeUserContentIdentityDisposition::RejectConflict
            }
        }

        transition ResolveRealtimeUserContentIdentityReplay {
            on input ResolveRealtimeUserContentIdentity { identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present }
            guard {
                self.lifecycle_phase == Phase::Ready
                && identity_fields_valid
                && key_tombstoned == false
                && predecessor_materialized
                && existing_identity_present
                && existing_payload_matches
            }
            update {}
            to Ready
            emit RealtimeUserContentIdentityResolved {
                disposition: RealtimeUserContentIdentityDisposition::AlreadyCommitted
            }
        }

        transition ResolveRealtimeUserContentIdentityCommitNew {
            on input ResolveRealtimeUserContentIdentity { identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present }
            guard {
                self.lifecycle_phase == Phase::Ready
                && identity_fields_valid
                && key_tombstoned == false
                && predecessor_materialized
                && existing_identity_present == false
                && target_item_id_available
                && (reducer_commit_proof_required == false || reducer_commit_proof_present)
            }
            update {}
            to Ready
            emit RealtimeUserContentIdentityResolved {
                disposition: RealtimeUserContentIdentityDisposition::CommitNew
            }
        }

        // The durable blob staging slot is bounded to one anchor per session.
        // The shell exposes only occupancy/equality observations; this machine
        // owns whether a caller may create, reuse, reject, recover, or clear it.
        transition ResolveRealtimeUserContentBlobStageNew {
            on input ResolveRealtimeUserContentBlobStage { pending_present, pending_matches_request }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present == false
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobStageResolved {
                disposition: RealtimeUserContentBlobStageDisposition::StageNew
            }
        }

        transition ResolveRealtimeUserContentBlobStageReuseExact {
            on input ResolveRealtimeUserContentBlobStage { pending_present, pending_matches_request }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && pending_matches_request
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobStageResolved {
                disposition: RealtimeUserContentBlobStageDisposition::ReuseExact
            }
        }

        transition ResolveRealtimeUserContentBlobStageRejectOccupied {
            on input ResolveRealtimeUserContentBlobStage { pending_present, pending_matches_request }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && pending_matches_request == false
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobStageResolved {
                disposition: RealtimeUserContentBlobStageDisposition::RejectOccupied
            }
        }

        transition ResolveRealtimeUserContentBlobRecoveryNone {
            on input ResolveRealtimeUserContentBlobRecovery { pending_present, request_matches_pending, pending_blob_valid }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present == false
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobRecoveryResolved {
                disposition: RealtimeUserContentBlobRecoveryDisposition::NoPending
            }
        }

        transition ResolveRealtimeUserContentBlobRecoveryExact {
            on input ResolveRealtimeUserContentBlobRecovery { pending_present, request_matches_pending, pending_blob_valid }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && request_matches_pending
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobRecoveryResolved {
                disposition: RealtimeUserContentBlobRecoveryDisposition::RetryExact
            }
        }

        transition ResolveRealtimeUserContentBlobRecoveryCommitVerified {
            on input ResolveRealtimeUserContentBlobRecovery { pending_present, request_matches_pending, pending_blob_valid }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && request_matches_pending == false
                && pending_blob_valid
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobRecoveryResolved {
                disposition: RealtimeUserContentBlobRecoveryDisposition::CommitVerifiedBeforeCurrent
            }
        }

        transition ResolveRealtimeUserContentBlobRecoveryClearInvalid {
            on input ResolveRealtimeUserContentBlobRecovery { pending_present, request_matches_pending, pending_blob_valid }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && request_matches_pending == false
                && pending_blob_valid == false
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobRecoveryResolved {
                disposition: RealtimeUserContentBlobRecoveryDisposition::ClearInvalidBeforeCurrent
            }
        }

        transition ResolveRealtimeUserContentBlobFinalizeNone {
            on input ResolveRealtimeUserContentBlobFinalize { pending_present, pending_matches_committed }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present == false
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobFinalizeResolved {
                disposition: RealtimeUserContentBlobFinalizeDisposition::NoPending
            }
        }

        transition ResolveRealtimeUserContentBlobFinalizeClearCommitted {
            on input ResolveRealtimeUserContentBlobFinalize { pending_present, pending_matches_committed }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && pending_matches_committed
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobFinalizeResolved {
                disposition: RealtimeUserContentBlobFinalizeDisposition::ClearCommitted
            }
        }

        transition ResolveRealtimeUserContentBlobFinalizeRejectMismatch {
            on input ResolveRealtimeUserContentBlobFinalize { pending_present, pending_matches_committed }
            guard {
                self.lifecycle_phase == Phase::Ready
                && pending_present
                && pending_matches_committed == false
            }
            update {}
            to Ready
            emit RealtimeUserContentBlobFinalizeResolved {
                disposition: RealtimeUserContentBlobFinalizeDisposition::RejectMismatch
            }
        }

        // Multimodal user content follows the same generated action-vector
        // contract as a finalized transcript segment, but it is a distinct
        // typed input so the shell never launders image presence through a
        // synthetic text placeholder. `write_user_segment` means "write the
        // typed user segment" for both inputs; the shell mirrors it into the
        // text or block map selected by the event variant.
        transition ResolveRealtimeUserContentFinalEmpty {
            on input ResolveRealtimeUserContentFinal { content_present, segment_empty, segment_matches }
            guard {
                self.lifecycle_phase == Phase::Ready
                && content_present == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: true,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeUserContentFinalStore {
            on input ResolveRealtimeUserContentFinal { content_present, segment_empty, segment_matches }
            guard {
                self.lifecycle_phase == Phase::Ready
                && content_present
                && segment_empty
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: true,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: true,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeUserContentFinalReplayOrConflict {
            on input ResolveRealtimeUserContentFinal { content_present, segment_empty, segment_matches }
            guard {
                self.lifecycle_phase == Phase::Ready
                && content_present
                && segment_empty == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: true,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantDeltaInvalidOrDuplicate {
            on input ResolveRealtimeAssistantDelta {
                response_id_valid,
                response_discarded,
                delta_id_present,
                delta_id_seen,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_write_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (response_id_valid == false
                    || realtime_delta_is_duplicate(delta_id_present, delta_id_seen))
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: false
            }
        }

        transition ResolveRealtimeAssistantDeltaDiscarded {
            on input ResolveRealtimeAssistantDelta {
                response_id_valid,
                response_discarded,
                delta_id_present,
                delta_id_seen,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_write_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded
            }
            // The first-match DSL mutator prioritizes invalid/duplicate input.
            // Make that partition explicit for the Core authority's strict
            // classifier, the interpreter and TLC as well.
            guard "not_a_duplicate" {
                realtime_delta_is_duplicate(delta_id_present, delta_id_seen) == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: true,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantDeltaLaneConflict {
            on input ResolveRealtimeAssistantDelta {
                response_id_valid,
                response_discarded,
                delta_id_present,
                delta_id_seen,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_write_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && realtime_delta_is_duplicate(delta_id_present, delta_id_seen) == false
                && realtime_lane_accepts(item_has_text, current_lane, requested_lane) == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: delta_id_present,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantDeltaAccepted {
            on input ResolveRealtimeAssistantDelta {
                response_id_valid,
                response_discarded,
                delta_id_present,
                delta_id_seen,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_write_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && realtime_delta_is_duplicate(delta_id_present, delta_id_seen) == false
                && realtime_lane_accepts(item_has_text, current_lane, requested_lane)
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: true,
                replace_assistant_segment: false,
                promote_lane: true,
                mark_item_ready: realtime_should_mark_ready_after_write(response_completed, text_after_write_present),
                record_delta_id: delta_id_present,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantReplacementInvalid {
            on input ResolveRealtimeAssistantTextReplacement {
                response_id_valid,
                response_discarded,
                item_materialized,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_replace_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: false
            }
        }

        transition ResolveRealtimeAssistantReplacementDiscarded {
            on input ResolveRealtimeAssistantTextReplacement {
                response_id_valid,
                response_discarded,
                item_materialized,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_replace_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: true,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantReplacementLocked {
            on input ResolveRealtimeAssistantTextReplacement {
                response_id_valid,
                response_discarded,
                item_materialized,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_replace_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && item_materialized
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantReplacementLaneConflict {
            on input ResolveRealtimeAssistantTextReplacement {
                response_id_valid,
                response_discarded,
                item_materialized,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_replace_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && item_materialized == false
                && realtime_lane_accepts(item_has_text, current_lane, requested_lane) == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantReplacementAccepted {
            on input ResolveRealtimeAssistantTextReplacement {
                response_id_valid,
                response_discarded,
                item_materialized,
                item_has_text,
                current_lane,
                requested_lane,
                response_completed,
                text_after_replace_present
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && item_materialized == false
                && realtime_lane_accepts(item_has_text, current_lane, requested_lane)
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: true,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: true,
                promote_lane: true,
                mark_item_ready: realtime_should_mark_ready_after_write(response_completed, text_after_replace_present),
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantTurnCompletedInvalid {
            on input ResolveRealtimeAssistantTurnCompleted { response_id_valid, response_discarded, stop_reason }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: false
            }
        }

        transition ResolveRealtimeAssistantTurnCompletedDiscard {
            on input ResolveRealtimeAssistantTurnCompleted { response_id_valid, response_discarded, stop_reason }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && (response_discarded || realtime_stop_reason_discards(stop_reason))
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: true,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantTurnCompletedToolUse {
            on input ResolveRealtimeAssistantTurnCompleted { response_id_valid, response_discarded, stop_reason }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && realtime_stop_reason_removes_completion(stop_reason)
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: true,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantTurnCompletedRecord {
            on input ResolveRealtimeAssistantTurnCompleted { response_id_valid, response_discarded, stop_reason }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
                && response_discarded == false
                && realtime_stop_reason_records_completion(stop_reason)
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: true,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: true,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeAssistantPlaybackSnapshot {
            on input ResolveRealtimeAssistantPlaybackSnapshot {
                target_matches, snapshot_present, response_discarded, item_materialized, requested_lane
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && target_matches && snapshot_present
                && response_discarded == false && item_materialized == false
                && (requested_lane == RealtimeTranscriptLaneKind::Spoken
                    || requested_lane == RealtimeTranscriptLaneKind::SpokenUnmeasured)
            }
            update {}
            to Ready
            emit RealtimeAssistantSnapshotMaterializationAuthorized { lane: requested_lane }
        }

        transition ResolveRealtimeAssistantTurnInterruptedInvalid {
            on input ResolveRealtimeAssistantTurnInterrupted { response_id_valid }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid == false
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: false,
                discard_response: false,
                discard_response_by_lane: false,
                mark_response_ready: false,
                materialize_ready_items: false
            }
        }

        transition ResolveRealtimeAssistantTurnInterruptedValid {
            on input ResolveRealtimeAssistantTurnInterrupted { response_id_valid }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id_valid
            }
            update {}
            to Ready
            emit RealtimeTranscriptEventResolved {
                observe_item: false,
                observe_skipped: false,
                write_user_segment: false,
                append_assistant_segment: false,
                replace_assistant_segment: false,
                promote_lane: false,
                mark_item_ready: false,
                record_delta_id: false,
                remove_completion: false,
                record_completion: true,
                discard_response: false,
                discard_response_by_lane: true,
                mark_response_ready: true,
                materialize_ready_items: true
            }
        }

        transition ResolveRealtimeMaterializeAlreadyDone {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::Wait,
                consume_usage: false
            }
        }

        transition ResolveRealtimeMaterializeWaitForPredecessor {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized == false
                && predecessor_materialized == false
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::Wait,
                consume_usage: false
            }
        }

        transition ResolveRealtimeMaterializeSkipped {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized == false
                && predecessor_materialized
                && item_skipped
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::MarkSkipped,
                consume_usage: false
            }
        }

        transition ResolveRealtimeMaterializeWaitForReadyText {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized == false
                && predecessor_materialized
                && item_skipped == false
                && (item_ready == false || item_text_present == false)
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::Wait,
                consume_usage: false
            }
        }

        transition ResolveRealtimeMaterializeUser {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized == false
                && predecessor_materialized
                && item_skipped == false
                && item_ready
                && item_text_present
                && role == RealtimeTranscriptRoleKind::User
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::MaterializeUser,
                consume_usage: false
            }
        }

        transition ResolveRealtimeMaterializeAssistant {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized == false
                && predecessor_materialized
                && item_skipped == false
                && item_ready
                && item_text_present
                && role == RealtimeTranscriptRoleKind::Assistant
                && response_id_present
                && completion_present
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::MaterializeAssistant,
                consume_usage: completion_usage_consumed == false
            }
        }

        transition ResolveRealtimeMaterializeAssistantMissingCompletion {
            on input ResolveRealtimeMaterializeCandidate {
                item_materialized,
                predecessor_materialized,
                item_skipped,
                item_ready,
                item_text_present,
                role,
                response_id_present,
                completion_present,
                completion_usage_consumed
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_materialized == false
                && predecessor_materialized
                && item_skipped == false
                && item_ready
                && item_text_present
                && role == RealtimeTranscriptRoleKind::Assistant
                && (response_id_present == false || completion_present == false)
            }
            update {}
            to Ready
            emit RealtimeMaterializeCandidateResolved {
                decision: RealtimeTranscriptMaterializeDecision::Wait,
                consume_usage: false
            }
        }

        transition AuthorizeRestoreRealtimeTranscriptState {
            on input RestoreRealtimeTranscriptState {
                item_count,
                first_seen_count,
                first_seen_unique_count,
                every_item_has_order_entry,
                every_order_entry_has_item,
                all_materialized_predecessor_references_exist,
                no_self_predecessor_references,
                causal_graph_acyclic,
                all_materialized_items_have_materialized_ancestry,
                all_identity_fields_valid,
                all_user_content_identity_keys_match,
                all_user_content_identity_fields_valid,
                all_user_content_identity_item_ids_unique,
                all_user_content_identities_reference_materialized_user_items,
                all_user_content_tombstones_valid,
                user_content_identities_and_tombstones_disjoint,
                pending_user_content_blob_fields_valid,
                pending_user_content_blob_uncommitted,
                all_delta_ids_valid,
                all_completion_response_ids_valid,
                all_discarded_response_ids_valid,
                all_materialized_items_were_ready_or_skipped,
                all_assistant_items_have_response_unless_skipped,
                all_ready_assistant_items_have_completion_or_are_skipped,
                all_materialized_assistant_completions_consumed,
                all_completed_assistant_text_items_are_ready_or_materialized_or_skipped,
                all_discarded_assistant_items_are_skipped_or_materialized
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && item_count == first_seen_count
                && first_seen_count == first_seen_unique_count
                && every_item_has_order_entry
                && every_order_entry_has_item
                && all_materialized_predecessor_references_exist
                && no_self_predecessor_references
                && causal_graph_acyclic
                && all_materialized_items_have_materialized_ancestry
                && all_identity_fields_valid
                && all_user_content_identity_keys_match
                && all_user_content_identity_fields_valid
                && all_user_content_identity_item_ids_unique
                && all_user_content_identities_reference_materialized_user_items
                && all_user_content_tombstones_valid
                && user_content_identities_and_tombstones_disjoint
                && pending_user_content_blob_fields_valid
                && pending_user_content_blob_uncommitted
                && all_delta_ids_valid
                && all_completion_response_ids_valid
                && all_discarded_response_ids_valid
                && all_materialized_items_were_ready_or_skipped
                && all_assistant_items_have_response_unless_skipped
                && all_ready_assistant_items_have_completion_or_are_skipped
                && all_materialized_assistant_completions_consumed
                && all_completed_assistant_text_items_are_ready_or_materialized_or_skipped
                && all_discarded_assistant_items_are_skipped_or_materialized
            }
            update {}
            to Ready
            emit RealtimeTranscriptSnapshotRestoreAuthorized
        }

        // GPT Live interaction identity is admitted before either provisional
        // or final transcript mutation. One session can have one active live
        // interaction in this first serialized implementation.
        transition AdmitLiveInteractionTranscript {
            on input AdmitLiveInteractionTranscript { session_id, channel_id, interaction_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && channel_id != ""
                && interaction_id != ""
                && !self.session_live_interaction_id.contains_key(session_id)
            }
            update {
                self.session_live_channel_id.insert(session_id, channel_id);
                self.session_live_interaction_id.insert(session_id, interaction_id);
                self.session_live_transcript_reconciliation.insert(
                    session_id,
                    LiveTranscriptReconciliation::Provisional
                );
                self.session_live_provisional_transcript_present.insert(session_id, false);
            }
            to Ready
            emit LiveInteractionTranscriptAdmitted {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id
            }
        }

        transition StageLiveProvisionalUserTranscript {
            on input StageLiveProvisionalUserTranscript {
                session_id, channel_id, interaction_id, provisional_has_content
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && provisional_has_content == true
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_transcript_reconciliation.get_copied(session_id)
                    == Some(LiveTranscriptReconciliation::Provisional)
                && self.session_live_provisional_transcript_present.get_copied(session_id)
                    == Some(false)
            }
            update {
                self.session_live_provisional_transcript_present.insert(session_id, true);
            }
            to Ready
            emit LiveProvisionalUserTranscriptStaged {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id
            }
        }

        transition ReconcileLiveFinalUserTranscript {
            on input ReconcileLiveFinalUserTranscript {
                session_id, channel_id, interaction_id, reconciliation
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (reconciliation == LiveTranscriptReconciliation::Committed
                    || reconciliation == LiveTranscriptReconciliation::Missing)
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_transcript_reconciliation.get_copied(session_id)
                    == Some(LiveTranscriptReconciliation::Provisional)
                && ((reconciliation == LiveTranscriptReconciliation::Committed
                        && self.session_live_provisional_transcript_present.get_copied(session_id)
                            == Some(true))
                    || reconciliation != LiveTranscriptReconciliation::Committed)
            }
            update {
                self.session_live_transcript_reconciliation.insert(session_id, reconciliation);
            }
            to Ready
            emit LiveFinalUserTranscriptReconciled {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id,
                reconciliation: reconciliation
            }
        }

        transition CompleteLiveInteractionTranscript {
            on input CompleteLiveInteractionTranscript { session_id, channel_id, interaction_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && (self.session_live_transcript_reconciliation.get_copied(session_id)
                        != Some(LiveTranscriptReconciliation::Provisional)
                    || self.session_live_provisional_transcript_present.get_copied(session_id)
                        == Some(false))
                && !self.session_live_assistant_playback_response_id.contains_key(session_id)
            }
            update {
                self.session_live_channel_id.remove(session_id);
                self.session_live_interaction_id.remove(session_id);
                self.session_live_transcript_reconciliation.remove(session_id);
                self.session_live_provisional_transcript_present.remove(session_id);
            }
            to Ready
            emit LiveInteractionTranscriptCompleted {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id
            }
        }

        // Admit one exact staged assistant response as the only playback
        // target for this interaction. Admission happens on the first
        // assistant delta/audio identity, before final text exists.
        transition AdmitLiveAssistantPlaybackTarget {
            on input AdmitLiveAssistantPlaybackTarget {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && response_id != ""
                && item_id != ""
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && !self.session_live_assistant_playback_response_id.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.insert(session_id, response_id);
                self.session_live_assistant_playback_item_id.insert(session_id, item_id);
                self.session_live_assistant_playback_content_index.insert(session_id, content_index);
            }
            to Ready
            emit LiveAssistantPlaybackTargetAdmitted {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id,
                response_id: response_id,
                item_id: item_id,
                content_index: content_index
            }
        }

        // Recover only an exact durably persisted target. This is the sole
        // path that reconstructs the interaction correlation after process
        // loss, so a terminal caller cannot mint a fresh response/item to
        // authorize canonical assistant text.
        transition RecoverLiveAssistantPlaybackTarget {
            on input RecoverLiveAssistantPlaybackTarget {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && channel_id != ""
                && interaction_id != ""
                && response_id != ""
                && item_id != ""
                && !self.session_live_interaction_id.contains_key(session_id)
                && !self.session_live_assistant_playback_response_id.contains_key(session_id)
            }
            update {
                self.session_live_channel_id.insert(session_id, channel_id);
                self.session_live_interaction_id.insert(session_id, interaction_id);
                self.session_live_transcript_reconciliation.insert(
                    session_id,
                    LiveTranscriptReconciliation::Missing
                );
                self.session_live_provisional_transcript_present.insert(session_id, false);
                self.session_live_assistant_playback_response_id.insert(session_id, response_id);
                self.session_live_assistant_playback_item_id.insert(session_id, item_id);
                self.session_live_assistant_playback_content_index.insert(session_id, content_index);
            }
            to Ready
            emit LiveAssistantPlaybackTargetRecovered {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id,
                response_id: response_id,
                item_id: item_id,
                content_index: content_index
            }
        }

        // A live channel close or replacement is an exact playback terminal.
        // It canonicalizes no assistant text and makes no hearing claim, but
        // consumes the durably correlated target and its foreground
        // interaction so a replacement channel can admit a fresh turn.
        transition ResolveLiveAssistantPlaybackOnChannelClose {
            on input ResolveLiveAssistantPlaybackOnChannelClose {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id)
                    == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id)
                    == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id)
                    == Some(content_index)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_final_chars.remove(session_id);
                self.session_live_assistant_final_digest.remove(session_id);
                self.session_live_assistant_terminal_observation.remove(session_id);
                self.session_live_assistant_terminal_prefix_chars.remove(session_id);
                self.session_live_assistant_terminal_prefix_digest.remove(session_id);
                self.session_live_channel_id.remove(session_id);
                self.session_live_interaction_id.remove(session_id);
                self.session_live_transcript_reconciliation.remove(session_id);
                self.session_live_provisional_transcript_present.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id,
                channel_id: channel_id,
                interaction_id: interaction_id,
                response_id: response_id,
                item_id: item_id,
                content_index: content_index,
                disposition: LiveAssistantPlaybackTerminalDisposition::Unmeasured,
                canonical_chars: None,
                canonical_text_digest: None,
                biological_hearing_claimed: false,
                continues_provider_group: false,
                observed_snapshot_digest: None
            }
        }

        // Final text and playback terminality are independent observations.
        // The first fact is retained by generated authority; observing the
        // second performs the one-use join and consumes the target.
        transition ObserveLiveAssistantPlaybackSnapshot {
            on input ObserveLiveAssistantPlaybackSnapshot {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, snapshot_chars, snapshot_digest,
                canonical_chars, canonical_digest, prefix_matches_snapshot,
                observation_only
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && snapshot_chars > 0 && snapshot_digest != ""
                && ((observation_only && canonical_chars == 0 && canonical_digest == ""
                        && !prefix_matches_snapshot)
                    || (!observation_only && prefix_matches_snapshot
                        && canonical_chars <= snapshot_chars && canonical_digest != ""))
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_final_chars.remove(session_id);
                self.session_live_assistant_final_digest.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                disposition: if observation_only { LiveAssistantPlaybackTerminalDisposition::Unmeasured }
                    else { LiveAssistantPlaybackTerminalDisposition::CallerConfirmedSnapshot },
                canonical_chars: if observation_only { None } else { Some(canonical_chars) },
                canonical_text_digest: if observation_only { None } else { Some(canonical_digest) },
                biological_hearing_claimed: false,
                continues_provider_group: true,
                observed_snapshot_digest: if observation_only { Some(snapshot_digest) } else { None }
            }
        }

        transition ObserveLiveAssistantPlaybackFinalPendingTerminal {
            on input ObserveLiveAssistantPlaybackFinal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, authoritative_assistant_chars,
                authoritative_text_digest, pending_terminal_observation,
                pending_reported_prefix_chars, pending_reported_prefix_digest,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && authoritative_assistant_chars > 0
                && authoritative_text_digest != ""
                && pending_terminal_observation == LiveAssistantPlaybackTerminalObservation::Unmeasured
                && pending_reported_prefix_chars == 0
                && pending_reported_prefix_digest == ""
                && reported_prefix_matches_authoritative == false
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_final_digest.contains_key(session_id)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_final_chars.insert(session_id, authoritative_assistant_chars);
                self.session_live_assistant_final_digest.insert(session_id, authoritative_text_digest);
            }
            to Ready
            emit LiveAssistantPlaybackFinalObserved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                authoritative_assistant_chars: authoritative_assistant_chars,
                authoritative_text_digest: authoritative_text_digest
            }
        }

        transition RecoverLiveAssistantPlaybackFinal {
            on input RecoverLiveAssistantPlaybackFinal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, authoritative_assistant_chars, authoritative_text_digest
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && authoritative_assistant_chars > 0
                && authoritative_text_digest != ""
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_final_digest.contains_key(session_id)
            }
            update {
                self.session_live_assistant_final_chars.insert(session_id, authoritative_assistant_chars);
                self.session_live_assistant_final_digest.insert(session_id, authoritative_text_digest);
            }
            to Ready
            emit LiveAssistantPlaybackFinalRecovered {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                authoritative_assistant_chars: authoritative_assistant_chars,
                authoritative_text_digest: authoritative_text_digest
            }
        }

        transition ObserveLiveAssistantPlaybackTerminalPendingFinal {
            on input ObserveLiveAssistantPlaybackTerminal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, observation, reported_prefix_chars,
                reported_prefix_digest, authoritative_assistant_chars,
                authoritative_text_digest, authoritative_assistant_final,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (observation == LiveAssistantPlaybackTerminalObservation::PlaybackComplete
                    || observation == LiveAssistantPlaybackTerminalObservation::ReportedPrefix)
                && ((observation == LiveAssistantPlaybackTerminalObservation::PlaybackComplete
                        && reported_prefix_chars == 0 && reported_prefix_digest == "")
                    || (observation == LiveAssistantPlaybackTerminalObservation::ReportedPrefix
                        && reported_prefix_digest != ""))
                && reported_prefix_matches_authoritative == false
                && authoritative_assistant_chars == 0
                && authoritative_text_digest == ""
                && authoritative_assistant_final == false
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_final_digest.contains_key(session_id)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_terminal_observation.insert(session_id, observation);
                self.session_live_assistant_terminal_prefix_chars.insert(session_id, reported_prefix_chars);
                self.session_live_assistant_terminal_prefix_digest.insert(session_id, reported_prefix_digest);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalObserved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                observation: observation, reported_prefix_chars: reported_prefix_chars,
                reported_prefix_digest: reported_prefix_digest
            }
        }

        transition RecoverLiveAssistantPlaybackTerminal {
            on input RecoverLiveAssistantPlaybackTerminal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, observation, reported_prefix_chars, reported_prefix_digest
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (observation == LiveAssistantPlaybackTerminalObservation::PlaybackComplete
                    || observation == LiveAssistantPlaybackTerminalObservation::ReportedPrefix)
                && ((observation == LiveAssistantPlaybackTerminalObservation::PlaybackComplete
                        && reported_prefix_chars == 0 && reported_prefix_digest == "")
                    || (observation == LiveAssistantPlaybackTerminalObservation::ReportedPrefix
                        && reported_prefix_digest != ""))
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_terminal_observation.insert(session_id, observation);
                self.session_live_assistant_terminal_prefix_chars.insert(session_id, reported_prefix_chars);
                self.session_live_assistant_terminal_prefix_digest.insert(session_id, reported_prefix_digest);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalRecovered {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                observation: observation, reported_prefix_chars: reported_prefix_chars,
                reported_prefix_digest: reported_prefix_digest
            }
        }

        transition ObserveLiveAssistantPlaybackFinalJoinsComplete {
            on input ObserveLiveAssistantPlaybackFinal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, authoritative_assistant_chars,
                authoritative_text_digest, pending_terminal_observation,
                pending_reported_prefix_chars, pending_reported_prefix_digest,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && authoritative_assistant_chars > 0 && authoritative_text_digest != ""
                && reported_prefix_matches_authoritative == false
                && pending_terminal_observation == LiveAssistantPlaybackTerminalObservation::PlaybackComplete
                && pending_reported_prefix_chars == 0
                && pending_reported_prefix_digest == ""
                && self.session_live_assistant_terminal_observation.get_copied(session_id)
                    == Some(LiveAssistantPlaybackTerminalObservation::PlaybackComplete)
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_final_digest.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_terminal_observation.remove(session_id);
                self.session_live_assistant_terminal_prefix_chars.remove(session_id);
                self.session_live_assistant_terminal_prefix_digest.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                disposition: LiveAssistantPlaybackTerminalDisposition::PlaybackComplete,
                canonical_chars: Some(authoritative_assistant_chars),
                canonical_text_digest: Some(authoritative_text_digest),
                biological_hearing_claimed: false,
                continues_provider_group: false,
                observed_snapshot_digest: None
            }
        }

        transition ObserveLiveAssistantPlaybackFinalJoinsPrefix {
            on input ObserveLiveAssistantPlaybackFinal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, authoritative_assistant_chars,
                authoritative_text_digest, pending_terminal_observation,
                pending_reported_prefix_chars, pending_reported_prefix_digest,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && authoritative_assistant_chars > 0 && authoritative_text_digest != ""
                && reported_prefix_matches_authoritative == true
                && pending_terminal_observation == LiveAssistantPlaybackTerminalObservation::ReportedPrefix
                && pending_reported_prefix_digest != ""
                && pending_reported_prefix_chars <= authoritative_assistant_chars
                && self.session_live_assistant_terminal_observation.get_copied(session_id)
                    == Some(LiveAssistantPlaybackTerminalObservation::ReportedPrefix)
                && self.session_live_assistant_terminal_prefix_digest.get_cloned(session_id)
                    == Some(pending_reported_prefix_digest)
                && self.session_live_assistant_terminal_prefix_chars.get_copied(session_id)
                    == Some(pending_reported_prefix_chars)
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_final_digest.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_terminal_observation.remove(session_id);
                self.session_live_assistant_terminal_prefix_chars.remove(session_id);
                self.session_live_assistant_terminal_prefix_digest.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                disposition: LiveAssistantPlaybackTerminalDisposition::TruncateToReportedPrefix,
                canonical_chars: Some(pending_reported_prefix_chars),
                canonical_text_digest: Some(pending_reported_prefix_digest),
                biological_hearing_claimed: false,
                continues_provider_group: false,
                observed_snapshot_digest: None
            }
        }

        transition ObserveLiveAssistantPlaybackTerminalJoinsComplete {
            on input ObserveLiveAssistantPlaybackTerminal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, observation, reported_prefix_chars,
                reported_prefix_digest, authoritative_assistant_chars,
                authoritative_text_digest, authoritative_assistant_final,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && observation == LiveAssistantPlaybackTerminalObservation::PlaybackComplete
                && reported_prefix_chars == 0 && reported_prefix_digest == ""
                && reported_prefix_matches_authoritative == false
                && authoritative_assistant_final == true
                && authoritative_assistant_chars > 0
                && authoritative_text_digest != ""
                && self.session_live_assistant_final_chars.get_copied(session_id) == Some(authoritative_assistant_chars)
                && self.session_live_assistant_final_digest.get_cloned(session_id) == Some(authoritative_text_digest)
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_final_chars.remove(session_id);
                self.session_live_assistant_final_digest.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                disposition: LiveAssistantPlaybackTerminalDisposition::PlaybackComplete,
                canonical_chars: Some(authoritative_assistant_chars),
                canonical_text_digest: Some(authoritative_text_digest),
                biological_hearing_claimed: false,
                continues_provider_group: false,
                observed_snapshot_digest: None
            }
        }

        transition ObserveLiveAssistantPlaybackTerminalJoinsPrefix {
            on input ObserveLiveAssistantPlaybackTerminal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, observation, reported_prefix_chars,
                reported_prefix_digest, authoritative_assistant_chars,
                authoritative_text_digest, authoritative_assistant_final,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && observation == LiveAssistantPlaybackTerminalObservation::ReportedPrefix
                && reported_prefix_digest != "" && reported_prefix_matches_authoritative == true
                && authoritative_assistant_final == true
                && authoritative_text_digest != ""
                && reported_prefix_chars <= authoritative_assistant_chars
                && self.session_live_assistant_final_chars.get_copied(session_id) == Some(authoritative_assistant_chars)
                && self.session_live_assistant_final_digest.get_cloned(session_id) == Some(authoritative_text_digest)
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_final_chars.remove(session_id);
                self.session_live_assistant_final_digest.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                disposition: LiveAssistantPlaybackTerminalDisposition::TruncateToReportedPrefix,
                canonical_chars: Some(reported_prefix_chars),
                canonical_text_digest: Some(reported_prefix_digest),
                biological_hearing_claimed: false,
                continues_provider_group: false,
                observed_snapshot_digest: None
            }
        }

        transition ObserveLiveAssistantPlaybackUnmeasured {
            on input ObserveLiveAssistantPlaybackTerminal {
                session_id, channel_id, interaction_id, response_id, item_id,
                content_index, observation, reported_prefix_chars,
                reported_prefix_digest, authoritative_assistant_chars,
                authoritative_text_digest, authoritative_assistant_final,
                reported_prefix_matches_authoritative
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && observation == LiveAssistantPlaybackTerminalObservation::Unmeasured
                && reported_prefix_chars == 0 && reported_prefix_digest == ""
                && reported_prefix_matches_authoritative == false
                && ((authoritative_assistant_final == false
                        && authoritative_assistant_chars == 0
                        && authoritative_text_digest == ""
                        && !self.session_live_assistant_final_digest.contains_key(session_id))
                    || (authoritative_assistant_final == true
                        && authoritative_assistant_chars > 0
                        && authoritative_text_digest != ""
                        && self.session_live_assistant_final_chars.get_copied(session_id)
                            == Some(authoritative_assistant_chars)
                        && self.session_live_assistant_final_digest.get_cloned(session_id)
                            == Some(authoritative_text_digest)))
                && self.session_live_channel_id.get_cloned(session_id) == Some(channel_id)
                && self.session_live_interaction_id.get_cloned(session_id) == Some(interaction_id)
                && self.session_live_assistant_playback_response_id.get_cloned(session_id) == Some(response_id)
                && self.session_live_assistant_playback_item_id.get_cloned(session_id) == Some(item_id)
                && self.session_live_assistant_playback_content_index.get_copied(session_id) == Some(content_index)
                && !self.session_live_assistant_terminal_observation.contains_key(session_id)
            }
            update {
                self.session_live_assistant_playback_response_id.remove(session_id);
                self.session_live_assistant_playback_item_id.remove(session_id);
                self.session_live_assistant_playback_content_index.remove(session_id);
                self.session_live_assistant_final_chars.remove(session_id);
                self.session_live_assistant_final_digest.remove(session_id);
            }
            to Ready
            emit LiveAssistantPlaybackTerminalResolved {
                session_id: session_id, channel_id: channel_id,
                interaction_id: interaction_id, response_id: response_id,
                item_id: item_id, content_index: content_index,
                disposition: LiveAssistantPlaybackTerminalDisposition::Unmeasured,
                canonical_chars: None, canonical_text_digest: None,
                biological_hearing_claimed: false,
                continues_provider_group: false,
                observed_snapshot_digest: None
            }
        }

        // Authorize one exact text row only after the runtime shell has
        // observed the store-issued authority for the boundary that committed
        // it. The content stays outside the machine; its digest binds the
        // sealed shell carrier to this exact generated effect. Row sequence is
        // canonical and one-based, matching the durable transcript order.
        transition ClassifyLiveContextCommittedRow {
            on input ClassifyLiveContextCommittedRow {
                session_id,
                canonical_row_sequence,
                row_kind,
                provenance,
                content_digest,
                store_commit_authority,
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && canonical_row_sequence > 0
                && content_digest != ""
                && store_commit_authority != ""
            }
            update {}
            to Ready
            emit LiveContextCommittedRowClassified {
                session_id: session_id,
                canonical_row_sequence: canonical_row_sequence,
                row_kind: row_kind,
                provenance: provenance,
                disposition: if row_kind == LiveContextCommittedRowKind::AssistantTranscript
                    && provenance != LiveContextCommittedTextProvenance::ExecutorTrace {
                    LiveContextCommittedRowDisposition::AssistantObservation
                } else { if provenance == LiveContextCommittedTextProvenance::ParentSessionServiceTurn
                    && (row_kind == LiveContextCommittedRowKind::UserText
                        || row_kind == LiveContextCommittedRowKind::AssistantText) {
                    LiveContextCommittedRowDisposition::MirrorParentText
                } else {
                    if provenance == LiveContextCommittedTextProvenance::LiveRealtimeTranscript {
                        LiveContextCommittedRowDisposition::AlreadyPresentInLiveChannel
                    } else {
                        LiveContextCommittedRowDisposition::ExcludedFromLiveContext
                    }
                } },
                content_digest: content_digest,
                store_commit_authority: store_commit_authority,
            }
        }

        // ===============================================================
        // Durable-config region (folded from the retired
        // SessionDurableConfigAuthorityMachine). Each transition reads only
        // the typed RAW observations carried on the input and resolves the
        // admission verdict. A request that fails the guard matches no
        // transition and surfaces to the shell as `Err` — exactly the
        // reject path the retired machine returned. The shell wrapper mirrors
        // the verdict (admit -> return the original typed value; reject ->
        // propagate the error) and decides nothing.
        // ===============================================================

        // ---------------------------------------------------------------
        // AuthorizeSessionMetadataPersist — admit a session-metadata persist
        // iff the record is well-formed enough to drive a session: a nonzero
        // schema version and a configured model. Ported verbatim from the
        // retired guard `schema_version > 0 && model_present`.
        // ---------------------------------------------------------------
        transition AuthorizeSessionMetadataPersist {
            on input AuthorizeSessionMetadataPersist {
                schema_version,
                model_present,
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && schema_version > 0
                && model_present == true
            }
            update {}
            to Ready
            emit SessionMetadataPersistAuthorized
        }

        // ---------------------------------------------------------------
        // AuthorizeSessionBuildStatePersist — admit a build-state persist iff
        // its mob-tool authority context is absent or is the generated
        // authority kind. Ported verbatim from the retired guard
        // `mob_tool_authority_context_present == false
        //  || mob_tool_authority_context_generated == true`.
        // ---------------------------------------------------------------
        transition AuthorizeSessionBuildStatePersist {
            on input AuthorizeSessionBuildStatePersist {
                mob_tool_authority_context_present,
                mob_tool_authority_context_generated,
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (
                    mob_tool_authority_context_present == false
                    || mob_tool_authority_context_generated == true
                )
            }
            update {}
            to Ready
            emit SessionBuildStatePersistAuthorized
        }

        // ---------------------------------------------------------------
        // RestoreSessionBuildState — the recovery half of the build-state
        // fact. Ported verbatim from the retired guard, which authorized any
        // persisted build-state snapshot (`Ready`-only guard).
        // ---------------------------------------------------------------
        transition RestoreSessionBuildState {
            on input RestoreSessionBuildState
            guard { self.lifecycle_phase == Phase::Ready }
            update {}
            to Ready
            emit SessionBuildStateRestoreAuthorized
        }

        // ===============================================================
        // Pending-continuation region (folded from the retired
        // PendingContinuationAdmissionMachine). Both transitions read only the
        // typed RAW observations carried on the input and resolve the
        // disposition via `has_effective_pending_boundary`. The shell mirrors
        // the emitted disposition (and the public terminal witness) onto its
        // run-pending / start-turn-disposition path and decides nothing.
        // ===============================================================

        transition ResolvePendingContinuationWithBoundary {
            on input ResolvePendingContinuation {
                session_tail,
                staged_tool_result_count
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && has_effective_pending_boundary(session_tail, staged_tool_result_count)
            }
            update {}
            to Ready
            emit PendingContinuationResolved {
                disposition: PendingContinuationDisposition::RunPending
            }
        }

        transition ResolvePendingContinuationWithoutBoundary {
            on input ResolvePendingContinuation {
                session_tail,
                staged_tool_result_count
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && has_effective_pending_boundary(session_tail, staged_tool_result_count) == false
            }
            update {}
            to Ready
            emit PendingContinuationResolved {
                disposition: PendingContinuationDisposition::NoPendingBoundary
            }
            emit PendingContinuationPublicTerminalResolved {
                terminal: PendingContinuationPublicTerminal::NoPendingBoundary
            }
        }

        // ===============================================================
        // Resume-override-admission region. Reject transitions are guarded in
        // the shell's first-match-wins precedence order: each lower-priority
        // reject only fires when every higher-priority reject condition is
        // false. The three accept transitions split on the provider selection.
        // ===============================================================

        // Reject (priority 1): provider override without a model override.
        transition AuthorizeSessionResumeOverridesRejectProviderRequiresModel {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_reject_provider_requires_model(
                    provider_override_present,
                    model_override_present
                )
            }
            update {}
            to Ready
            emit SessionResumeOverridesRejected {
                reason: ResumeOverrideRejection::ProviderRequiresModel
            }
        }

        // Reject (priority 2): build-only overrides after the first turn started.
        transition AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_reject_provider_requires_model(
                    provider_override_present,
                    model_override_present
                ) == false
                && resume_reject_build_only_after_first_turn(
                    has_build_only_overrides,
                    first_turn_phase
                )
            }
            update {}
            to Ready
            emit SessionResumeOverridesRejected {
                reason: ResumeOverrideRejection::BuildOnlyAfterFirstTurn
            }
        }

        // Accept (provider recomputed from a model-only change) without an
        // exact server override: clears stored provider + self-hosted binding;
        // provider_overridden is true.
        transition AuthorizeSessionResumeOverridesAcceptRecomputeProvider {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_overrides_admissible(
                    provider_override_present,
                    model_override_present,
                    has_build_only_overrides,
                    first_turn_phase
                )
                && resume_provider_recompute_from_model(
                    model_override_present,
                    provider_override_present
                )
                && self_hosted_server_override_present == false
            }
            update {}
            to Ready
            emit SessionResumeOverridesAuthorized {
                provider_selection: ResumeProviderSelection::RecomputeFromModel,
                self_hosted_selection: ResumeSelfHostedSelection::Clear,
                provider_overridden: true
            }
        }

        // Accept a model-only provider recompute while preserving the caller's
        // exact self-hosted server route for downstream registry validation.
        transition AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_overrides_admissible(
                    provider_override_present,
                    model_override_present,
                    has_build_only_overrides,
                    first_turn_phase
                )
                && resume_provider_recompute_from_model(
                    model_override_present,
                    provider_override_present
                )
                && self_hosted_server_override_present
            }
            update {}
            to Ready
            emit SessionResumeOverridesAuthorized {
                provider_selection: ResumeProviderSelection::RecomputeFromModel,
                self_hosted_selection: ResumeSelfHostedSelection::UseOverride,
                provider_overridden: true
            }
        }

        // Accept (explicit provider override): use the override; self-hosted is
        // cleared because a provider override always rides a model override;
        // provider_overridden is true.
        transition AuthorizeSessionResumeOverridesAcceptUseOverride {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_overrides_admissible(
                    provider_override_present,
                    model_override_present,
                    has_build_only_overrides,
                    first_turn_phase
                )
                && resume_provider_recompute_from_model(
                    model_override_present,
                    provider_override_present
                ) == false
                && provider_override_present
                && self_hosted_server_override_present == false
            }
            update {}
            to Ready
            emit SessionResumeOverridesAuthorized {
                provider_selection: ResumeProviderSelection::UseOverride,
                self_hosted_selection: ResumeSelfHostedSelection::Clear,
                provider_overridden: true
            }
        }

        // Accept an explicit provider/model pair together with an exact
        // self-hosted server route for downstream registry validation.
        transition AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_overrides_admissible(
                    provider_override_present,
                    model_override_present,
                    has_build_only_overrides,
                    first_turn_phase
                )
                && resume_provider_recompute_from_model(
                    model_override_present,
                    provider_override_present
                ) == false
                && provider_override_present
                && self_hosted_server_override_present
            }
            update {}
            to Ready
            emit SessionResumeOverridesAuthorized {
                provider_selection: ResumeProviderSelection::UseOverride,
                self_hosted_selection: ResumeSelfHostedSelection::UseOverride,
                provider_overridden: true
            }
        }

        // Accept (retain stored provider): no provider override and not a
        // model-only recompute. self-hosted retained iff the model is unchanged;
        // provider_overridden iff the model changed.
        transition AuthorizeSessionResumeOverridesAcceptRetainStored {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_overrides_admissible(
                    provider_override_present,
                    model_override_present,
                    has_build_only_overrides,
                    first_turn_phase
                )
                && resume_provider_recompute_from_model(
                    model_override_present,
                    provider_override_present
                ) == false
                && provider_override_present == false
                && self_hosted_server_override_present == false
            }
            update {}
            to Ready
            emit SessionResumeOverridesAuthorized {
                provider_selection: ResumeProviderSelection::UseStored,
                self_hosted_selection: ResumeSelfHostedSelection::Retain,
                provider_overridden: false
            }
        }

        // Accept a route-only recovery override (or any retained-provider
        // recovery carrying one) and select the exact caller route.
        transition AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride {
            on input AuthorizeSessionResumeOverrides {
                provider_override_present,
                model_override_present,
                self_hosted_server_override_present,
                has_build_only_overrides,
                first_turn_phase
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && resume_overrides_admissible(
                    provider_override_present,
                    model_override_present,
                    has_build_only_overrides,
                    first_turn_phase
                )
                && resume_provider_recompute_from_model(
                    model_override_present,
                    provider_override_present
                ) == false
                && provider_override_present == false
                && self_hosted_server_override_present
            }
            update {}
            to Ready
            emit SessionResumeOverridesAuthorized {
                provider_selection: ResumeProviderSelection::UseStored,
                self_hosted_selection: ResumeSelfHostedSelection::UseOverride,
                provider_overridden: false
            }
        }

        // ---------------------------------------------------------------
        // ClassifyLiveSessionAuthority — live-vs-durable session-document
        // authority reconciliation. The session-store shell extracts four pure
        // boolean divergence observations; THIS machine owns the verdict, the
        // precedence (archived > uncommitted transcript > stored
        // transcript-revision), and the typed reason.
        //
        //   all four false                       -> LiveAuthoritative
        //   stored_is_archived                   -> Durable / StoredArchived
        //   live_has_uncommitted_transcript      -> Durable / LiveUncommittedTranscript
        //   stored_transcript_diverged           -> Durable / StoredTranscriptRevisionDiverged
        //
        // The four Durable guards are mutually exclusive and, with the Live
        // guard, total over the boolean cube. Stateless self-loop in Ready.
        // ---------------------------------------------------------------
        transition ClassifyLiveSessionAuthorityLive {
            on input ClassifyLiveSessionAuthority {
                stored_transcript_diverged,
                live_has_uncommitted_transcript,
                stored_is_archived
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && stored_transcript_diverged == false
                && live_has_uncommitted_transcript == false
                && stored_is_archived == false
            }
            update {}
            to Ready
            emit LiveSessionAuthorityClassified {
                authority: LiveSessionAuthorityKind::LiveAuthoritative,
                reason: LiveSessionAuthorityReason::StoredArchived
            }
        }

        transition ClassifyLiveSessionAuthorityDurableArchived {
            on input ClassifyLiveSessionAuthority {
                stored_transcript_diverged,
                live_has_uncommitted_transcript,
                stored_is_archived
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && stored_is_archived == true
            }
            update {}
            to Ready
            emit LiveSessionAuthorityClassified {
                authority: LiveSessionAuthorityKind::DurableAuthoritative,
                reason: LiveSessionAuthorityReason::StoredArchived
            }
        }

        transition ClassifyLiveSessionAuthorityDurableUncommitted {
            on input ClassifyLiveSessionAuthority {
                stored_transcript_diverged,
                live_has_uncommitted_transcript,
                stored_is_archived
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && stored_is_archived == false
                && live_has_uncommitted_transcript == true
            }
            update {}
            to Ready
            emit LiveSessionAuthorityClassified {
                authority: LiveSessionAuthorityKind::DurableAuthoritative,
                reason: LiveSessionAuthorityReason::LiveUncommittedTranscript
            }
        }

        transition ClassifyLiveSessionAuthorityDurableRevision {
            on input ClassifyLiveSessionAuthority {
                stored_transcript_diverged,
                live_has_uncommitted_transcript,
                stored_is_archived
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && stored_is_archived == false
                && live_has_uncommitted_transcript == false
                && stored_transcript_diverged == true
            }
            update {}
            to Ready
            emit LiveSessionAuthorityClassified {
                authority: LiveSessionAuthorityKind::DurableAuthoritative,
                reason: LiveSessionAuthorityReason::StoredTranscriptRevisionDiverged
            }
        }

        // ===============================================================
        // Recovery-source-projection region (KEYSTONE). Both transitions read
        // typed store/runtime observations and resolve the recoverable
        // verdict via `store_projection_can_recover_authority`. The verdict is
        // total over the boolean cube, so it is emitted on both branches; the
        // shell mirrors `recoverable` onto its load fallback and decides
        // nothing. Fails closed.
        // ===============================================================

        transition RecoverSessionFromStoreAuthorized {
            on input RecoverSessionFromStore {
                session_id,
                has_metadata,
                has_build_state,
                runtime_projection_quarantined
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && store_projection_can_recover_authority(
                    has_metadata,
                    has_build_state,
                    runtime_projection_quarantined
                )
            }
            update {}
            to Ready
            emit SessionStoreRecoverySourceResolved { recoverable: true }
        }

        transition RecoverSessionFromStoreUnrecoverable {
            on input RecoverSessionFromStore {
                session_id,
                has_metadata,
                has_build_state,
                runtime_projection_quarantined
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && store_projection_can_recover_authority(
                    has_metadata,
                    has_build_state,
                    runtime_projection_quarantined
                ) == false
            }
            update {}
            to Ready
            emit SessionStoreRecoverySourceResolved { recoverable: false }
        }

        // ===============================================================
        // Durable-tail classification region. Total and disjoint over the
        // observation. A verified descendant is either a verified strict
        // descendant (the row extends the authority's exact message prefix)
        // or a verified rewrite descendant (store-proven rewrite occurrences
        // bridge the authority to the row); both pass the same shape checks.
        //   Completed:  verified descendant, single run, EndTurn, no
        //               dangling calls, no orphan results, nothing after
        //               the terminal, and no run cursor.
        //   Repairable: verified descendant, single run, coherent (no
        //               orphans, nothing after the terminal), NO dangling
        //               calls, stopped at ToolUse or with no recorded
        //               terminal. A dangling tool_use proves intent, not
        //               execution: its external side effect may have fired
        //               before the crash, so no tail carrying one may be
        //               auto-closed and resumed.
        //   Continuable: the Repairable shape with a run cursor that agrees
        //               with the transcript and whose bound inputs are all
        //               still open: a durable session's open run at a
        //               committed round. It continues; it is never closed.
        //               A Repairable shape whose agreeing cursor's inputs
        //               are already settled stays Repairable, and a cursor
        //               never upgrades any other shape.
        //   No run rows: a tail with no assistant message and no tool
        //               result (a round's first commit whose message only
        //               the cursor holds, or a closing save before any
        //               assistant row, possibly with no new row) carries no
        //               run id. On a strict continuation the store-issued
        //               provisional binding of the exact physical head
        //               attributes it; on a rewrite descendant only an
        //               agreeing cursor does. Attributed, it takes the
        //               Repairable or Continuable arm like a single-run
        //               tail.
        //   Ambiguous:  everything else (explicit negation of the above —
        //               non-descendant relations, an unattributed tail
        //               (zero or multiple run ids, or no run rows on a
        //               rewrite without an agreeing cursor), orphan
        //               results, content after the terminal, Other stop
        //               shapes, ANY dangling tool_use call, a cursor that
        //               disagrees with the transcript, or a cursor on an
        //               EndTurn shape: a run's final save clears it).
        //               Rewrite rows carry no run identity, so a rewrite
        //               descendant whose live tail holds no run-stamped
        //               message and no agreeing cursor is held here too.
        // No class authorizes discarding; Ambiguous is held intact. For a
        // dangling call that means held for reconciliation: readable, never
        // executed against, until an idempotency/reconciliation witness or
        // an operator verb clears it.
        // ===============================================================

        transition ClassifyDurableTailCompleted {
            on input ClassifyDurableTail {
                session_id,
                candidate_id,
                relation,
                run_id_cardinality,
                terminal_stop_reason,
                dangling_tool_use_count,
                orphan_tool_result_count,
                messages_after_terminal,
                run_cursor,
                cursor_inputs_open
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (relation == DurableHeadRelation::VerifiedStrictDescendant
                    || relation == DurableHeadRelation::VerifiedRewriteDescendant)
                && run_id_cardinality == RunIdCardinality::SingleRunId
                && terminal_stop_reason == DurableTailStopReason::EndTurn
                && dangling_tool_use_count == 0
                && orphan_tool_result_count == 0
                && messages_after_terminal == false
                && run_cursor == DurableTailRunCursor::Absent
            }
            update {}
            to Ready
            emit DurableTailClassified {
                candidate_id: candidate_id,
                class: DurableTailRecoveryClass::CompletedCandidate
            }
        }

        transition ClassifyDurableTailRepairable {
            on input ClassifyDurableTail {
                session_id,
                candidate_id,
                relation,
                run_id_cardinality,
                terminal_stop_reason,
                dangling_tool_use_count,
                orphan_tool_result_count,
                messages_after_terminal,
                run_cursor,
                cursor_inputs_open
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (relation == DurableHeadRelation::VerifiedStrictDescendant
                    || relation == DurableHeadRelation::VerifiedRewriteDescendant)
                && (run_id_cardinality == RunIdCardinality::SingleRunId
                    || (run_id_cardinality == RunIdCardinality::NoRunRows
                        && terminal_stop_reason == DurableTailStopReason::Absent
                        && (relation == DurableHeadRelation::VerifiedStrictDescendant
                            || run_cursor == DurableTailRunCursor::Agrees)))
                && dangling_tool_use_count == 0
                && orphan_tool_result_count == 0
                && messages_after_terminal == false
                && (terminal_stop_reason == DurableTailStopReason::ToolUse
                    || terminal_stop_reason == DurableTailStopReason::Absent)
                && (run_cursor == DurableTailRunCursor::Absent
                    || (run_cursor == DurableTailRunCursor::Agrees
                        && cursor_inputs_open == false))
            }
            update {}
            to Ready
            emit DurableTailClassified {
                candidate_id: candidate_id,
                class: DurableTailRecoveryClass::InterruptedRepairableCandidate
            }
        }

        transition ClassifyDurableTailContinuable {
            on input ClassifyDurableTail {
                session_id,
                candidate_id,
                relation,
                run_id_cardinality,
                terminal_stop_reason,
                dangling_tool_use_count,
                orphan_tool_result_count,
                messages_after_terminal,
                run_cursor,
                cursor_inputs_open
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (relation == DurableHeadRelation::VerifiedStrictDescendant
                    || relation == DurableHeadRelation::VerifiedRewriteDescendant)
                && (run_id_cardinality == RunIdCardinality::SingleRunId
                    || (run_id_cardinality == RunIdCardinality::NoRunRows
                        && terminal_stop_reason == DurableTailStopReason::Absent
                        && (relation == DurableHeadRelation::VerifiedStrictDescendant
                            || run_cursor == DurableTailRunCursor::Agrees)))
                && dangling_tool_use_count == 0
                && orphan_tool_result_count == 0
                && messages_after_terminal == false
                && (terminal_stop_reason == DurableTailStopReason::ToolUse
                    || terminal_stop_reason == DurableTailStopReason::Absent)
                && run_cursor == DurableTailRunCursor::Agrees
                && cursor_inputs_open == true
            }
            update {}
            to Ready
            emit DurableTailClassified {
                candidate_id: candidate_id,
                class: DurableTailRecoveryClass::ContinuableCandidate
            }
        }

        transition ClassifyDurableTailAmbiguous {
            on input ClassifyDurableTail {
                session_id,
                candidate_id,
                relation,
                run_id_cardinality,
                terminal_stop_reason,
                dangling_tool_use_count,
                orphan_tool_result_count,
                messages_after_terminal,
                run_cursor,
                cursor_inputs_open
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && ((relation != DurableHeadRelation::VerifiedStrictDescendant
                        && relation != DurableHeadRelation::VerifiedRewriteDescendant)
                    || !(run_id_cardinality == RunIdCardinality::SingleRunId
                        || (run_id_cardinality == RunIdCardinality::NoRunRows
                            && terminal_stop_reason == DurableTailStopReason::Absent
                            && (relation == DurableHeadRelation::VerifiedStrictDescendant
                                || run_cursor == DurableTailRunCursor::Agrees)))
                    || orphan_tool_result_count != 0
                    || messages_after_terminal == true
                    || terminal_stop_reason == DurableTailStopReason::Other
                    || dangling_tool_use_count != 0
                    || run_cursor == DurableTailRunCursor::Disagrees
                    || (terminal_stop_reason == DurableTailStopReason::EndTurn
                        && run_cursor != DurableTailRunCursor::Absent))
            }
            update {}
            to Ready
            emit DurableTailClassified {
                candidate_id: candidate_id,
                class: DurableTailRecoveryClass::Ambiguous
            }
        }

        // ===============================================================
        // Runtime-checkpoint projection region. Total over the canonical
        // lifecycle-terminal state: Active projects, while Archived is an
        // absorbing no-op even when a delayed teardown still holds valid
        // committed runtime checkpoint bytes.
        // ===============================================================

        transition ResolveRuntimeCheckpointProjectionActive {
            on input ResolveRuntimeCheckpointProjection { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_lifecycle_terminal.get_cloned(session_id).get("value")
                    == SessionDocumentLifecycle::Active
            }
            update {}
            to Ready
            emit RuntimeCheckpointProjectionResolved {
                disposition: RuntimeCheckpointProjectionDisposition::Project
            }
        }

        transition ResolveRuntimeCheckpointProjectionArchived {
            on input ResolveRuntimeCheckpointProjection { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_lifecycle_terminal.get_cloned(session_id).get("value")
                    == SessionDocumentLifecycle::Archived
            }
            update {}
            to Ready
            emit RuntimeCheckpointProjectionResolved {
                disposition: RuntimeCheckpointProjectionDisposition::IgnoreArchived
            }
        }

        // ===============================================================
        // ===============================================================
        // Session-document lifecycle merge. Total over the two observed
        // lifecycle facts: Archived on EITHER verified document is absorbing;
        // only when neither document is archived does the selected authority's
        // lifecycle stand. The shell mirrors the verdict and decides nothing.
        // ===============================================================

        transition ResolveSessionDocumentLifecycleMergeArchivedAbsorbing {
            on input ResolveSessionDocumentLifecycleMerge {
                session_id,
                authority_archived,
                candidate_archived
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (authority_archived == true || candidate_archived == true)
            }
            update {}
            to Ready
            emit SessionDocumentLifecycleMergeResolved {
                merge: SessionDocumentLifecycleMerge::CarryArchived
            }
        }

        transition ResolveSessionDocumentLifecycleMergeAuthority {
            on input ResolveSessionDocumentLifecycleMerge {
                session_id,
                authority_archived,
                candidate_archived
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && authority_archived == false
                && candidate_archived == false
            }
            update {}
            to Ready
            emit SessionDocumentLifecycleMergeResolved {
                merge: SessionDocumentLifecycleMerge::CarryAuthority
            }
        }
        // Apply-pending-tool-results region. The transition reads the consumed
        // result count and authorizes the apply, emitting `applied_count` equal
        // to `result_count` (vacuous-accept, mirroring the staging-side
        // StageSessionToolResults shape). The shell mirrors `applied_count`
        // onto its `agent.apply_pending_tool_results` call and decides nothing.
        // ===============================================================

        transition ApplyPendingToolResults {
            on input ApplyPendingToolResults {
                session_id,
                result_count
            }
            guard { self.lifecycle_phase == Phase::Ready }
            update {}
            to Ready
            emit SessionToolResultsApplied {
                session_id: session_id,
                applied_count: result_count
            }
        }

        // ===============================================================
        // Transcript-edit region. Each transition reads the typed
        // `TranscriptEditKind` directive and authorizes the commit, echoing the
        // kind so the shell routes to the correct persist handler. The shell
        // mirrors `success` onto its persist path and decides nothing.
        // ===============================================================

        transition TranscriptEditFork {
            on input TranscriptEdit {
                session_id,
                fork_or_rewrite_directive
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && fork_or_rewrite_directive == TranscriptEditKind::Fork
            }
            update {}
            to Ready
            emit TranscriptRewriteCommitted {
                kind: TranscriptEditKind::Fork,
                success: true
            }
        }

        transition TranscriptEditRewrite {
            on input TranscriptEdit {
                session_id,
                fork_or_rewrite_directive
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && fork_or_rewrite_directive == TranscriptEditKind::Rewrite
            }
            update {}
            to Ready
            emit TranscriptRewriteCommitted {
                kind: TranscriptEditKind::Rewrite,
                success: true
            }
        }

        // ===============================================================
        // Lifecycle-terminal region (LUC-524 R004 fold). The recover
        // transition adopts the canonical current archived-ness into the
        // machine-owned registry; the two archive transitions decide the
        // disposition and the realization action vector from that
        // machine-owned terminal state. The Archive guards read the
        // machine's own map — a drive against an unseeded session id fails
        // closed at the generated accessor, so the shell MUST recover-seed
        // before driving the archive input.
        // ===============================================================

        transition RecoverSessionLifecycleTerminal {
            on input RecoverSessionLifecycleTerminal { session_id, terminal }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (terminal == SessionDocumentLifecycle::Active
                    || terminal == SessionDocumentLifecycle::Archived)
            }
            update {
                self.session_lifecycle_terminal.insert(session_id, terminal);
            }
            to Ready
            emit SessionLifecycleTerminalRecovered
        }

        transition ReviveArchivedSessionDocument {
            on input ReviveArchivedSessionDocument { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_lifecycle_terminal.get_cloned(session_id).get("value")
                    == SessionDocumentLifecycle::Archived
            }
            update {
                self.session_lifecycle_terminal
                    .insert(session_id, SessionDocumentLifecycle::Active);
            }
            to Ready
            emit SessionRevivalResolved
        }

        // Archive from Active: the only transition that moves the document
        // lifecycle to Archived. The action vector instructs the shell to
        // commit the durable document iff a durable snapshot exists, and to
        // retire the runtime iff the archive is runtime-backed and the
        // runtime actually knows the session.
        transition ArchiveSessionDocumentActive {
            on input ArchiveSessionDocument {
                session_id,
                runtime_backed,
                durable_document_present,
                runtime_observation
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_lifecycle_terminal.get_cloned(session_id).get("value")
                    == SessionDocumentLifecycle::Active
            }
            update {
                self.session_lifecycle_terminal
                    .insert(session_id, SessionDocumentLifecycle::Archived);
            }
            to Ready
            emit SessionArchiveResolved {
                disposition: SessionArchiveDisposition::Archive,
                write_document: durable_document_present,
                retire_runtime: archive_should_retire_runtime(
                    runtime_backed,
                    durable_document_present,
                    runtime_observation)
            }
        }

        // Idempotent re-archive of a QUIESCENT archived document (no
        // registered runtime): explicit AlreadyArchived verdict with an
        // empty action vector. The surface contract maps this verdict to
        // its existing NotFound error.
        transition ArchiveSessionDocumentAlreadyArchived {
            on input ArchiveSessionDocument {
                session_id,
                runtime_backed,
                durable_document_present,
                runtime_observation
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_lifecycle_terminal.get_cloned(session_id).get("value")
                    == SessionDocumentLifecycle::Archived
            }
            guard "runtime_quiescent" {
                runtime_observation != SessionArchiveRuntimeObservation::RetirementRequired
            }
            update {}
            to Ready
            emit SessionArchiveResolved {
                disposition: SessionArchiveDisposition::AlreadyArchived,
                write_document: false,
                retire_runtime: false
            }
        }

        // Retry convergence (ask 21b): an archived document with a STILL
        // REGISTERED runtime is the partial state left by an archive whose
        // document commit landed but whose runtime retire failed (the
        // realization order is document-first by design). The machine owns
        // the convergence: re-archive completes the retire (no document
        // rewrite) instead of resolving AlreadyArchived — which mapped to
        // NotFound and made the partial state permanently unrecoverable
        // (never-run mob members stranded in `retiring` forever).
        transition ArchiveSessionDocumentCompleteRetire {
            on input ArchiveSessionDocument {
                session_id,
                runtime_backed,
                durable_document_present,
                runtime_observation
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_lifecycle_terminal.get_cloned(session_id).get("value")
                    == SessionDocumentLifecycle::Archived
            }
            guard "runtime_residue" {
                runtime_observation == SessionArchiveRuntimeObservation::RetirementRequired
            }
            update {}
            to Ready
            emit SessionArchiveResolved {
                disposition: SessionArchiveDisposition::Archive,
                write_document: false,
                retire_runtime: true
            }
        }

        // ===============================================================
        // Operator-instruction region. The shell recovers a session before
        // every operation; every arm below reads the recovered state
        // strictly and decides from it. Revision order is decided per slot
        // for session-owned writes; a mob-owned target takes a whole
        // snapshot by generation alone, so a rebind never reconciles two
        // revision spaces. A mob-owned target belongs to its mob until the
        // mob releases it. The slot limit and the active budget hold for
        // every recorded target. Nothing here wakes a session or applies
        // inside a running turn: a fresh run start and a fold at a run's
        // first request are the only application points.
        // ===============================================================

        transition RecoverSessionInstructionState {
            on input RecoverSessionInstructionState {
                session_id,
                owner,
                owner_mob,
                target_generation,
                entry_sequence
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (owner != InstructionTargetOwner::Unowned || target_generation == 0)
                && ((owner == InstructionTargetOwner::Mob && owner_mob != "")
                    || (owner != InstructionTargetOwner::Mob && owner_mob == ""))
            }
            update {
                self.session_instruction_owner.insert(session_id, owner);
                self.session_instruction_owner_mob.insert(session_id, owner_mob);
                self.session_instruction_target_generation.insert(session_id, target_generation);
                self.session_instruction_target_revision.insert(session_id, EmptyMap);
                self.session_instruction_target_effect.insert(session_id, EmptyMap);
                self.session_instruction_target_digest.insert(session_id, EmptyMap);
                self.session_instruction_target_bytes.insert(session_id, EmptyMap);
                self.session_instruction_effective_revision.insert(session_id, EmptyMap);
                self.session_instruction_effective_effect.insert(session_id, EmptyMap);
                self.session_instruction_effective_digest.insert(session_id, EmptyMap);
                self.session_instruction_effective_bytes.insert(session_id, EmptyMap);
                self.session_instruction_effective_generation.insert(session_id, 0);
                self.session_instruction_entry_sequence.insert(session_id, entry_sequence);
            }
            to Ready
            emit SessionInstructionStateRecovered
        }

        // The recorded target, after its owner: an unowned target is empty,
        // and a recorded one is well formed, within the slot limit and the
        // active budget.
        transition RecoverSessionInstructionTarget {
            on input RecoverSessionInstructionTarget {
                session_id,
                revision,
                effect,
                digest,
                bytes
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && (self.session_instruction_owner.get_cloned(session_id).get("value")
                        != InstructionTargetOwner::Unowned
                    || instruction_slot_set_empty(revision))
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision)
                && 1048576 >= session_document_instruction_active_bytes(effect, bytes)
            }
            update {
                self.session_instruction_target_revision.insert(session_id, revision);
                self.session_instruction_target_effect.insert(session_id, effect);
                self.session_instruction_target_digest.insert(session_id, digest);
                self.session_instruction_target_bytes.insert(session_id, bytes);
            }
            to Ready
            emit SessionInstructionStateRecovered
        }

        // The slots in effect and the generation they realize, after the
        // owner: an Active slot was put there by an entry, and the
        // entry-sequence high-water becomes the later of the recorded one
        // and the session's last entry row. The slots in effect are Active
        // slots only, as an application leaves them: a projection holding a
        // revoked slot in effect is torn.
        transition RecoverSessionInstructionEffective {
            on input RecoverSessionInstructionEffective {
                session_id,
                revision,
                effect,
                digest,
                bytes,
                generation,
                last_entry_sequence
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_entry_sequence.contains_key(session_id)
                && (last_entry_sequence >= 1
                    || self.session_instruction_entry_sequence.get_cloned(session_id).get("value") >= 1
                    || for_all(slot in effect.keys(),
                        effect.get_cloned(slot).get("value") != InstructionEffect::Active))
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && for_all(slot in effect.keys(),
                    effect.get_cloned(slot).get("value") == InstructionEffect::Active)
                && 1048576 >= session_document_instruction_active_bytes(effect, bytes)
            }
            update {
                self.session_instruction_effective_revision.insert(session_id, revision);
                self.session_instruction_effective_effect.insert(session_id, effect);
                self.session_instruction_effective_digest.insert(session_id, digest);
                self.session_instruction_effective_bytes.insert(session_id, bytes);
                self.session_instruction_effective_generation.insert(session_id, generation);
                self.session_instruction_entry_sequence.insert(
                    session_id,
                    if last_entry_sequence
                        > self.session_instruction_entry_sequence.get_cloned(session_id).get("value")
                    {
                        last_entry_sequence
                    } else {
                        self.session_instruction_entry_sequence.get_cloned(session_id).get("value")
                    });
            }
            to Ready
            emit SessionInstructionStateRecovered
        }

        // A snapshot above the recorded generation, into an unowned target
        // or from the mob that owns it, within the slot limit and the active
        // budget, replaces the target and makes that mob its owner;
        // recording applies nothing.
        transition RecordInstructionTargetAdvance {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && mob_id != ""
                && generation
                    > self.session_instruction_target_generation.get_cloned(session_id).get("value")
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision)
            }
            guard "within_budget" {
                1048576 >= session_document_instruction_active_bytes(effect, bytes)
            }
            guard "owning_mob" {
                self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Unowned
                || (self.session_instruction_owner.get_cloned(session_id).get("value")
                        == InstructionTargetOwner::Mob
                    && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                        == mob_id)
            }
            update {
                self.session_instruction_owner.insert(session_id, InstructionTargetOwner::Mob);
                self.session_instruction_owner_mob.insert(session_id, mob_id);
                self.session_instruction_target_generation.insert(session_id, generation);
                self.session_instruction_target_revision.insert(session_id, revision);
                self.session_instruction_target_effect.insert(session_id, effect);
                self.session_instruction_target_digest.insert(session_id, digest);
                self.session_instruction_target_bytes.insert(session_id, bytes);
            }
            to Ready
            emit InstructionTargetRecorded {
                generation: generation,
                outcome: InstructionWriteOutcome::Recorded
            }
        }

        // The same snapshot over the active budget records nothing.
        transition RecordInstructionTargetActiveBudgetExceeded {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && mob_id != ""
                && generation
                    > self.session_instruction_target_generation.get_cloned(session_id).get("value")
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision)
                && session_document_instruction_active_bytes(effect, bytes) > 1048576
                && (self.session_instruction_owner.get_cloned(session_id).get("value")
                        == InstructionTargetOwner::Unowned
                    || (self.session_instruction_owner.get_cloned(session_id).get("value")
                            == InstructionTargetOwner::Mob
                        && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                            == mob_id))
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::ActiveSetBudgetExceeded
            }
        }

        // The same snapshot over the slot limit records nothing, whatever
        // its bodies weigh.
        transition RecordInstructionTargetSlotLimitExceeded {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && mob_id != ""
                && generation
                    > self.session_instruction_target_generation.get_cloned(session_id).get("value")
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision) == false
                && (self.session_instruction_owner.get_cloned(session_id).get("value")
                        == InstructionTargetOwner::Unowned
                    || (self.session_instruction_owner.get_cloned(session_id).get("value")
                            == InstructionTargetOwner::Mob
                        && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                            == mob_id))
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::SlotLimitExceeded
            }
        }

        // A repeated delivery from the owning mob at or below the recorded
        // generation (a resumed fan-out, a retry) answers "already recorded"
        // and writes nothing.
        transition RecordInstructionTargetAlreadyRecorded {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Mob
                && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                    == mob_id
                && generation
                    <= self.session_instruction_target_generation.get_cloned(session_id).get("value")
            }
            update {}
            to Ready
            emit InstructionTargetRecorded {
                generation: self.session_instruction_target_generation.get_cloned(session_id).get("value"),
                outcome: InstructionWriteOutcome::Duplicate
            }
        }

        // A session-owned target of a session no mob seated as a member's
        // takes no mob snapshot: its host's writes stay its own.
        transition RecordInstructionTargetOwnedBySession {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Session
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedBySession
            }
        }

        // An attach: a member's session whose own host wrote its target
        // before a mob seated it (a member's session takes no host write
        // after that) hands the target to the member's mob at the mob's
        // first snapshot. In one step the mob owns the target and the
        // snapshot replaces it, within the slot limit and the active budget;
        // what the host had in effect is revoked at the next fresh run start
        // unless the snapshot keeps it. The target generation counted the
        // host's writes, so only the snapshot's own generation is checked.
        transition RecordInstructionTargetAdopt {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && mob_id != ""
                && generation >= 1
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision)
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Session
            }
            guard "within_budget" {
                1048576 >= session_document_instruction_active_bytes(effect, bytes)
            }
            guard "member_session" { member_bound == true }
            update {
                self.session_instruction_owner.insert(session_id, InstructionTargetOwner::Mob);
                self.session_instruction_owner_mob.insert(session_id, mob_id);
                self.session_instruction_target_generation.insert(session_id, generation);
                self.session_instruction_target_revision.insert(session_id, revision);
                self.session_instruction_target_effect.insert(session_id, effect);
                self.session_instruction_target_digest.insert(session_id, digest);
                self.session_instruction_target_bytes.insert(session_id, bytes);
            }
            to Ready
            emit InstructionTargetRecorded {
                generation: generation,
                outcome: InstructionWriteOutcome::Recorded
            }
        }

        // The same takeover over the active budget changes nothing.
        transition RecordInstructionTargetAdoptActiveBudgetExceeded {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && mob_id != ""
                && generation >= 1
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision)
                && session_document_instruction_active_bytes(effect, bytes) > 1048576
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Session
            }
            guard "member_session" { member_bound == true }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::ActiveSetBudgetExceeded
            }
        }

        // The same takeover over the slot limit changes nothing, whatever
        // its bodies weigh.
        transition RecordInstructionTargetAdoptSlotLimitExceeded {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && mob_id != ""
                && generation >= 1
                && instruction_slot_maps_consistent(revision, effect, digest, bytes)
                && instruction_slot_count_within_limit(revision) == false
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Session
            }
            guard "member_session" { member_bound == true }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::SlotLimitExceeded
            }
        }

        // A target another mob owns takes no snapshot until that mob
        // releases it.
        transition RecordInstructionTargetOwnedByOtherMob {
            on input RecordInstructionTarget {
                session_id,
                mob_id,
                generation,
                revision,
                effect,
                digest,
                bytes,
                member_bound
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Mob
                && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                    != mob_id
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedByOtherMob
            }
        }

        // A session-owned write of a slot the target does not hold yet,
        // within the slot limit and the active budget.
        transition SetSessionInstructionNew {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot) == false
                && effect == InstructionEffect::Active
                && digest != ""
                && revision >= 1
                && 64
                    > self.session_instruction_target_revision.get_cloned(session_id).get("value")
                        .len()
            }
            guard "within_budget" {
                1048576
                    >= session_document_instruction_active_bytes(
                        session_document_instruction_slot_after_set(
                            self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                            slot,
                            effect),
                        session_document_instruction_slot_after_set(
                            self.session_instruction_target_bytes.get_cloned(session_id).get("value"),
                            slot,
                            body_bytes))
            }
            guard "not_a_member_session" { member_bound == false }
            update {
                self.session_instruction_owner.insert(session_id, InstructionTargetOwner::Session);
                self.session_instruction_target_generation.insert(
                    session_id,
                    self.session_instruction_target_generation.get_cloned(session_id).get("value") + 1);
                self.session_instruction_target_revision.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_revision.get_cloned(session_id).get("value"),
                        slot,
                        revision));
                self.session_instruction_target_effect.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        slot,
                        effect));
                self.session_instruction_target_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_digest.get_cloned(session_id).get("value"),
                        slot,
                        digest));
                self.session_instruction_target_bytes.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_bytes.get_cloned(session_id).get("value"),
                        slot,
                        body_bytes));
            }
            to Ready
            emit InstructionTargetRecorded {
                generation: self.session_instruction_target_generation.get_cloned(session_id).get("value"),
                outcome: InstructionWriteOutcome::Recorded
            }
        }

        // A higher revision supersedes the slot's record within the active
        // budget; a revoke is a revision whose effect is Absent, whose digest
        // is empty and whose body has no bytes.
        transition SetSessionInstructionAdvance {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot)
                && ((effect == InstructionEffect::Active && digest != "")
                    || (effect == InstructionEffect::Absent && digest == "" && body_bytes == 0))
            }
            guard "within_budget" {
                1048576
                    >= session_document_instruction_active_bytes(
                        session_document_instruction_slot_after_set(
                            self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                            slot,
                            effect),
                        session_document_instruction_slot_after_set(
                            self.session_instruction_target_bytes.get_cloned(session_id).get("value"),
                            slot,
                            body_bytes))
            }
            guard "higher_revision" {
                revision
                    > self.session_instruction_target_revision.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value")
            }
            guard "not_a_member_session" { member_bound == false }
            update {
                self.session_instruction_owner.insert(session_id, InstructionTargetOwner::Session);
                self.session_instruction_target_generation.insert(
                    session_id,
                    self.session_instruction_target_generation.get_cloned(session_id).get("value") + 1);
                self.session_instruction_target_revision.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_revision.get_cloned(session_id).get("value"),
                        slot,
                        revision));
                self.session_instruction_target_effect.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        slot,
                        effect));
                self.session_instruction_target_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_digest.get_cloned(session_id).get("value"),
                        slot,
                        digest));
                self.session_instruction_target_bytes.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_instruction_target_bytes.get_cloned(session_id).get("value"),
                        slot,
                        body_bytes));
            }
            to Ready
            emit InstructionTargetRecorded {
                generation: self.session_instruction_target_generation.get_cloned(session_id).get("value"),
                outcome: InstructionWriteOutcome::Recorded
            }
        }

        // An activation that a new slot or a higher revision would record,
        // but whose Active bodies would exceed the active budget.
        transition SetSessionInstructionActiveBudgetExceeded {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && effect == InstructionEffect::Active
                && digest != ""
                && ((self.session_instruction_target_revision.get_cloned(session_id).get("value")
                            .contains_key(slot) == false
                        && revision >= 1
                        && 64
                            > self.session_instruction_target_revision.get_cloned(session_id).get("value")
                                .len())
                    || (self.session_instruction_target_revision.get_cloned(session_id).get("value")
                            .contains_key(slot)
                        && revision
                            > self.session_instruction_target_revision.get_cloned(session_id).get("value")
                                .get_cloned(slot).get("value")))
                && session_document_instruction_active_bytes(
                        session_document_instruction_slot_after_set(
                            self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                            slot,
                            effect),
                        session_document_instruction_slot_after_set(
                            self.session_instruction_target_bytes.get_cloned(session_id).get("value"),
                            slot,
                            body_bytes))
                    > 1048576
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::ActiveSetBudgetExceeded
            }
        }

        // An exact retry: the same revision with the same effect and digest.
        transition SetSessionInstructionDuplicate {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot)
                && revision
                    == self.session_instruction_target_revision.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value")
                && self.session_instruction_target_effect.get_cloned(session_id).get("value")
                    .get_cloned(slot).get("value") == effect
                && self.session_instruction_target_digest.get_cloned(session_id).get("value")
                    .get_cloned(slot).get("value") == digest
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRecorded {
                generation: self.session_instruction_target_generation.get_cloned(session_id).get("value"),
                outcome: InstructionWriteOutcome::Duplicate
            }
        }

        // A revision binds one content forever.
        transition SetSessionInstructionConflict {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot)
                && revision
                    == self.session_instruction_target_revision.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value")
                && (self.session_instruction_target_effect.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value") != effect
                    || self.session_instruction_target_digest.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value") != digest)
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::RevisionConflict
            }
        }

        transition SetSessionInstructionStale {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot)
                && revision
                    < self.session_instruction_target_revision.get_cloned(session_id).get("value")
                        .get_cloned(slot).get("value")
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::StaleRevision
            }
        }

        // A mob-owned target takes no session write, whatever the slot.
        transition SetSessionInstructionOwnedByMob {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Mob
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedByMob
            }
        }

        // A mob member's session takes no write of its own host, whatever
        // its target holds: its instructions come from its mob, so a mob's
        // first record never replaces a write its host was told was
        // recorded. A target its host wrote before a mob seated the session
        // (an attach) is the only session-owned target a mob takes over.
        transition SetSessionInstructionMemberSession {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
            }
            guard "member_session" { member_bound == true }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedByMob
            }
        }

        transition SetSessionInstructionSlotLimitExceeded {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot) == false
                && effect == InstructionEffect::Active
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .len() >= 64
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::SlotLimitExceeded
            }
        }

        // A revoke of a slot the target does not hold.
        transition SetSessionInstructionUnknownSlot {
            on input SetSessionInstruction { session_id, slot, revision, effect, digest, body_bytes, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    != InstructionTargetOwner::Mob
                && self.session_instruction_target_revision.get_cloned(session_id).get("value")
                    .contains_key(slot) == false
                && effect == InstructionEffect::Absent
            }
            guard "not_a_member_session" { member_bound == false }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::UnknownSlot
            }
        }

        // An attach: a mob takes a session-owned target and starts from what
        // is in effect. The target becomes the slots in effect and the
        // generation restarts, so no pending write of the session carries
        // over and nothing becomes pending. A mob-owned target takes no
        // rebind until its mob releases it. The ownership check is a guard
        // of its own.
        transition RebindInstructionOwner {
            on input RebindInstructionOwner { session_id, owner, mob_id, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && owner == InstructionTargetOwner::Mob
                && mob_id != ""
                && self.session_instruction_effective_revision.get_cloned(session_id).get("value")
                    .len() <= 64
            }
            guard "session_owned" {
                self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Session
            }
            update {
                self.session_instruction_owner.insert(session_id, owner);
                self.session_instruction_owner_mob.insert(session_id, mob_id);
                self.session_instruction_target_generation.insert(session_id, 0);
                self.session_instruction_target_revision.insert(
                    session_id,
                    self.session_instruction_effective_revision.get_cloned(session_id).get("value"));
                self.session_instruction_target_effect.insert(
                    session_id,
                    self.session_instruction_effective_effect.get_cloned(session_id).get("value"));
                self.session_instruction_target_digest.insert(
                    session_id,
                    self.session_instruction_effective_digest.get_cloned(session_id).get("value"));
                self.session_instruction_target_bytes.insert(
                    session_id,
                    self.session_instruction_effective_bytes.get_cloned(session_id).get("value"));
            }
            to Ready
            emit InstructionOwnerRebound { owner: owner }
        }

        // A new owner of an unowned target (a host's standalone adoption, an
        // attach of a released member) starts from that empty target: what
        // is still in effect is revoked at the next fresh run start. A mob
        // member's session takes no adoption by its own host. The ownership
        // check is a guard of its own.
        transition RebindInstructionOwnerUnowned {
            on input RebindInstructionOwner { session_id, owner, mob_id, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && ((owner == InstructionTargetOwner::Session && mob_id == "" && member_bound == false)
                    || (owner == InstructionTargetOwner::Mob && mob_id != ""))
            }
            guard "unowned" {
                self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Unowned
            }
            update {
                self.session_instruction_owner.insert(session_id, owner);
                self.session_instruction_owner_mob.insert(session_id, mob_id);
                self.session_instruction_target_generation.insert(session_id, 0);
            }
            to Ready
            emit InstructionOwnerRebound { owner: owner }
        }

        // A mob member's session refuses its own host's adoption of its
        // unowned target, as it refuses its host's writes: the member's
        // instructions come from its mob.
        transition RebindInstructionOwnerMemberSession {
            on input RebindInstructionOwner { session_id, owner, mob_id, member_bound }
            guard {
                self.lifecycle_phase == Phase::Ready
                && owner == InstructionTargetOwner::Session
                && mob_id == ""
            }
            guard "member_session" { member_bound == true }
            guard "unowned" {
                self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Unowned
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedByMob
            }
        }

        // The owning mob releases a member's target (a retire, a destroy):
        // the target empties and is unowned. The release applies nothing by
        // itself; the next fresh run start revokes what the mob had in
        // effect, and a later owner starts from the empty target.
        transition ReleaseInstructionTarget {
            on input ReleaseInstructionTarget { session_id, mob_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Mob
                && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                    == mob_id
            }
            update {
                self.session_instruction_owner.insert(session_id, InstructionTargetOwner::Unowned);
                self.session_instruction_owner_mob.insert(session_id, "");
                self.session_instruction_target_generation.insert(session_id, 0);
                self.session_instruction_target_revision.insert(session_id, EmptyMap);
                self.session_instruction_target_effect.insert(session_id, EmptyMap);
                self.session_instruction_target_digest.insert(session_id, EmptyMap);
                self.session_instruction_target_bytes.insert(session_id, EmptyMap);
            }
            to Ready
            emit InstructionTargetReleased { was_owned: true }
        }

        // A repeated release (a resumed retire) finds the target unowned.
        transition ReleaseInstructionTargetAlreadyUnowned {
            on input ReleaseInstructionTarget { session_id, mob_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Unowned
            }
            update {}
            to Ready
            emit InstructionTargetReleased { was_owned: false }
        }

        transition ReleaseInstructionTargetOwnedByOtherMob {
            on input ReleaseInstructionTarget { session_id, mob_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Mob
                && self.session_instruction_owner_mob.get_cloned(session_id).get("value")
                    != mob_id
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedByOtherMob
            }
        }

        transition ReleaseInstructionTargetOwnedBySession {
            on input ReleaseInstructionTarget { session_id, mob_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_owner.get_cloned(session_id).get("value")
                    == InstructionTargetOwner::Session
            }
            update {}
            to Ready
            emit InstructionTargetRefused {
                refusal: InstructionWriteRefusal::OwnedBySession
            }
        }

        // A fresh run start with pending changes, on a lowering that carries
        // an entry, applies all of them in one entry: the target's Active
        // slots become effective when the run commits, and a revoked slot
        // leaves the slots in effect. The transcript's shape does not
        // matter: the entry is appended at its tail, and the model request
        // of a leading-prefix-only model places the session's own entries
        // inside the leading System prefix.
        transition ResolveRunStartInstructionsApply {
            on input ResolveRunStartInstructions {
                session_id,
                run_start,
                lowering
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && instruction_change_pending(
                    self.session_instruction_target_revision.get_cloned(session_id).get("value"),
                    self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                    self.session_instruction_target_digest.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_revision.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_effect.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_digest.get_cloned(session_id).get("value"))
            }
            guard "fresh_run" {
                run_start == InstructionRunStart::FreshRun
            }
            guard "lowers" {
                instruction_entry_lowers(lowering)
            }
            update {
                self.session_instruction_effective_revision.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_revision.get_cloned(session_id).get("value")));
                self.session_instruction_effective_effect.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_effect.get_cloned(session_id).get("value")));
                self.session_instruction_effective_digest.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_digest.get_cloned(session_id).get("value")));
                self.session_instruction_effective_bytes.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_bytes.get_cloned(session_id).get("value")));
                self.session_instruction_effective_generation.insert(
                    session_id,
                    self.session_instruction_target_generation.get_cloned(session_id).get("value"));
                self.session_instruction_entry_sequence.insert(
                    session_id,
                    self.session_instruction_entry_sequence.get_cloned(session_id).get("value") + 1);
            }
            to Ready
            emit InstructionEntryAuthorized {
                entry_sequence: self.session_instruction_entry_sequence.get_cloned(session_id).get("value"),
                generation: self.session_instruction_target_generation.get_cloned(session_id).get("value")
            }
        }

        // Not a fresh run start, or nothing pending, on a recovered session.
        // A resumed run reads no slot, so the recovery is a guard of its own:
        // no instruction input is answered for a session never recovered.
        transition ResolveRunStartInstructionsNoChange {
            on input ResolveRunStartInstructions {
                session_id,
                run_start,
                lowering
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_entry_sequence.contains_key(session_id)
                && (run_start != InstructionRunStart::FreshRun
                    || instruction_change_pending(
                        self.session_instruction_target_revision.get_cloned(session_id).get("value"),
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_digest.get_cloned(session_id).get("value"),
                        self.session_instruction_effective_revision.get_cloned(session_id).get("value"),
                        self.session_instruction_effective_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_effective_digest.get_cloned(session_id).get("value"))
                        == false)
            }
            update {}
            to Ready
            emit InstructionEntryNotNeeded
        }

        // A wire that carries no System row after its single leading one:
        // the changes are never lowered as anything else and stay pending.
        transition ResolveRunStartInstructionsDeferredUnavailable {
            on input ResolveRunStartInstructions {
                session_id,
                run_start,
                lowering
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && run_start == InstructionRunStart::FreshRun
                && instruction_change_pending(
                    self.session_instruction_target_revision.get_cloned(session_id).get("value"),
                    self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                    self.session_instruction_target_digest.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_revision.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_effect.get_cloned(session_id).get("value"),
                    self.session_instruction_effective_digest.get_cloned(session_id).get("value"))
                && lowering == InstructionLowering::Unavailable
            }
            update {}
            to Ready
            emit InstructionApplicationDeferred {
                reason: InstructionDeferReason::LoweringUnavailable
            }
        }

        // A compaction at a fresh run's first request folds the recorded
        // target: its snapshot sits in the leading prefix, so a
        // leading-prefix-only model can take it. The target's Active slots
        // become effective, as at an application.
        transition AuthorizeInstructionFoldAtRunStart {
            on input AuthorizeInstructionFold { session_id, at_run_start, lowering }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_entry_sequence.contains_key(session_id)
            }
            guard "at_run_start" {
                at_run_start == true
            }
            guard "lowering_available" {
                lowering != InstructionLowering::Unavailable
            }
            update {
                self.session_instruction_effective_revision.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_revision.get_cloned(session_id).get("value")));
                self.session_instruction_effective_effect.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_effect.get_cloned(session_id).get("value")));
                self.session_instruction_effective_digest.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_digest.get_cloned(session_id).get("value")));
                self.session_instruction_effective_bytes.insert(
                    session_id,
                    session_document_instruction_active_slots(
                        self.session_instruction_target_effect.get_cloned(session_id).get("value"),
                        self.session_instruction_target_bytes.get_cloned(session_id).get("value")));
                self.session_instruction_effective_generation.insert(
                    session_id,
                    self.session_instruction_target_generation.get_cloned(session_id).get("value"));
                self.session_instruction_entry_sequence.insert(
                    session_id,
                    self.session_instruction_entry_sequence.get_cloned(session_id).get("value") + 1);
            }
            to Ready
            emit InstructionFoldAuthorized {
                entry_sequence: self.session_instruction_entry_sequence.get_cloned(session_id).get("value"),
                source: InstructionFoldSource::Target,
                generation: self.session_instruction_effective_generation.get_cloned(session_id).get("value")
            }
        }

        // Any other compaction folds what is in effect and applies nothing.
        transition AuthorizeInstructionFoldEffective {
            on input AuthorizeInstructionFold { session_id, at_run_start, lowering }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_instruction_entry_sequence.contains_key(session_id)
                && (at_run_start == false
                    || lowering == InstructionLowering::Unavailable)
            }
            update {
                self.session_instruction_entry_sequence.insert(
                    session_id,
                    self.session_instruction_entry_sequence.get_cloned(session_id).get("value") + 1);
            }
            to Ready
            emit InstructionFoldAuthorized {
                entry_sequence: self.session_instruction_entry_sequence.get_cloned(session_id).get("value"),
                source: InstructionFoldSource::Effective,
                generation: self.session_instruction_effective_generation.get_cloned(session_id).get("value")
            }
        }

        // ===============================================================
        // Activation-body retirement region. Before a compaction the shell
        // recovers a session's instruction activation rows per key from its
        // transcript (how many rows of every origin, how many of them, oldest
        // first, carry a retired body, and whether the newest row is the
        // session's own), then asks which bodies to retire: every row a later
        // row of its key follows. The shell maps "the first `retired` rows of
        // a key" onto rows; a key's retired rows always precede its live
        // ones, so the mapping is exact. An activation appends nothing here:
        // the shell recovers the session afresh before every decision.
        // ===============================================================

        // A consistent projection replaces the session's activation maps. A
        // torn one (a retired own newest row, more retired rows than rows, a
        // key without rows, maps that name different keys) is taken by no
        // arm, so the compaction that recovered it fails closed and keeps its
        // history.
        transition RecoverSessionActivationBodies {
            on input RecoverSessionActivationBodies {
                session_id,
                rows,
                retired,
                head_origin
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && activation_body_maps_consistent(rows, retired, head_origin)
            }
            update {
                self.session_activation_rows.insert(session_id, rows);
                self.session_activation_retired.insert(session_id, retired);
                self.session_activation_head_origin.insert(session_id, head_origin);
            }
            to Ready
            emit SessionInstructionStateRecovered
        }

        // Every superseded row of a key is retired: all of its rows but the
        // newest, or as many as were already retired when that is more (a
        // fork may copy a newest row retired). The decision never lowers a
        // recovered count, and an own newest row, the session's effective
        // activation of its key, keeps its body.
        transition AuthorizeActivationBodyRetirement {
            on input AuthorizeActivationBodyRetirement { session_id }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_activation_rows.contains_key(session_id)
            }
            update {
                self.session_activation_retired.insert(
                    session_id,
                    session_document_activation_retired_after(
                        self.session_activation_rows.get_cloned(session_id).get("value"),
                        self.session_activation_retired.get_cloned(session_id).get("value")));
            }
            to Ready
            emit ActivationBodyRetirementAuthorized
        }

        // ===============================================================
        // Product-guidance region. The shell recovers one session's
        // guidance state, then tells the machine one fact. Every arm below
        // answers only for a recovered session, and no arm ever gives a
        // text on a run start that is not fresh.
        // ===============================================================

        // A consistent projection replaces the session's guidance maps. A
        // torn one (maps naming different guidance, a version of zero, an
        // empty digest, another number of records than the shell states)
        // is taken by no arm, so the step that recovered it fails closed.
        transition RecoverSessionGuidance {
            on input RecoverSessionGuidance { session_id, records, version, digest, rendering, status }
            guard {
                self.lifecycle_phase == Phase::Ready
                && version.len() == records
                && guidance_maps_consistent(version, digest, rendering, status)
            }
            update {
                self.session_guidance_version.insert(session_id, version);
                self.session_guidance_digest.insert(session_id, digest);
                self.session_guidance_rendering.insert(session_id, rendering);
                self.session_guidance_status.insert(session_id, status);
            }
            to Ready
            emit SessionGuidanceRecovered
        }

        // A build that creates the session with the text in its first
        // prompt: the session is given it at birth, at this version.
        transition ObserveGuidanceAtBuildBorn {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with
                && version >= 1
                && digest != ""
            }
            update {
                self.session_guidance_version.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_version.get_cloned(session_id).get("value"),
                        guidance,
                        version));
                self.session_guidance_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_digest.get_cloned(session_id).get("value"),
                        guidance,
                        digest));
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::GivenAtBirth));
            }
            to Ready
            emit GuidanceGiven
        }

        // A build that continues a session which was given the text at this
        // digest: nothing changes, whatever the build's road. (A build
        // without a skill engine that says it creates the session is read
        // the same way: it has no first run to owe.) The case of a build
        // that does not create the session states the given status inside
        // the case itself, so that this arm and
        // `ObserveGuidanceAtBuildOwedAtFirstRun` are apart by one conjunct
        // of each in every case.
        transition ObserveGuidanceAtBuildHeld {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with == false
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && self.session_guidance_digest.get_cloned(session_id).get("value")
                    .get_cloned(guidance).get("value") == digest
                && guidance_status_given(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value"))
                && ((creates == false
                        && guidance_status_given(
                            self.session_guidance_status.get_cloned(session_id).get("value")
                                .get_cloned(guidance).get("value")))
                    || road == GuidanceBuildRoad::SkillsUnavailable)
            }
            update {}
            to Ready
            emit GuidanceKept
        }

        // A build that continues a session whose text at this digest a
        // compaction folded away, on an open road: it stays deferred with
        // that reason.
        transition ObserveGuidanceAtBuildOwedAfterFold {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with == false
                && creates == false
                && road == GuidanceBuildRoad::Open
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && self.session_guidance_digest.get_cloned(session_id).get("value")
                    .get_cloned(guidance).get("value") == digest
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .get_cloned(guidance).get("value") == GuidanceStatus::DeferredFolded
            }
            update {}
            to Ready
            emit GuidanceDeferred
        }

        // A build that continues a session which does not hold the text at
        // this digest, on an open road: the text is due at the session's
        // next fresh run start. (A session created under the guidance that
        // has not had its first run yet stays as it is; see
        // `ObserveGuidanceAtBuildOwedAtFirstRun`.)
        transition ObserveGuidanceAtBuildOwed {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with == false
                && creates == false
                && road == GuidanceBuildRoad::Open
                && version >= 1
                && digest != ""
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value")
                        != GuidanceStatus::DeferredAwaitingFirstRun)
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_digest.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") != digest
                    || (guidance_status_given(
                            self.session_guidance_status.get_cloned(session_id).get("value")
                                .get_cloned(guidance).get("value")) == false
                        && self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value") != GuidanceStatus::DeferredFolded))
            }
            update {
                self.session_guidance_version.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_version.get_cloned(session_id).get("value"),
                        guidance,
                        version));
                self.session_guidance_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_digest.get_cloned(session_id).get("value"),
                        guidance,
                        digest));
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::DeferredAwaitingRunStart));
            }
            to Ready
            emit GuidanceDeferred
        }

        // A build that continues a session which was not given the text at
        // this digest, on a governed runtime: content nobody authorized is
        // not added to a turn of a session that already exists, so the text
        // is unavailable to this session. (A session created under the
        // guidance that has not had its first run yet stays as it is; see
        // `ObserveGuidanceAtBuildOwedAtFirstRun`.)
        transition ObserveGuidanceAtBuildGovernedHost {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with == false
                && creates == false
                && road == GuidanceBuildRoad::GovernedHost
                && version >= 1
                && digest != ""
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value")
                        != GuidanceStatus::DeferredAwaitingFirstRun)
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_digest.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") != digest
                    || guidance_status_given(
                        self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value")) == false)
            }
            update {
                self.session_guidance_version.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_version.get_cloned(session_id).get("value"),
                        guidance,
                        version));
                self.session_guidance_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_digest.get_cloned(session_id).get("value"),
                        guidance,
                        digest));
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::UnavailableGovernedHost));
            }
            to Ready
            emit GuidanceUnavailable
        }

        // The same on a build without a skill engine: the text cannot be
        // resolved, so it is unavailable to this session.
        transition ObserveGuidanceAtBuildSkillsUnavailable {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with == false
                && road == GuidanceBuildRoad::SkillsUnavailable
                && version >= 1
                && digest != ""
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_digest.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") != digest
                    || guidance_status_given(
                        self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value")) == false)
            }
            update {
                self.session_guidance_version.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_version.get_cloned(session_id).get("value"),
                        guidance,
                        version));
                self.session_guidance_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_digest.get_cloned(session_id).get("value"),
                        guidance,
                        digest));
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::UnavailableSkillsUnavailable));
            }
            to Ready
            emit GuidanceUnavailable
        }

        // A build that did not match the guidance, of a session that has a
        // record of it and was never given it: nothing is due. The version
        // and the digest stay as recorded.
        transition ObserveGuidanceAtBuildNotApplicable {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable == false
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && guidance_status_given(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value")) == false
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .get_cloned(guidance).get("value") != GuidanceStatus::NotApplicable
            }
            update {
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::NotApplicable));
            }
            to Ready
            emit GuidanceNotApplicable
        }

        // The same build of a session that has no record of the guidance,
        // was given it, or already reads not applicable: nothing changes. A
        // text a session was given stays given.
        transition ObserveGuidanceAtBuildNothingDue {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable == false
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || guidance_status_given(
                        self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value"))
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") == GuidanceStatus::NotApplicable)
            }
            update {}
            to Ready
            emit GuidanceNotNeeded
        }

        // A fresh run start whose input carries the text of a guidance that
        // is due on the road of the build whose agent starts the run: the
        // session is given it. A text awaiting the first run of a session
        // created under the guidance is due on every road; a text due to a
        // session that existed before only on an open one.
        transition GiveGuidanceAtRunStart {
            on input GiveGuidanceAtRunStart { session_id, guidance, run_start, rendering, road }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && guidance_due_on_road(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value"),
                    road)
            }
            guard "fresh_run" {
                run_start == InstructionRunStart::FreshRun
            }
            guard "resolved" { rendering != None && rendering != Some("") }
            update {
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        rendering));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::GivenAtRunStart));
            }
            to Ready
            emit GuidanceGiven
        }

        // A fresh run start whose shell could not resolve the text of a
        // guidance that is due: it is unavailable until a later build
        // observes it again.
        transition GiveGuidanceAtRunStartUnresolved {
            on input GiveGuidanceAtRunStart { session_id, guidance, run_start, rendering, road }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && guidance_due_on_road(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value"),
                    road)
                && run_start == InstructionRunStart::FreshRun
                && rendering == None
            }
            update {
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::UnavailableUnresolved));
            }
            to Ready
            emit GuidanceUnavailable
        }

        // Not a fresh run start, or nothing due on this road: a resumed run
        // and a turn that runs nothing are given no text, a session is
        // given a text once, and a session that existed before is given
        // nothing on a road that is not open.
        transition GiveGuidanceAtRunStartNothingDue {
            on input GiveGuidanceAtRunStart { session_id, guidance, run_start, rendering, road }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && (run_start != InstructionRunStart::FreshRun
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || guidance_due_on_road(
                        self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value"),
                        road) == false)
            }
            update {}
            to Ready
            emit GuidanceNotNeeded
        }

        // A compaction folded away the block of a text given at a run
        // start: the text is due again at the next fresh run start. A text
        // given at birth is in the first prompt, which no compaction folds.
        transition FoldGuidance {
            on input FoldGuidance { session_id, guidance }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .get_cloned(guidance).get("value") == GuidanceStatus::GivenAtRunStart
            }
            update {
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::DeferredFolded));
            }
            to Ready
            emit GuidanceDeferred
        }

        // A fold of a guidance that was not given at a run start changes
        // nothing.
        transition FoldGuidanceNothingFolded {
            on input FoldGuidance { session_id, guidance }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && (self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") != GuidanceStatus::GivenAtRunStart)
            }
            update {}
            to Ready
            emit GuidanceNotNeeded
        }

        // A fork whose rows do not hold what gave the text (its selection
        // dropped the rows of the run that carried the block, or the first
        // prompt): the fork is a session created now, so it is owed the
        // text once, at its first fresh run start, on every road.
        transition CarryGuidanceAtForkOwed {
            on input CarryGuidanceAtFork { session_id, guidance, carried }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && carried == false
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && guidance_status_given(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value"))
            }
            update {
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::DeferredAwaitingFirstRun));
            }
            to Ready
            emit GuidanceDeferred
        }

        // A fork whose rows hold what gave the text, or a guidance the
        // source was not given: the fork stands where its source stood, and
        // a text its rows hold is not given a second time.
        transition CarryGuidanceAtForkKept {
            on input CarryGuidanceAtFork { session_id, guidance, carried }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && (carried
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || guidance_status_given(
                        self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value")) == false)
            }
            update {}
            to Ready
            emit GuidanceKept
        }

        // A host replaced the prompt the session was born with, and a text
        // given at birth was in it: the new prompt is the host's own, so the
        // text is due again, once, at the next fresh run start.
        transition ReplaceGuidancePromptOwed {
            on input ReplaceGuidancePrompt { session_id, guidance, birth_prompt }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && birth_prompt
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .get_cloned(guidance).get("value") == GuidanceStatus::GivenAtBirth
            }
            update {
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::DeferredAwaitingRunStart));
            }
            to Ready
            emit GuidanceDeferred
        }

        // A replacement of another prompt, or of the birth prompt of a
        // session whose text was not given at birth (a text given at a run
        // start is in a block of the transcript, which no prompt replacement
        // touches): nothing changes.
        transition ReplaceGuidancePromptKept {
            on input ReplaceGuidancePrompt { session_id, guidance, birth_prompt }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && (birth_prompt == false
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value") != GuidanceStatus::GivenAtBirth)
            }
            update {}
            to Ready
            emit GuidanceKept
        }

        // A build that creates the session without the text in its first
        // prompt (a first prompt built from a member's portable spec
        // alone), or that continues such a session before its first run:
        // the session was created under the guidance and has not been
        // given it, so its first fresh run start, which is its birth, owes
        // it on every road, a governed runtime's included. A build without
        // a skill engine cannot give it (`...SkillsUnavailable`).
        transition ObserveGuidanceAtBuildOwedAtFirstRun {
            on input ObserveGuidanceAtBuild {
                session_id, guidance, version, digest, applicable, born_with, road, creates
            }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && applicable
                && born_with == false
                && road != GuidanceBuildRoad::SkillsUnavailable
                && version >= 1
                && digest != ""
                && (creates
                    || (self.session_guidance_status.get_cloned(session_id).get("value")
                            .contains_key(guidance)
                        && self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value")
                            == GuidanceStatus::DeferredAwaitingFirstRun))
            }
            update {
                self.session_guidance_version.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_version.get_cloned(session_id).get("value"),
                        guidance,
                        version));
                self.session_guidance_digest.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_digest.get_cloned(session_id).get("value"),
                        guidance,
                        digest));
                self.session_guidance_rendering.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_rendering.get_cloned(session_id).get("value"),
                        guidance,
                        None));
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::DeferredAwaitingFirstRun));
            }
            to Ready
            emit GuidanceDeferred
        }

        // A fresh run is about to start on a governed runtime, and a text
        // is due to a session that existed before (it awaits a run start,
        // or a compaction folded it away): content nobody authorized is not
        // added to a turn there, so the text is unavailable, exactly as a
        // build of that session on that runtime records it. The shell asks
        // before it resolves anything, so no block is added.
        transition CloseGuidanceAtRunStartGovernedHost {
            on input CloseGuidanceAtRunStart { session_id, guidance, run_start, road }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && run_start == InstructionRunStart::FreshRun
                && road == GuidanceBuildRoad::GovernedHost
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && guidance_status_closable(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value"))
            }
            update {
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::UnavailableGovernedHost));
            }
            to Ready
            emit GuidanceUnavailable
        }

        // The same on a build without a skill engine.
        transition CloseGuidanceAtRunStartSkillsUnavailable {
            on input CloseGuidanceAtRunStart { session_id, guidance, run_start, road }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && run_start == InstructionRunStart::FreshRun
                && road == GuidanceBuildRoad::SkillsUnavailable
                && self.session_guidance_status.get_cloned(session_id).get("value")
                    .contains_key(guidance)
                && guidance_status_closable(
                    self.session_guidance_status.get_cloned(session_id).get("value")
                        .get_cloned(guidance).get("value"))
            }
            update {
                self.session_guidance_status.insert(
                    session_id,
                    session_document_instruction_slot_after_set(
                        self.session_guidance_status.get_cloned(session_id).get("value"),
                        guidance,
                        GuidanceStatus::UnavailableSkillsUnavailable));
            }
            to Ready
            emit GuidanceUnavailable
        }

        // An open road, a run start that is not fresh, or nothing that a
        // road closes (no record, a text that was given, a text awaiting
        // the first run of a session created under the guidance): nothing
        // changes.
        transition CloseGuidanceAtRunStartNothingClosed {
            on input CloseGuidanceAtRunStart { session_id, guidance, run_start, road }
            guard {
                self.lifecycle_phase == Phase::Ready
                && self.session_guidance_status.contains_key(session_id)
                && (run_start != InstructionRunStart::FreshRun
                    || road == GuidanceBuildRoad::Open
                    || self.session_guidance_status.get_cloned(session_id).get("value")
                        .contains_key(guidance) == false
                    || guidance_status_closable(
                        self.session_guidance_status.get_cloned(session_id).get("value")
                            .get_cloned(guidance).get("value")) == false)
            }
            update {}
            to Ready
            emit GuidanceKept
        }
    }
}

impl SessionDocumentMachineAuthority {
    // Pure construction of one session's slot map with one slot set. Every
    // admission and ordering decision stays in the canonical transitions.
    fn session_document_instruction_slot_after_set<V: Clone>(
        current: &std::collections::BTreeMap<String, V>,
        slot: &str,
        value: &V,
    ) -> std::collections::BTreeMap<String, V> {
        let mut updated = current.clone();
        updated.insert(slot.to_owned(), value.clone());
        updated
    }

    // The body bytes of one slot set's Active slots. A slot the bytes map
    // does not name counts nothing.
    fn session_document_instruction_active_bytes(
        effect: &std::collections::BTreeMap<String, InstructionEffect>,
        bytes: &std::collections::BTreeMap<String, u64>,
    ) -> u64 {
        effect
            .iter()
            .filter(|(_, slot_effect)| **slot_effect == InstructionEffect::Active)
            .fold(0_u64, |total, (slot, _)| {
                total.saturating_add(bytes.get(slot).copied().unwrap_or(0))
            })
    }

    // The entries of one slot set's map whose slot is Active in `effect`:
    // what an application puts in effect. A slot `effect` holds Absent, or
    // does not name, is left out.
    fn session_document_instruction_active_slots<V: Clone>(
        effect: &std::collections::BTreeMap<String, InstructionEffect>,
        values: &std::collections::BTreeMap<String, V>,
    ) -> std::collections::BTreeMap<String, V> {
        values
            .iter()
            .filter(|(slot, _)| effect.get(slot.as_str()) == Some(&InstructionEffect::Active))
            .map(|(slot, value)| (slot.clone(), value.clone()))
            .collect()
    }

    // Per activation key of `rows`, the rows a retirement leaves retired:
    // every row but the newest, or the recovered `retired` count when that
    // is more. A key `retired` does not name counts none retired. Every
    // admission decision stays in the canonical transition.
    fn session_document_activation_retired_after(
        rows: &std::collections::BTreeMap<String, u64>,
        retired: &std::collections::BTreeMap<String, u64>,
    ) -> std::collections::BTreeMap<String, u64> {
        rows.iter()
            .map(|(key, count)| {
                let already = retired.get(key).copied().unwrap_or(0);
                (key.clone(), already.max(count.saturating_sub(1)))
            })
            .collect()
    }
}
