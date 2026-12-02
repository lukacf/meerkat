// Scoped clippy allow: the anchor constructors below parse hand-authored,
// compile-time-known machine/route slugs that name canonical schema elements.
// A parse failure here is a coverage-manifest authoring bug, never reachable
// from wire input. Inlining `parse(...)` error handling at every one of the
// ~46 anchor construction sites would drown the coverage manifest in
// boilerplate, so the typed-target constructors centralize it. The validator
// in `xtask` resolves every anchor target against the canonical schema and
// fails closed on any anchor that names a machine/route absent from the schema.
#![allow(clippy::expect_used)]

use crate::identity::{EffectVariantId, MachineId, RouteId, TransitionId};
use crate::{CompositionSchema, MachineSchema, SchedulerRule};

use super::{
    compositions::{
        adaptive_mob_bundle_composition, auth_lease_bundle_composition,
        job_runtime_delivery_composition, meerkat_mob_seam_composition,
        schedule_bundle_composition, schedule_mob_bundle_composition,
        schedule_runtime_bundle_composition, workgraph_attention_bundle_composition,
        workgraph_flow_bundle_composition,
    },
    dsl::{
        dsl_approval_lifecycle_machine, dsl_auth_machine, dsl_detached_job_machine,
        dsl_forked_participant_lifecycle_machine, dsl_host_store_writer_fence_machine,
        dsl_meerkat_machine, dsl_mob_hosted_set_lifecycle_machine, dsl_mob_machine,
        dsl_mob_store_restore_lifecycle_machine, dsl_occurrence_lifecycle_machine,
        dsl_runtime_delivery_machine, dsl_schedule_lifecycle_machine, dsl_session_document_machine,
        dsl_session_turn_admission_machine, dsl_temporary_council_lifecycle_machine,
        dsl_tool_grant_lifecycle_machine, dsl_work_attention_lifecycle_machine,
        dsl_work_execution_lifecycle_machine, dsl_work_item_admission_machine,
        dsl_workgraph_lifecycle_machine,
    },
};

/// A resolvable reference to the code location that realizes a slice of a
/// machine or composition's semantics.
///
/// Unlike kernel slugs, a symbol path names an on-disk Rust file/module and
/// may contain `/` and `.`; it is not a validated identity slug. It stays a
/// dedicated newtype rather than a bare `String` so the anchor cannot confuse
/// a code location with a schema target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolRef(String);

/// Why a coverage anchor path is not a portable, repository-relative path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SymbolRefError {
    #[error("coverage anchor path is empty")]
    Empty,
    #[error("coverage anchor path must be repository-relative, not absolute")]
    Absolute,
    #[error("coverage anchor path must use `/` separators")]
    Backslash,
    #[error("coverage anchor path cannot contain a drive or stream separator `:`")]
    Colon,
    #[error("coverage anchor path cannot contain control characters")]
    ControlCharacter,
    #[error("coverage anchor path cannot contain an empty, `.` or `..` component")]
    InvalidComponent,
    #[error("coverage anchor path component `{0}` is not portable")]
    NonPortableComponent(NonPortableComponentKind),
}

/// Which portability rule a path component breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonPortableComponentKind {
    /// Ends with `.` or a space, which Windows strips.
    TrailingDotOrSpace,
    /// Contains one of `< > " | ? *`.
    ReservedCharacter,
    /// Is a Windows device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`,
    /// `LPT1`..`LPT9`, with or without an extension).
    ReservedDeviceName,
}

impl std::fmt::Display for NonPortableComponentKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TrailingDotOrSpace => "ends with a dot or space",
            Self::ReservedCharacter => "contains a reserved character",
            Self::ReservedDeviceName => "is a reserved device name",
        })
    }
}

impl SymbolRef {
    /// Parse a repository-relative coverage anchor path.
    ///
    /// The check is lexical and never touches the filesystem: the path is
    /// non-empty, relative, `/`-separated, free of control characters, drive
    /// or stream separators, empty/`.`/`..` components, and of components
    /// that are not portable to Windows. It does not prove that the file
    /// exists, that it stays inside the repository through symlinks, or that
    /// it realizes the anchored semantics: the coverage validator that owns
    /// the catalog checks those.
    pub fn parse(path: impl Into<String>) -> Result<Self, SymbolRefError> {
        let path = path.into();
        if path.is_empty() {
            return Err(SymbolRefError::Empty);
        }
        if path.starts_with('/') {
            return Err(SymbolRefError::Absolute);
        }
        if path.contains('\\') {
            return Err(SymbolRefError::Backslash);
        }
        if path.contains(':') {
            return Err(SymbolRefError::Colon);
        }
        if path.chars().any(char::is_control) {
            return Err(SymbolRefError::ControlCharacter);
        }
        for component in path.split('/') {
            if component.is_empty() || component == "." || component == ".." {
                return Err(SymbolRefError::InvalidComponent);
            }
            if let Some(kind) = non_portable_component(component) {
                return Err(SymbolRefError::NonPortableComponent(kind));
            }
        }
        Ok(Self(path))
    }

    /// Borrow the underlying repo-relative path.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn non_portable_component(component: &str) -> Option<NonPortableComponentKind> {
    if component.ends_with(['.', ' ']) {
        return Some(NonPortableComponentKind::TrailingDotOrSpace);
    }
    if component.contains(['<', '>', '"', '|', '?', '*']) {
        return Some(NonPortableComponentKind::ReservedCharacter);
    }
    let stem = component.split('.').next().unwrap_or_default();
    let device = stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                && matches!(
                    &stem[prefix.len()..],
                    "1" | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "\u{b9}"
                        | "\u{b2}"
                        | "\u{b3}"
                )
        });
    device.then_some(NonPortableComponentKind::ReservedDeviceName)
}

/// The schema element an anchor claims to realize.
///
/// This is the dogma-load-bearing field: the target is a typed, schema-
/// resolvable reference rather than an inert string. The `xtask` coverage
/// validator resolves a [`CoverageSchemaTarget::Machine`] against the canonical
/// machine-id set and a [`CoverageSchemaTarget::Route`] against the owning
/// composition's declared routes, failing closed when the named element is
/// absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverageSchemaTarget {
    /// Names a canonical machine (e.g. `MeerkatMachine`).
    Machine(MachineId),
    /// Names a declared composition route (e.g. `binding_request_reaches_meerkat`).
    Route(RouteId),
}

/// A typed coverage anchor binding a stable mapping id to a code location and
/// the schema element it realizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageAnchor {
    /// Stable mapping key referenced by [`SemanticCoverageEntry::anchor_ids`].
    pub id: String,
    /// The code location that realizes the targeted semantics.
    pub symbol: SymbolRef,
    /// The schema element (machine or route) this anchor claims to realize.
    pub target: CoverageSchemaTarget,
    /// Human-readable description of what the anchor covers. Documentation
    /// only — element attribution is the explicit typed [`Self::claims`]
    /// binding, never derived from this prose.
    pub note: String,
    /// Explicit typed binding from this anchor to the schema elements it
    /// realizes. The `xtask` coverage validator resolves every claim against
    /// the owning schema and fails closed on a claim that names a
    /// nonexistent element; elements no anchor claims are honestly reported
    /// UNCLAIMED (empty ids) rather than mis-attributed.
    pub claims: CoverageClaims,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioCoverage {
    pub id: String,
    pub summary: String,
    /// Explicit typed binding from this scenario to the schema elements it
    /// exercises — same contract as [`CoverageAnchor::claims`].
    pub claims: CoverageClaims,
}

/// Explicit typed anchor/scenario → schema-element binding.
///
/// This replaces the deleted token-containment matcher: an anchor or
/// scenario claims exactly the transitions/effects/invariants (machines) or
/// routes/scheduler-rules/invariants (compositions) listed here. Claims are
/// validated against the owning schema by the `xtask` coverage gate —
/// claiming a nonexistent element is a hard failure, and an element with no
/// claims stays honestly unclaimed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CoverageClaims {
    pub transitions: Vec<TransitionId>,
    pub effects: Vec<EffectVariantId>,
    pub invariants: Vec<String>,
    pub routes: Vec<RouteId>,
    pub scheduler_rules: Vec<String>,
}

impl CoverageClaims {
    /// An empty claim set: the anchor/scenario documents a code location but
    /// attributes no schema elements.
    pub fn none() -> Self {
        Self::default()
    }

    /// Claim machine transitions by name.
    pub fn transitions(mut self, names: &[&str]) -> Self {
        self.transitions = names
            .iter()
            .map(|name| TransitionId::parse(*name).expect("valid transition slug"))
            .collect();
        self
    }

    /// Claim machine effect variants by name.
    pub fn effects(mut self, names: &[&str]) -> Self {
        self.effects = names
            .iter()
            .map(|name| EffectVariantId::parse(*name).expect("valid effect variant slug"))
            .collect();
        self
    }

    /// Claim machine or composition invariants by name.
    pub fn invariants(mut self, names: &[&str]) -> Self {
        self.invariants = names.iter().map(|name| (*name).to_owned()).collect();
        self
    }

    /// Claim composition routes by name.
    pub fn routes(mut self, names: &[&str]) -> Self {
        self.routes = names
            .iter()
            .map(|name| RouteId::parse(*name).expect("valid route slug"))
            .collect();
        self
    }

    /// Claim composition scheduler rules by rendered name
    /// (see [`scheduler_rule_coverage_name`]).
    pub fn scheduler_rules(mut self, names: &[&str]) -> Self {
        self.scheduler_rules = names.iter().map(|name| (*name).to_owned()).collect();
        self
    }

    fn claims_transition(&self, name: &str) -> bool {
        self.transitions.iter().any(|id| id.as_str() == name)
    }

    fn claims_effect(&self, name: &str) -> bool {
        self.effects.iter().any(|id| id.as_str() == name)
    }

    fn claims_invariant(&self, name: &str) -> bool {
        self.invariants.iter().any(|id| id == name)
    }

    fn claims_route(&self, name: &str) -> bool {
        self.routes.iter().any(|id| id.as_str() == name)
    }

    fn claims_scheduler_rule(&self, name: &str) -> bool {
        self.scheduler_rules.iter().any(|id| id == name)
    }
}

/// Canonical rendered name for a scheduler rule in coverage entries and
/// claims. Shared with the `xtask` coverage validator so the two sides can
/// never drift.
pub fn scheduler_rule_coverage_name(rule: &SchedulerRule) -> String {
    match rule {
        SchedulerRule::PreemptWhenReady { higher, lower } => {
            format!("PreemptWhenReady({higher}, {lower})")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticCoverageEntry {
    pub name: String,
    pub anchor_ids: Vec<String>,
    pub scenario_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineCoverageManifest {
    pub machine: crate::identity::MachineId,
    pub code_anchors: Vec<CoverageAnchor>,
    pub scenarios: Vec<ScenarioCoverage>,
    pub transition_coverage: Vec<SemanticCoverageEntry>,
    pub effect_coverage: Vec<SemanticCoverageEntry>,
    pub invariant_coverage: Vec<SemanticCoverageEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionCoverageManifest {
    pub composition: crate::identity::CompositionId,
    pub code_anchors: Vec<CoverageAnchor>,
    pub scenarios: Vec<ScenarioCoverage>,
    pub route_coverage: Vec<SemanticCoverageEntry>,
    pub scheduler_rule_coverage: Vec<SemanticCoverageEntry>,
    pub invariant_coverage: Vec<SemanticCoverageEntry>,
}

pub fn canonical_machine_coverage_manifests() -> Vec<MachineCoverageManifest> {
    vec![
        machine_manifest_from_schema(
            &super::dsl::dsl_grant_authority_machine(),
            &[machine_anchor(
                "grant_authority", "GrantAuthorityMachine",
                "crates/meerkat-authorization/src/grants/mod.rs",
                "generated local grant issuance, revocation, full-lineage resolution and the custody end at the host's close or after an uncertain append; no persistence or caller authentication claim",
                CoverageClaims::none()
                    .transitions(&["Configure", "IssueRoot", "IssueChild", "RevokeNew", "RevokeAlready", "ResolveUse", "ReleaseCustody", "RecordUncertainAppend", "ReleaseUncertainCustody", "ReleaseCustodyAgain"])
                    .effects(&["Configured", "Issued", "Revoked", "UseResolved", "CustodyReleased", "CustodyUncertain"])
                    .invariants(&["configured_identity_is_present", "revoked_records_remain_present"]),
            )],
            &[
                scenario(
                    "grant-three-level-attenuation",
                    "grants/tests.rs::three_levels_use_exact_attenuation_and_zero_depth_only_forbids_children configures the real owner, issues root/child/leaf, resolves exact narrowed use and rejects another child at exhausted depth",
                    CoverageClaims::none()
                        .transitions(&["Configure", "IssueRoot", "IssueChild", "ResolveUse"])
                        .effects(&["Configured", "Issued", "UseResolved"]),
                ),
                scenario(
                    "grant-custody-release-at-close",
                    "grants/durable_tests.rs::a_released_owner_frees_its_lease_while_a_reference_is_still_held releases the owner's custody at its host's close while another reference is held: the store restores at once, the straggler's change, revocation, resolution and lookup are refused, a second release changes nothing, and the straggler's last drop leaves the successor's lease intact",
                    CoverageClaims::none()
                        .transitions(&["ReleaseCustody", "ReleaseCustodyAgain"])
                        .effects(&["CustodyReleased"]),
                ),
                scenario(
                    "grant-uncertain-append-then-close",
                    "grants/durable_tests.rs::an_uncertain_owner_still_releases_its_lease_at_close makes an append uncertain, refuses every later change and use, then releases the lease at the host's close so a successor restores what the store retained",
                    CoverageClaims::none()
                        .transitions(&["RecordUncertainAppend", "ReleaseUncertainCustody"])
                        .effects(&["CustodyUncertain", "CustodyReleased"]),
                ),
                scenario(
                    "grant-revoked-ancestor",
                    "grants/tests.rs::revoked_ancestor_refuses_descendant_and_invalidates_existing_publication revokes an actual root and refuses descendant use and further child issuance",
                    CoverageClaims::none()
                        .transitions(&["RevokeNew", "ResolveUse", "IssueChild"])
                        .effects(&["Revoked"]),
                ),
                scenario(
                    "grant-immutable-id-and-idempotent-revoke",
                    "grants/tests.rs::issuance_and_revocation_are_immutable_with_no_id_reuse rejects duplicate issuance before and after revocation and verifies repeated revoke does not advance revision",
                    CoverageClaims::none()
                        .transitions(&["IssueRoot", "RevokeNew", "RevokeAlready"])
                        .effects(&["Issued", "Revoked"]),
                ),
                scenario(
                    "grant-fresh-chain-lifetime",
                    "grants/tests.rs::full_chain_is_checked_at_fresh_time_without_cached_valid_state tests actual root/child lifetime boundaries with a changed owner clock and no cached valid state",
                    CoverageClaims::none()
                        .transitions(&["IssueChild", "ResolveUse"])
                        .effects(&["Issued", "UseResolved"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_meerkat_machine(),
            &[
                machine_anchor(
                    "meerkat_machine",
                    "MeerkatMachine",
                    "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
                    "authoritative MeerkatMachine command dispatch and state ownership for initialize, recover initializing, register, unregister, deferred session stage, deferred session keep-alive update, deferred session promotion, deferred session archive, deferred session drop, mob operator access resolution/restoration/profile mutation/create scope/manage scope/spawn-profile scope, reconfigure, stage filters and tools, prepare bindings, drain, interrupt, cancel boundary, cancellation, abort, wait, ingest, publish event, accept input, recover input lifecycle, classify input terminality, classify envelope, append/context starts, run preparation, primitive applied conversation/immediate, enter extraction, extraction validation passed/failed retry/exhausted, recoverable/fatal failure, retry requested, budget exhausted, steer accepted, increment attempt count, rollback staged, consume on accept, commit, fail, pending/call/finalize tool surface, retire/retired, runtime Reset, stop/stopped executor, destroy/destroyed, ensure executor, runtime notice, silent intents, recycle, MCP server lifecycle, peer ready operation, peer request, peer response, peer ingress, peer endpoint projection, session context advancement, interaction stream, product turn, ingress, supervisor trust-edge publication/revocation, trust reconcile, ops barrier, local endpoint, admission, completion, completion consumer cursors, compaction, submit op event, progress reported op, terminate op, resolve op lifecycle transition rejected feedback, notify op watcher, recover op record, classify operation terminality, classify recovered operation record, recover ops completion cursor, recover/advance completion consumer cursors, evict completed op, collect completed op, collect/enqueue, terminal records, model routing status, set model routing baseline, finite switch turn, until changed switch turn, assistant turn admission, image operation begin activate complete restore, routing approval, routing denial, scoped override, sync visibility revisions, and persistent reconfigure",
                    CoverageClaims::none()
                        .transitions(&[
                            "Initialize",
                            "RegisterSessionRetired",
                            "RegisterSessionResumesStopped",
                            "RegisterSessionNewBindingFromStopped",
                            "StageDeferredSession",
                            "UpdateDeferredSessionKeepAlive",
                            "BeginDeferredSessionPromotion",
                            "BeginDeferredSessionArchive",
                            "RestoreDeferredSessionArchive",
                            "DropDeferredSessionStaged",
                            "SetMobOperatorProfileMutation",
                            "UnregisterSessionRetired",
                            "UnregisterSessionStopped",
                            "SetModelRoutingBaselineRetired",
                            "StagePersistentFilterRetired",
                            "RequestDeferredToolsRetired",
                            "PrepareBindingsInitializing",
                            "PrepareBindingsRetired",
                            "SetPeerIngressContextRetired",
                            "SetPeerIngressContextStopped",
                            "BoundaryAppliedPublish",
                            "Reset",
                            "StopRuntimeExecutorInitializing",
                            "StopRuntimeExecutorRetired",
                            "DestroyInitializing",
                            "Destroy",
                            "RecoverInitializing",
                            "RecoverRetired",
                            "RecoverStopped",
                            "SetSilentIntentsRetired",
                            "AbortRetired",
                            "AbortStopped",
                            "WaitRetired",
                            "WaitStopped",
                            "AbortAllRetired",
                            "AbortAllStopped",
                            "PublishEventRetired",
                            "PublishEventStopped",
                            "StartConversationRunInitializing",
                            "StartImmediateAppendInitializing",
                            "PrimitiveAppliedConversation",
                            "PrimitiveAppliedImmediateCompleted",
                            "RegisterPendingOps",
                            "BoundaryCompleteCompleted",
                            "EnterExtraction",
                            "ExtractionStart",
                            "ExtractionValidationPassed",
                            "ExtractionValidationFailedRetry",
                            "ExtractionValidationFailedExhausted",
                            "ExtractionFailedTerminal",
                            "RecoverableFailure",
                            "FatalFailure",
                            "RetryRequested",
                            "BudgetExhausted",
                            "RunCompleted",
                            "RunFailed",
                            "RecoverInputLifecycleRetired",
                            "RecoverInputLifecycleStopped",
                            "QueueAcceptedRetired",
                            "QueueAcceptedStopped",
                            "SteerAcceptedRetired",
                            "SteerAcceptedStopped",
                            "StageForRunRetired",
                            "StageForRunStopped",
                            "IncrementAttemptCountRetired",
                            "IncrementAttemptCountStopped",
                            "RollbackStagedRetired",
                            "RollbackStagedStopped",
                            "ConsumeInputRetired",
                            "ConsumeInputStopped",
                            "RecoverOpsCompletionCursorRetired",
                            "RecoverOpsCompletionCursorStopped",
                            "RecoverCompletionConsumerCursorsRetired",
                            "RecoverCompletionConsumerCursorsStopped",
                            "ClassifySurfaceRequestTerminalPublishInitializing",
                            "ClassifySurfaceRequestTerminalFailedInitializing",
                            "CancelSurfaceRequestPendingInitializing",
                            "PublishSurfaceRequestPendingInitializing",
                            "RecordLiveCommandAcceptedRetired",
                            "RecordLiveCommandAcceptedStopped",
                            "RecordLiveCommandRejectedRetired",
                            "RecordLiveCommandRejectedStopped",
                            "ResolveWaitAllAdmissionAcceptedRetired",
                            "ResolveWaitAllAdmissionAcceptedStopped",
                            "RequestWaitAllRetired",
                            "RequestWaitAllStopped",
                            "CancelWaitAllRetired",
                            "CancelWaitAllStopped",
                            "SpawnDrainRetired",
                            "SpawnDrainStopped",
                            "StopDrainRetired",
                            "StopDrainStopped",
                            "StageVisibilityFilterRetired",
                            "StageVisibilityFilterStopped",
                            "CommitVisibilityFilterRetired",
                            "CommitVisibilityFilterStopped",
                            "ReplaceVisibilityStateRetired",
                            "ReplaceVisibilityStateStopped",
                            "McpServerFailedRetired",
                            "McpServerFailedStopped",
                            "PeerResponseRejectedRetired",
                            "PeerResponseRejectedStopped",
                            "AdvanceSessionContextRetired",
                            "AdvanceSessionContextStopped",
                            "InteractionStreamCompletedRetired",
                            "InteractionStreamCompletedStopped",
                            "BindSupervisorRetired",
                            "BindSupervisorStopped",
                            "RequestSupervisorTrustPublishRetired",
                            "RequestSupervisorTrustPublishStopped",
                        ])
                        .effects(&[
                            "RuntimeBound",
                            "RuntimeRetired",
                            "RuntimeDestroyed",
                            "TurnBoundaryApplied",
                            "TurnRunCompleted",
                            "TurnRunFailed",
                            "RuntimeNotice",
                            "ModelRoutingStatusChanged",
                            "SwitchTurnPersistentReconfigureRequested",
                            "ResolveAdmission",
                            "SubmitRunPrimitive",
                            "IngressAccepted",
                            "ReadyForRun",
                            "InputLifecycleNotice",
                            "IngressNotice",
                            "SilentIntentApplied",
                            "OperationTerminal",
                            "EvictCompletedRecord",
                            "SurfaceRequestAdmissionAccepted",
                            "SurfaceRequestTerminalPublish",
                            "SurfaceRequestCompleted",
                            "RejectSurfaceCall",
                            "McpServerStateChanged",
                            "PeerInteractionStateChanged",
                            "InteractionStreamStateChanged",
                            "LocalEndpointChanged",
                            "PeerProjectionChanged",
                        ]),
                ),
                machine_anchor(
                    "meerkat_public_surface",
                    "MeerkatMachine",
                    "crates/meerkat/src/meerkat_machine.rs",
                    "MeerkatMachine snapshot/diagnostic facade",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "bind-run-boundary-terminal",
                    "runtime binds, runs work, applies a boundary, and reports a terminal outcome",
                    CoverageClaims::none().effects(&["RuntimeBound"]),
                ),
                scenario(
                    "retire-reset-destroy",
                    "runtime retires, resets, stops, and destroys without reopening superseded work",
                    CoverageClaims::none().transitions(&["Reset", "Destroy"]),
                ),
                scenario(
                    "staged_visibility_apply",
                    "tool visibility staged state promotes into the committed visible revision at a boundary",
                    CoverageClaims::none(),
                ),
                scenario(
                    "turn_interrupt_and_shutdown",
                    "running work records interrupt and shutdown intent without escaping the Meerkat authority boundary",
                    CoverageClaims::none(),
                ),
                scenario(
                    "session_registration_and_binding",
                    "initialize, recover initializing, register, unregister, deferred session stage, keep-alive update, promotion, archive, drop, mob operator access resolve/restore/scope mutation, reconfigure session identity, prepare bindings, ensure executor, attach session ingress, detach ingress, drain exit, and runtime bound/retired/destroyed notices",
                    CoverageClaims::none()
                        .transitions(&[
                            "Initialize",
                            "RegisterSessionRetired",
                            "StageDeferredSession",
                            "UpdateDeferredSessionKeepAlive",
                            "RestoreDeferredSessionArchive",
                            "UnregisterSessionRetired",
                            "PrepareBindingsInitializing",
                            "PrepareBindingsRetired",
                            "DestroyInitializing",
                            "Destroy",
                            "RecoverInitializing",
                            "RecoverRetired",
                            "AttachSessionIngressRetired",
                            "AttachMobIngressRetired",
                            "DetachIngressRetired",
                        ])
                        .effects(&[
                            "RuntimeBound",
                            "RuntimeRetired",
                            "RuntimeDestroyed",
                            "RuntimeNotice",
                            "IngressNotice",
                        ]),
                ),
                scenario(
                    "input_admission_and_queueing",
                    "ingest and publish event, accept input with or without completion, classify input terminality, classify external envelope or plain event, classify peer message, peer request, peer response, and peer ingress, prepare run work, primitive applied conversation or immediate, enter extraction, extraction validation passed, recoverable or fatal failure, budget exhausted, steer accepted, increment attempt count, consume on accept, enqueue classified entry, resolve admission, submit admitted ingress effect, post admission signal, and input or ingress notices",
                    CoverageClaims::none()
                        .transitions(&[
                            "PrimitiveAppliedConversation",
                            "EnterExtraction",
                            "ExtractionValidationPassed",
                            "RecoverableFailure",
                            "FatalFailure",
                            "BudgetExhausted",
                        ])
                        .effects(&[
                            "ResolveAdmission",
                            "SubmitAdmittedIngressEffect",
                            "SubmitRunPrimitive",
                            "IngressAccepted",
                            "PostAdmissionSignal",
                            "IngressNotice",
                            "PeerIngressClassified",
                        ]),
                ),
                scenario(
                    "ops_completion_and_waiters",
                    "abort, wait, abort all, peer ready operation, request cancellation at boundary, completion produced/resolved, wait all satisfied, collect completed result, recover op record, classify operation terminality, classify recovered operation record, recover ops completion cursor, recover/advance completion consumer cursors, evict completed op, collect completed op, submit op event, resolve op lifecycle transition rejected feedback, notify op watcher, reject surface call, retain discard or evict completed terminal records",
                    CoverageClaims::none()
                        .transitions(&["BoundaryCompleteCompleted"])
                        .effects(&[
                            "CompletionResolved",
                            "RetainTerminalRecord",
                            "DiscardRecoveredOperationRecord",
                            "OperationTerminal",
                            "EvictCompletedRecord",
                            "CompletionProduced",
                            "WaitAllSatisfied",
                            "CollectCompletedResult",
                            "SurfaceRequestCompleted",
                            "RejectSurfaceCall",
                        ]),
                ),
                scenario(
                    "realtime_connection_projection",
                    "MCP server connection outcomes and reload, session context advancement, and interaction stream reservation, attachment, completion, expiry, and early closure in the Attached runtime phase",
                    CoverageClaims::none().transitions(&[
                        "McpServerConnectedAttached",
                        "McpServerFailedAttached",
                        "McpServerDisconnectedAttached",
                        "McpServerReloadAttached",
                        "AdvanceSessionContextAttached",
                        "InteractionStreamReservedAttached",
                        "InteractionStreamAttachedAttached",
                        "InteractionStreamCompletedAttached",
                        "InteractionStreamExpiredAttached",
                        "InteractionStreamClosedEarlyAttached",
                    ]),
                ),
                scenario(
                    "product_turn_streaming",
                    "runtime Reset from Initializing, Idle, Attached, or Retired returns to Idle and emits the Reset runtime notice",
                    CoverageClaims::none().transitions(&["Reset"]),
                ),
                scenario(
                    "recycle_and_compaction",
                    "recycle from idle or retired, initiate recycle, check compaction, and re-enter ready runtime ownership without preserving stale completed records",
                    CoverageClaims::none()
                        .transitions(&["RunCompleted"])
                        .effects(&["RuntimeRetired", "InitiateRecycle", "CheckCompaction"]),
                ),
                scenario(
                    "model_routing_and_image_operation",
                    "set model routing baseline, request finite switch turn, request until changed switch turn, admit model routing assistant turn, begin image operation, activate image operation override, complete image operation, restore image operation override, project model routing status changed, switch turn denied, switch turn persistent reconfigure requested, switch turn finite override activated/restored, image operation phase changed/denied, and model routing approval terminalized",
                    CoverageClaims::none().effects(&[
                        "ModelRoutingStatusChanged",
                        "SwitchTurnDenied",
                        "SwitchTurnPersistentReconfigureRequested",
                        "SwitchTurnFiniteOverrideActivated",
                        "SwitchTurnFiniteOverrideRestored",
                        "ImageOperationPhaseChanged",
                        "ImageOperationDenied",
                        "ModelRoutingApprovalTerminalized",
                        "OperationTerminal",
                    ]),
                ),
                scenario(
                    "live_topology_and_supervision",
                    "supervisor trust-edge publication and revocation through PublishSupervisorTrustEdge and RevokeSupervisorTrustEdge",
                    CoverageClaims::none()
                        .effects(&["PublishSupervisorTrustEdge", "RevokeSupervisorTrustEdge"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_mob_machine(),
            &[
                machine_anchor(
                    "mob_handle_surface",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/handle.rs",
                    "identity-first public MobMachine handle surface for ensure member, reconcile, and member command routing",
                    CoverageClaims::none(),
                ),
                machine_anchor(
                    "mob_actor_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor.rs",
                    "MobMachine actor authority and command execution for wire, unwire, spawn, ensure member, reconcile, observe runtime, submit work, retire, recover durable incarnations, complete, mark completed, stop/stopped, resume, force cancel, subscribe events, shutdown, classify exact autonomous shutdown interruption versus terminal retirement anchors and kept durable runs, destroy, terminalized member, record operator action provenance, flow, run, create frame seed, create loop seed, project frame phase, project loop state, orchestrator, coordinator, cleanup, append failure ledger, escalate supervisor, peer, progress, notices, kickoff pending/replay and resolve started/callback pending/failed/clear, wiring graph, and session binding",
                    CoverageClaims::none()
                        .transitions(&[
                            "ReconcileStopped",
                            "ReconcileCompleted",
                            "KickoffMarkPending",
                            "KickoffMarkPendingReplayRunning",
                            "KickoffMarkPendingReplayStopped",
                            "KickoffMarkPendingReplayCompleted",
                            "KickoffResolveStartedStopped",
                            "KickoffResolveStartedCompleted",
                            "KickoffResolveCallbackPendingStopped",
                            "KickoffResolveCallbackPendingCompleted",
                            "KickoffClearStopped",
                            "KickoffClearCompleted",
                            "RetireMember",
                            "RetireRunningReleasing",
                            "RetireRunningPreservingBinding",
                            "RetireRunningNoBinding",
                            "RetireStoppedReleasing",
                            "RetireStoppedPreservingBinding",
                            "RetireStoppedNoBinding",
                            "RetireAbsentRunning",
                            "RetireAbsentStopped",
                            "RetireAbsentCompleted",
                            "RetireAbsentDestroyed",
                            "MarkCompleted",
                            "DestroyMob",
                            "RecordOperatorActionProvenanceStopped",
                            "RecordOperatorActionProvenanceCompleted",
                            "ResumeStopped",
                            "ClearSupervisorAuthorityForDestroy",
                            "SubscribeMobEventsStopped",
                            "SubscribeMobEventsCompleted",
                            "ShutdownStopped",
                            "ShutdownCompleted",
                            "StopOrchestratorStopped",
                            "StopOrchestratorCompleted",
                            "ResumeOrchestratorStopped",
                            "ResumeOrchestratorCompleted",
                            "DestroyOrchestratorStopped",
                            "DestroyOrchestratorCompleted",
                            "RetireAllStopped",
                            "RetireAllCompleted",
                            "ResolveAutonomousShutdownMemberActionLocalTerminalRetryAnchorRunning",
                            "ResolveAutonomousShutdownMemberActionLocalTerminalRetryAnchorStopped",
                            "ResolveAutonomousShutdownMemberActionLocalTerminalRetryAnchorCompleted",
                            "ResolveAutonomousShutdownMemberActionPeerOnlyTerminalRetryAnchorRunning",
                            "ResolveAutonomousShutdownMemberActionPeerOnlyTerminalRetryAnchorStopped",
                            "ResolveAutonomousShutdownMemberActionPeerOnlyTerminalRetryAnchorCompleted",
                            "ResolveAutonomousShutdownMemberActionPlacedTerminalRetryAnchorRunning",
                            "ResolveAutonomousShutdownMemberActionPlacedTerminalRetryAnchorStopped",
                            "ResolveAutonomousShutdownMemberActionPlacedTerminalRetryAnchorCompleted",
                            "ResolveAutonomousShutdownMemberActionInterruptRunning",
                            "ResolveAutonomousShutdownMemberActionInterruptStopped",
                            "ResolveAutonomousShutdownMemberActionInterruptCompleted",
                            "ResolveAutonomousShutdownMemberActionKeepForResumeRunning",
                            "ResolveAutonomousShutdownMemberActionKeepForResumeStopped",
                            "ResolveAutonomousShutdownMemberActionKeepForResumeCompleted",
                        ])
                        .effects(&[
                            "AppendOperatorActionProvenance",
                            "AppendFailureLedger",
                            "FlowTerminalized",
                            "FlowRunTerminal",
                            "EscalateSupervisor",
                            "AutonomousShutdownMemberActionResolved",
                        ]),
                ),
                machine_anchor(
                    "mob_owner_bridge_cleanup_authority",
                    "MobMachine",
                    "crates/meerkat-mob-mcp/src/lib.rs",
                    "MobMachine owner bridge session cleanup authority for owner bridge cleanup requires owner and implicit delegation requires owner invariants",
                    CoverageClaims::none().invariants(&[
                        "owner_bridge_cleanup_requires_owner",
                        "implicit_delegation_requires_owner",
                        "implicit_delegation_requires_cleanup",
                    ]),
                ),
                machine_anchor(
                    "mob_coordination_board_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/coordination.rs",
                    "MobMachine coordination board authority: record work intent, record resource claim, update coordination work intent status planned active blocked completed cancelled, update coordination resource claim status active released expired cancelled, observe coordination resource claim overlap, and the recorded/status-changed/overlap-observed coordination effects",
                    CoverageClaims::none()
                        .transitions(&[
                            "RecordCoordinationWorkIntent",
                            "RecordCoordinationResourceClaim",
                            "UpdateCoordinationWorkIntentPlanned",
                            "UpdateCoordinationWorkIntentActive",
                            "UpdateCoordinationWorkIntentBlocked",
                            "UpdateCoordinationWorkIntentCompleted",
                            "UpdateCoordinationWorkIntentCancelled",
                            "UpdateCoordinationResourceClaimActive",
                            "UpdateCoordinationResourceClaimReleased",
                            "UpdateCoordinationResourceClaimExpired",
                            "UpdateCoordinationResourceClaimCancelled",
                            "ObserveCoordinationResourceClaimOverlap",
                        ])
                        .effects(&[
                            "WorkIntentRecorded",
                            "ResourceClaimRecorded",
                            "WorkIntentStatusChanged",
                            "ResourceClaimStatusChanged",
                            "ResourceClaimOverlapObserved",
                        ]),
                ),
                machine_anchor(
                    "mob_operator_admission_authority",
                    "MobMachine",
                    "crates/meerkat-mob-mcp/src/agent_tools.rs",
                    "MobMachine operator-admission authority for the mob tool surface: resolve create mob admission from the create-mobs capability observation and resolve profile mutation admission from the mutate-profiles capability observation, emitting the create-mob and profile-mutation admission resolved verdicts the surface mirrors (denied -> access denied)",
                    CoverageClaims::none().effects(&[
                        "CreateMobAdmissionResolved",
                        "ProfileMutationAdmissionResolved",
                    ]),
                ),
                machine_anchor(
                    "mob_membership_classifier_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor.rs",
                    "MobMachine membership and runtime-incarnation classifiers owned by the actor: probe member admission duplicate, admitted or refused as an identity entry's name without entry custody from machine-owned binding, pending-spawn and entry state; compute respawn generation successor; reconcile desired workers to spawn retain or retire against current bindings, never an identity entry, emitting member spawn required, member retain required, and member retire required; set and observe external member rebind capability available or unavailable; classify turn timeout disposition detached canceled or retryable; and seed orphan budget once at startup, emitting the member admission probed, respawn generation computed, external member rebind capability, and turn timeout disposition classified effects",
                    CoverageClaims::none()
                        .transitions(&[
                            "RetireMember",
                            "RetireRunningReleasing",
                            "RetireRunningPreservingBinding",
                            "RetireRunningNoBinding",
                            "RetireStoppedReleasing",
                            "RetireStoppedPreservingBinding",
                            "RetireStoppedNoBinding",
                        ])
                        .effects(&[
                            "MemberAdmissionProbed",
                            "RespawnGenerationComputed",
                            "TurnTimeoutDispositionClassified",
                            "MemberSpawnRequired",
                            "MemberRetainRequired",
                            "MemberRetireRequired",
                        ]),
                ),
                machine_anchor(
                    "mob_identity_entry_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor/identity_entry_admission.rs",
                    "MobMachine identity entries realized by the actor: refuse an agent-lane member command addressed to an identity entry from the resolved agent lane member admission, and adopt a legacy member as an identity entry from the shell's observation of its spawn row, journaling the adoption before it commits; the entry is seated or unseated with a typed cause, spared by the worker reconcile, and its custody belongs to an open spawn ladder, placed only for an entry hosted on its first use, emitting the agent lane member admission resolved and legacy identity entry adoption resolved effects",
                    CoverageClaims::none()
                        .transitions(&[
                            "AdoptLegacyIdentityEntryAdopted",
                            "AdoptLegacyIdentityEntryAdoptedUnlisted",
                            "AdoptLegacyIdentityEntryNameHeldByWorker",
                            "AdoptLegacyIdentityEntryRetireUnadopted",
                            "AdoptLegacyIdentityEntryNotAdoptable",
                            "AdoptLegacyIdentityEntryStaleObservation",
                            "AdoptLegacyIdentityEntryNotSeated",
                            "AdoptLegacyIdentityEntryAlreadyAnEntry",
                            "AdoptLegacyIdentityEntryNonAuthoritative",
                            "AdoptLegacyIdentityEntryOtherCustody",
                            "ResolveAgentLaneMemberAdmissionAdmittedRunning",
                            "ResolveAgentLaneMemberAdmissionIdentityMemberRunning",
                            "ResolveAgentLaneMemberAdmissionUnreadableNameRunning",
                        ])
                        .effects(&[
                            "LegacyIdentityEntryAdoptionResolved",
                            "AgentLaneMemberAdmissionResolved",
                        ])
                        .invariants(&[
                            "entry_is_seated_or_has_an_unseated_cause",
                            "placed_entry_custody_is_hosted_on_first_use",
                            "worker_reconcile_spares_entries",
                            "entry_custody_ladder_is_open",
                        ]),
                ),
                machine_anchor(
                    "mob_declared_apply_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor/declared_apply.rs",
                    "MobMachine declared apply realized by the actor: decide one verdict per declared identity from the declaration and member facts and realize it (a Dormant seat, on the entry's archived session when it has one, a same-session restamp, a rotation, a role hold or a typed refusal), refusing every identity of a candidate composition; seal a complete declared roster, marking every unlisted Declared entry whose member is seated and refusing the seal while an unseated one remains, which the one-entry unlist ends first on the seal's own step (each end named by the identity ended effect), leaving one whose spawn is in flight to a later seal, and retire each marked member with the cause Unlisted, whose start row records the mark for replay; unlist one roster-owned identity alone the same way, reading and changing no other entry, and leave it to a later unlist while a spawn, retirement, removal or held construction of it is in flight; answer a store-owned update of an archived identity, or of one awaiting its host's preparation, record only; take a Declared entry over for a host's adoption before the identity reconciler acts on its member, marking it while its member is seated so that the end of the member's retirement, whose start row records the cause HostAdopted for replay, ends the entry, ending an unseated one at once, and leaving it to the reconciler's next pass while a member step of it is in flight, and seal no entry whose identity a host's intent row names (it neither marks one nor refuses the seal for one); let an archived session record go when the session is lost or the host asked for a fresh life; an unseated cause belongs to an entry no member holds, an unlisted mark to a seated Declared entry whose member has no spawn in flight, a takeover mark to a seated Declared entry, an archived session record to an identity no member holds, and an entry awaiting its held creation was never created, emitting the identity entry declared, declared roster sealed, declared roster seal refused, identity entry unlisted, identity ended, identity entry taken over and archived session forgotten effects",
                    CoverageClaims::none()
                        .transitions(&[
                            "DeclareIdentityEntryKept",
                            "DeclareIdentityEntrySeatOwed",
                            "DeclareIdentityEntryHostedOnFirstUse",
                            "DeclareIdentityEntryAwaitHeldCreation",
                            "DeclareIdentityEntryPreparationPending",
                            "DeclareIdentityEntryRuntimeModeRestamp",
                            "DeclareIdentityEntryRoleMigrate",
                            "DeclareIdentityEntryRoleRotate",
                            "DeclareIdentityEntryRoleMigrationHeld",
                            "DeclareIdentityEntryLifecycleInFlight",
                            "DeclareIdentityEntryRefusedNameHeldByWorker",
                            "DeclareIdentityEntryRefusedHostAdopted",
                            "DeclareIdentityEntryRefusedNonAuthoritative",
                            "DeclareIdentityEntryRefusedNameOwnedByCreated",
                            "DeclareIdentityEntryRefusedNameTombstoned",
                            "DeclareIdentityEntryRefusedNameUnreadable",
                            "DeclareIdentityEntryMobNotRunningStopped",
                            "DeclareIdentityEntryMobNotRunningCompleted",
                            "DeclareIdentityEntryMobNotRunningDestroyed",
                            "SealDeclaredRosterSealed",
                            "SealDeclaredRosterNonAuthoritative",
                            "SealDeclaredRosterMobNotRunningStopped",
                            "SealDeclaredRosterMobNotRunningCompleted",
                            "SealDeclaredRosterMobNotRunningDestroyed",
                            "RecoverIdentityEntryRetiringMarkedRunning",
                            "ForgetArchivedSession",
                            "DeclareIdentityEntryRecordOnly",
                            "UnlistIdentityEntryRetiring",
                            "UnlistIdentityEntryRemoved",
                            "UnlistIdentityEntryDeferred",
                            "UnlistIdentityEntryNotADeclaredEntry",
                            "UnlistIdentityEntryNonAuthoritative",
                            "TakeOverIdentityEntryAdopting",
                            "TakeOverIdentityEntryEnded",
                            "TakeOverIdentityEntryDeferred",
                            "TakeOverIdentityEntryNotADeclaredEntry",
                            "TakeOverIdentityEntryNonAuthoritative",
                            "RecoverIdentityEntryAdoptingMarkedRunning",
                            "SealDeclaredRosterRefused",
                        ])
                        .effects(&[
                            "IdentityEntryDeclared",
                            "DeclaredRosterSealed",
                            "ArchivedSessionForgotten",
                            "IdentityEntryUnlisted",
                            "IdentityEntryTakenOver",
                            "IdentityEnded",
                            "DeclaredRosterSealRefused",
                        ])
                        .invariants(&[
                            "unseated_entry_is_not_a_member",
                            "retiring_entry_is_a_declared_entry",
                            "adopting_entry_is_a_seated_declared_entry",
                            "marked_entry_has_no_spawn_in_flight",
                            "held_creation_entry_was_never_created",
                            "archived_session_record_is_unseated",
                            "role_hold_belongs_to_an_entry",
                        ]),
                ),
                machine_anchor(
                    "mob_created_identity_entry_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/created_identity.rs",
                    "MobMachine created identity entries realized by the shell at a start: recover each created entry row of the identity store from its presence and the replayed journal after the replay and before the boot plan (a present row of a seated local member records it a Created entry, a present row whose member the journal shows retired records the entry owed its seat with its member's last session as its revival record, a row pending its host's preparation records it unseated for that preparation unless the replay seats the published construction of a `constructed` one, a removed row reserves the name as a tombstone, and an unreadable row, a row the replay contradicts or a member row whose origin token this build does not know reserves the name as unreadable), then seat a created entry owed its seat again, Dormant, on its archived session under created custody, and settle the row of a published construction; no spawn takes a reserved name or the entry of another origin, a tombstoned name is never an entry or a member, and created custody belongs to an open ladder of a Created entry, never beside entry custody",
                    CoverageClaims::none()
                        .transitions(&[
                            "RecoverCreatedIdentityEntrySeatedRunning",
                            "RecoverCreatedIdentityEntrySeatedStopped",
                            "RecoverCreatedIdentityEntryRetiredRunning",
                            "RecoverCreatedIdentityEntryRetiredStopped",
                            "RecoverCreatedIdentityEntryPendingRunning",
                            "RecoverCreatedIdentityEntryPendingStopped",
                            "RecoverCreatedIdentityEntryTombstoneRunning",
                            "RecoverCreatedIdentityEntryTombstoneStopped",
                            "RecoverCreatedIdentityEntryUnreadableRunning",
                            "RecoverCreatedIdentityEntryUnreadableStopped",
                            "ProbeMemberAdmissionIdentityMemberOfAnotherOriginRunning",
                            "ProbeMemberAdmissionIdentityNameReservedRunning",
                        ])
                        .invariants(&[
                            "tombstone_is_never_an_entry",
                            "entry_custodies_are_disjoint",
                        ]),
                ),
                machine_anchor(
                    "mob_identity_change_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/identity_change.rs",
                    "MobMachine identity changes realized by the store-owned writer: a change's commit step decides its admission on its prepared authority from the facts the shell observed there (the store's receipt of the operation, the consent's form, whether a decision's permit binds the change and admits a commit now, whether the requester is the host operator, whether an agent requester's grant is current through its prepared check at this final sink, and whether a store-owned update's expected spec is its identity's current one), records each new store-owned entry (origin Created, unseated with the cause MobMachine derives from the request's facts: its host preparation pending, hosted on its first use, held for its host's creation or its seat owed) or refuses its name typed (an unlisted roster-owned identity's archived session record holds it), and only then stages the seats and writes the change's one store transaction; a refusal anywhere leaves the prepared authority unapplied and writes nothing; one identity's removal ends a held construction of it in the same step, and its archive is refused while it awaits its host's preparation; and the host holds or releases the mob's changes",
                    CoverageClaims::none()
                        .transitions(&[
                            "AdmitIdentityChangeAdmitted",
                            "AdmitIdentityChangeReplayed",
                            "AdmitIdentityChangeOperationReused",
                            "AdmitIdentityChangeNonAuthoritative",
                            "AdmitIdentityChangeChangesHeld",
                            "AdmitIdentityChangeDecisionUnbound",
                            "AdmitIdentityChangeDecisionExpired",
                            "AdmitIdentityChangeImportedNotHostOperator",
                            "AdmitIdentityChangeGrantRevoked",
                            "AdmitIdentityChangeStaleSpec",
                            "RecordCreatedIdentityEntryRecorded",
                            "RecordCreatedIdentityEntryNameHeldByIdentity",
                            "RecordCreatedIdentityEntryNameHeldByWorker",
                            "RecordCreatedIdentityEntryNameTombstoned",
                            "RecordCreatedIdentityEntryNameUnreadable",
                            "SetIdentityChangesHeldRunning",
                            "RemoveIdentityEntryRetiring",
                            "RemoveIdentityEntryRemoved",
                            "ArchiveIdentityEntryArchiving",
                            "ArchiveIdentityEntryArchived",
                            "ArchiveIdentityEntryOwnedByRoster",
                            "ArchiveIdentityEntryPreparationPending",
                            "UnarchiveIdentityEntryRestored",
                            "UnarchiveIdentityEntryNotArchived",
                        ])
                        .effects(&[
                            "IdentityChangeAdmissionResolved",
                            "CreatedIdentityEntryRecorded",
                            "IdentityEntryChangeResolved",
                            "IdentityEnded",
                        ])
                        .invariants(&[
                            "archived_entry_is_store_owned",
                            "entry_ending_marks_are_seated_and_disjoint",
                        ]),
                ),
                machine_anchor(
                    "mob_owned_identity_edge_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/owned_edges.rs",
                    "MobMachine owned edges realized by the shell: a store-owned identity's change declares the edges its peers list (each owned by the declaring identity, its other end an identity of either custody; an edge an identity owns already gives no second custody) and ends the edges its owner's change removes, in the change's own step, whose store transaction writes the owner's row; the host's policy reload ends an edge its peer rules now deny, naming its owner; the removal of either end ends the identity's edges in the removal's own step, whose store transaction writes the owners' rows with the tombstone; the mob's reset and destroy end every one; an owned edge is in force while both its ends are identity entries, and only an edge in force is realized by a seat, a spawn or a realization pass and refused a plain unwire, so a worker that takes an unlisted end's free name is no end of it; an archive or an unlisting of an end leaves the edge declared and unrealized, and a seat or a re-listing realizes it again; and the boot recovers each owned edge from its owner's row, as an import restores the edges of the rows it restores",
                    CoverageClaims::none()
                        .transitions(&[
                            "DeclareOwnedIdentityEdgeDeclared",
                            "DeclareOwnedIdentityEdgeAlreadyOwned",
                            "DeclareOwnedIdentityEdgePeerUnknown",
                            "DeclareOwnedIdentityEdgeOwnerInvalid",
                            "EndOwnedIdentityEdgeEnded",
                            "EndOwnedIdentityEdgeNotOwner",
                            "EndOwnedIdentityEdgeAbsent",
                            "EndOwnedIdentityEdgeNonAuthoritative",
                            "EndOwnedIdentityEdgeChangesHeld",
                            "AdmitMemberUnwireAdmittedRunning",
                            "AdmitMemberUnwireOwnedEdgeRunning",
                            "RecoverOwnedIdentityEdgeRecoveredRunning",
                            "RecoverOwnedIdentityEdgeSkippedRunning",
                            "AdmitOwnedEdgeRealizationRealizeRunning",
                            "AdmitOwnedEdgeRealizationNotOwnedRunning",
                            "AdmitOwnedEdgeRealizationEndNotAnIdentityRunning",
                            "RestoreOwnedIdentityEdgeRestored",
                            "RestoreOwnedIdentityEdgeSkipped",
                        ])
                        .effects(&[
                            "OwnedIdentityEdgeDeclared",
                            "OwnedIdentityEdgeEnded",
                            "MemberUnwireAdmissionResolved",
                            "OwnedEdgeRealizationResolved",
                            "OwnedIdentityEdgeRestored",
                        ])
                        .invariants(&[
                            "owned_edge_owner_is_a_store_owned_end",
                            "owned_edge_joins_no_tombstone",
                        ]),
                ),
                machine_anchor(
                    "mob_identity_adoption_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/adoption.rs",
                    "MobMachine adoption into store custody realized by the shell: one identity change moves a roster-owned identity (seated on a local member bound to a session, or owed its seat) or a worker member (seated, local, bound to a session, spawned with no profile or model override, at the generation its host observed) into store custody as a Created entry, its member's runtime, generation and session untouched; the change's store transaction writes the identity's row (the spec, provenance adopted with its former spawner, and the owned edges the step declares from the member's current edges to identities), the member's binding row with the Created origin, whose fold makes the member a host root, and the receipt; a member step in flight, an open declared apply, a changes hold and a candidate composition adopt nothing, and any other shape is not adoptable, with its reason",
                    CoverageClaims::none()
                        .transitions(&[
                            "AdoptIdentityIntoStoreAdopted",
                            "AdoptIdentityIntoStoreNotAdoptable",
                            "AdoptIdentityIntoStorePredecessorMismatch",
                            "AdoptIdentityIntoStoreAdmissionUnsettled",
                            "AdoptIdentityIntoStoreDeclaredApplyOpen",
                            "AdoptIdentityIntoStoreNameUnreadable",
                            "AdoptIdentityIntoStoreNameTombstoned",
                            "AdoptIdentityIntoStoreNonAuthoritative",
                            "AdoptIdentityIntoStoreChangesHeld",
                        ])
                        .effects(&["IdentityAdoptionResolved"]),
                ),
                machine_anchor(
                    "mob_identity_downgrade_cycle_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/created_set.rs",
                    "MobMachine downgrade cycle realized by the shell: the host operator's purge, under held identity changes, of a mob whose scan reads rows, removes the mob's rows of schema version 2 and later in one store transaction only when their digest is the export's, and never a session or a journal row, after which every identity change is refused until the mob restarts; a start whose scan reads no row of a Created entry's name reserves the name as unreadable and rowless, so nothing acts on it and no seat binds it; and the host operator's import restores each exported record (a seated local member in place, a plain one only on the session the record names, an entry owed its seat on its archived session, a pending or archived record as recorded, a tombstone, and a roster's adopted identity by the adoption's step), writing the rows, the binding rows and the receipt in one store transaction and reporting a name another holder keeps",
                    CoverageClaims::none()
                        .transitions(&[
                            "AdmitIdentityChangeRowsPurged",
                            "PurgeIdentityRowsPurged",
                            "PurgeIdentityRowsNonAuthoritative",
                            "PurgeIdentityRowsReplayed",
                            "PurgeIdentityRowsOperationReused",
                            "PurgeIdentityRowsRowsPurged",
                            "PurgeIdentityRowsNotHostOperator",
                            "PurgeIdentityRowsChangesNotHeld",
                            "PurgeIdentityRowsNothingToPurge",
                            "RecoverRowlessCreatedEntryReservedRunning",
                            "RecoverRowlessCreatedEntryKeptRunning",
                            "ImportIdentityRecordRestoredInPlace",
                            "ImportIdentityRecordRestoredOwedSeat",
                            "ImportIdentityRecordRestoredPending",
                            "ImportIdentityRecordRestoredArchived",
                            "ImportIdentityRecordRestoredTombstone",
                            "ImportIdentityRecordRestoredByAdoption",
                            "ImportIdentityRecordUnchanged",
                            "ImportIdentityRecordNameTakenMeanwhile",
                            "ImportIdentityRecordUnsettled",
                        ])
                        .effects(&["IdentityRowsPurgeResolved", "IdentityRecordImportResolved"])
                        .invariants(&["created_origin_without_row_is_unreadable"]),
                ),
                machine_anchor(
                    "mob_identity_preparation_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/identity_preparation.rs",
                    "MobMachine host preparation realized by the shell: an identity never seated whose host's rule requires its preparation is unseated for it (a roster-owned one by the declared apply, derived again at each apply, a store-owned one by its create, from its row at a start), and a delivery to it is refused retryable; a settle without a construction commits its receipt and its row and leaves the entry owed its seat, which the shell seats Dormant from its spec or embodies for an owed kickoff, and a `constructed` preparation refuses that settle; a host asks for a held construction of the identity, an attempt the mob owns whose spawn ladder alone may open for the entry, and a settle naming that attempt, decided before its deadline and binding the identity's spec, accepts its activation, journaled by the settle's receipt; from then on no abort, expiry or newer attempt replaces it, and only the membership commit that publishes the construction or its failed publication ends it; an abort, the deadline or a refused construction ends a held attempt with the entry still pending, and an identity holds at most one attempt, emitting the construction resolved, settle resolved and construction ended effects",
                    CoverageClaims::none()
                        .transitions(&[
                            "BeginPreparationConstructionHeld",
                            "BeginPreparationConstructionNotPending",
                            "BeginPreparationConstructionNotConstructed",
                            "BeginPreparationConstructionConstructionOpen",
                            "SettleHostPreparationSeat",
                            "SettleHostPreparationActivationAccepted",
                            "SettleHostPreparationNotPending",
                            "SettleHostPreparationConstructionRequired",
                            "SettleHostPreparationConstructionOpen",
                            "SettleHostPreparationStaleAttempt",
                            "SettleHostPreparationExpired",
                            "SettleHostPreparationMismatch",
                            "SettleHostPreparationActivationPending",
                            "EndPreparationConstructionEndedRunning",
                            "EndPreparationConstructionNotOpenRunning",
                            "EndPreparationConstructionActivationPendingRunning",
                        ])
                        .effects(&[
                            "PreparationConstructionResolved",
                            "PreparationSettleResolved",
                            "PreparationConstructionEnded",
                        ])
                        .invariants(&["construction_is_held_or_activating"]),
                ),
                machine_anchor(
                    "mob_identity_entry_respawn_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor.rs",
                    "MobMachine refuses a fresh-life respawn of an identity entry's member in every phase an entry lives in, realized by the actor: the respawn routes on that verdict, respawning an entry's member on its own session, and the retire-then-spawn admission answers the refusal typed, emitting the respawn refused effect",
                    CoverageClaims::none()
                        .transitions(&[
                            "RespawnIdentityEntryRefusedRunning",
                            "RespawnIdentityEntryRefusedStopped",
                            "RespawnIdentityEntryRefusedCompleted",
                        ])
                        .effects(&["RespawnRefused"]),
                ),
                machine_anchor(
                    "mob_rotation_target_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor/dormant_seat.rs",
                    "MobMachine rotation targets realized by the actor: a same-session successor starts its retirement archive-only on the member's kept binding with its rotation recorded in one step, and its terminal seats the next incarnation Dormant on the same session after the shell released the runtime and kept the session; a restart records a rotation again from its retirement's start row and re-drives it; the intent and its target are recorded together, and a same-session rotation keeps its binding",
                    CoverageClaims::none()
                        .transitions(&[
                            "BeginMemberRotationSameSessionRunning",
                            "CommitMemberRotationSameSessionRunning",
                            "CommitMemberRotationSameSessionStopped",
                            "CommitMemberRotationSameSessionKickoffRunning",
                            "CommitMemberRotationSameSessionKickoffStopped",
                            "RecoverMemberRotationIntentFreshSessionRunning",
                            "RecoverMemberRotationIntentSameSessionRunning",
                            "RecoverMemberRotationIntentDestroyingRunning",
                        ])
                        .invariants(&[
                            "rotation_target_recorded_with_its_intent",
                            "same_session_rotation_keeps_its_binding",
                        ]),
                ),
                machine_anchor(
                    "mob_scoped_release_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor/member_wake.rs",
                    "MobMachine scoped member release realized by the actor: a release scoped to a member incarnation that is not the current one on its session is classified stale and releases nothing",
                    CoverageClaims::none().transitions(&[
                        "ClassifyMemberReleaseStaleRunning",
                        "ClassifyMemberReleaseStaleStopped",
                        "ClassifyMemberReleaseStaleCompleted",
                        "ClassifyMemberReleaseStaleDestroyed",
                    ]),
                ),
                machine_anchor(
                    "mob_member_release_close_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/actor/member_wake.rs",
                    "MobMachine member release close realized by the actor: the incarnation whose registration a release closes is marked as closing in the step that starts the close, no runtime retire is routed to it while the mark stands, and the close's commit reports its end, a closed registration making the member dormant whatever a release of that registration would be answered by then and a close that closed nothing ending the mark alone",
                    CoverageClaims::none()
                        .transitions(&[
                            "BeginMemberReleaseCloseRunning",
                            "BeginMemberReleaseCloseStopped",
                            "BeginMemberReleaseCloseCompleted",
                            "ResolveMemberReleaseClosedRunning",
                            "ResolveMemberReleaseClosedStopped",
                            "ResolveMemberReleaseClosedCompleted",
                            "ResolveMemberReleaseClosedStaleRunning",
                            "ResolveMemberReleaseClosedStaleStopped",
                            "ResolveMemberReleaseClosedStaleCompleted",
                            "ResolveMemberReleaseClosedStaleDestroyed",
                            "EndMemberReleaseCloseRunning",
                            "EndMemberReleaseCloseStopped",
                            "EndMemberReleaseCloseCompleted",
                            "EndMemberReleaseCloseDestroyed",
                        ])
                        .invariants(&["release_closing_follows_the_phase"]),
                ),
                machine_anchor(
                    "mob_flow_fault_topology_escalation_authority",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/flow.rs",
                    "MobMachine flow-step fault, topology-edge, and supervisor-escalation classifiers owned by the flow engine: classify step output fault retry or terminal malformed json into a step fault disposition; evaluate topology edge rule allow deny or default into a policy decision verdict; and escalate to supervisor target found with a real supervisor identity or no eligible target, emitting the step output fault classified, topology edge verdict resolved, supervisor escalation requested, and supervisor escalation failed effects",
                    CoverageClaims::none().effects(&[
                        "FlowStepTerminal",
                        "EscalateSupervisor",
                        "StepOutputFaultClassified",
                        "SupervisorEscalationRequested",
                        "SupervisorEscalationFailed",
                        "TopologyEdgeVerdictResolved",
                    ]),
                ),
            ],
            &[
                scenario(
                    "coordination-board-records-and-overlap",
                    "record coordination work intent and resource claim, update coordination work intent and resource claim status across planned active blocked completed cancelled released expired, and observe coordination resource claim overlap with recomputed revision and event sequence",
                    CoverageClaims::none().transitions(&[
                        "RecordCoordinationWorkIntent",
                        "RecordCoordinationResourceClaim",
                        "UpdateCoordinationWorkIntentPlanned",
                        "UpdateCoordinationWorkIntentActive",
                        "UpdateCoordinationWorkIntentBlocked",
                        "UpdateCoordinationWorkIntentCompleted",
                        "UpdateCoordinationWorkIntentCancelled",
                        "UpdateCoordinationResourceClaimActive",
                        "UpdateCoordinationResourceClaimReleased",
                        "UpdateCoordinationResourceClaimExpired",
                        "UpdateCoordinationResourceClaimCancelled",
                        "ObserveCoordinationResourceClaimOverlap",
                    ]),
                ),
                scenario(
                    "spawn-work-terminal",
                    "member spawn, ensure member, reconcile, runtime-ready observation, work submission, and terminal work closure",
                    CoverageClaims::none(),
                ),
                scenario(
                    "retire-recover-destroy",
                    "member retires, the retire of an absent identity is answered in every phase, durable incarnation recovery preserves monotone identity history, stops/stopped, resumes, shuts down, and destroys cleanly",
                    CoverageClaims::none().transitions(&[
                        "RetireMember",
                        "RetireRunningReleasing",
                        "RetireRunningPreservingBinding",
                        "RetireRunningNoBinding",
                        "RetireStoppedReleasing",
                        "RetireStoppedPreservingBinding",
                        "RetireStoppedNoBinding",
                        "RetireAbsentRunning",
                        "RetireAbsentStopped",
                        "RetireAbsentCompleted",
                        "RetireAbsentDestroyed",
                        "StopRunning",
                        "ResumeStopped",
                        "RespawnRunning",
                        "RespawnIdentityEntryRefusedRunning",
                        "RespawnIdentityEntryRefusedStopped",
                    ]),
                ),
                scenario(
                    "member-custody-degraded",
                    "a mob start that cannot restore a seated member's custody for a cause of the member's own records the member degraded (the restore and its cause) in every live phase, a later record replaces the cause, a re-attempt that restores it resolves the record, a record for an unseated identity or in a destroyed mob changes nothing, and an ended seat or a destroy takes the record (crates/meerkat-machine-schema/tests/mob_machine_member_custody_region.rs)",
                    CoverageClaims::none()
                        .transitions(&[
                            "RecordMemberCustodyUnrestoredSeatedRunning",
                            "RecordMemberCustodyUnrestoredSeatedStopped",
                            "RecordMemberCustodyUnrestoredSeatedCompleted",
                            "RecordMemberCustodyUnrestoredNotSeatedRunning",
                            "RecordMemberCustodyUnrestoredNotSeatedStopped",
                            "RecordMemberCustodyUnrestoredNotSeatedCompleted",
                            "RecordMemberCustodyUnrestoredDestroyed",
                            "ResolveMemberCustodyRestoredRecordedRunning",
                            "ResolveMemberCustodyRestoredRecordedStopped",
                            "ResolveMemberCustodyRestoredRecordedCompleted",
                            "ResolveMemberCustodyRestoredUnrecordedRunning",
                            "ResolveMemberCustodyRestoredUnrecordedStopped",
                            "ResolveMemberCustodyRestoredUnrecordedCompleted",
                            "ResolveMemberCustodyRestoredUnrecordedDestroyed",
                        ])
                        .invariants(&["custody_unrestored_members_are_seated"]),
                ),
                scenario(
                    "wiring-and-session-binding",
                    "wire and unwire members, enforce known identity for session bindings, expose pending spawn, member session binding changed, and wiring lifecycle notices",
                    CoverageClaims::none()
                        .effects(&["ExposePendingSpawn", "MemberSessionBindingChanged"]),
                ),
                scenario(
                    "flow-and-run-lifecycle",
                    "run flow, start flow, create run, create frame seed, create loop seed, project frame phase, project loop state, start run, complete flow, finish run, mark completed, kickoff resolve started or failed, kickoff clear, flow terminalized, and force cancel running work",
                    CoverageClaims::none()
                        .transitions(&[
                            "KickoffResolveStartedRunning",
                            "KickoffResolveStartedCompleted",
                            "KickoffClearRunning",
                            "KickoffClearCompleted",
                            "MarkCompleted",
                            "CompleteRunning",
                            "ForceCancelRunning",
                            "CancelFlowRunning",
                            "RunFlowRunning",
                            "CreateRunSeedRunning",
                            "CreateFrameSeedRunning",
                            "CreateLoopSeedRunning",
                            "StartFlowRunning",
                            "CreateRunRunning",
                            "StartRunRunning",
                            "CompleteFlowRunning",
                            "FinishRunRunning",
                        ])
                        .effects(&["FlowTerminalized", "FlowRunTerminal"]),
                ),
                scenario(
                    "event-subscriptions-and-notices",
                    "subscribe agent, all agent, and mob events; emit member, run, flow, progress, terminal, and wiring notices",
                    CoverageClaims::none().effects(&[
                        "EmitFlowRunNotice",
                        "FlowRunTerminal",
                        "EmitMemberTerminalNotice",
                    ]),
                ),
                scenario(
                    "orchestrator-coordinator-cleanup",
                    "initialize, stop, resume, and destroy orchestrator; bind or unbind coordinator; begin and finish cleanup; notify coordinator and escalate supervisor",
                    CoverageClaims::none().effects(&["EscalateSupervisor", "NotifyCoordinator"]),
                ),
                scenario(
                    "owner-bridge-cleanup",
                    "bind owner bridge session, owner bridge cleanup requires owner, implicit delegation requires owner, and recover owner bridge session authority for archive cleanup",
                    CoverageClaims::none().invariants(&[
                        "owner_bridge_cleanup_requires_owner",
                        "implicit_delegation_requires_owner",
                        "implicit_delegation_requires_cleanup",
                    ]),
                ),
                scenario(
                    "operator-provenance-and-peer-input",
                    "record operator action provenance, trust operation peer, admit peer input, append failure ledger, surface peer-exposed member inputs, and resolve operator create mob admission and profile mutation admission verdicts the tool surface mirrors",
                    CoverageClaims::none().effects(&[
                        "AppendOperatorActionProvenance",
                        "AppendFailureLedger",
                        "AdmitPeerInput",
                    ]),
                ),
                scenario(
                    "membership-admission-respawn-reconcile-rebind-timeout",
                    "probe member admission duplicate or admitted, compute respawn generation, reconcile desired members to spawn retain or retire emitting member spawn required member retain required and member retire required, set and observe external member rebind capability available or unavailable, classify turn timeout disposition detached canceled or retryable, and seed orphan budget",
                    CoverageClaims::none()
                        .transitions(&[
                            "RetireMember",
                            "RetireRunningReleasing",
                            "RetireRunningPreservingBinding",
                            "RetireRunningNoBinding",
                            "RetireStoppedReleasing",
                            "RetireStoppedPreservingBinding",
                            "RetireStoppedNoBinding",
                        ])
                        .effects(&[
                            "MemberSpawnRequired",
                            "MemberRetainRequired",
                            "MemberRetireRequired",
                        ]),
                ),
                scenario(
                    "flow-fault-topology-supervisor-escalation",
                    "classify step output fault retry or terminal malformed json into a step fault disposition, evaluate topology edge rule allow deny or default into a policy decision verdict resolved, and escalate to supervisor target found with eligible supervisor identity or no eligible target emitting supervisor escalation requested or failed",
                    CoverageClaims::none().effects(&[
                        "FlowStepTerminal",
                        "EscalateSupervisor",
                        "SupervisorEscalationRequested",
                        "SupervisorEscalationFailed",
                        "TopologyEdgeVerdictResolved",
                    ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_schedule_lifecycle_machine(),
            &[machine_anchor(
                "schedule_lifecycle",
                "ScheduleLifecycleMachine",
                "crates/meerkat-schedule/src/lifecycle.rs",
                "Schedule::apply domain-facing lifecycle transition seam over create, revise, update planning config active or paused, planning window, pause, resume, delete, supersede pending occurrences, sync target snapshot for active or paused materialized session bindings, revision, and planning cursor rules",
                CoverageClaims::none()
                    .transitions(&[
                        "CreateSchedule",
                        "ReviseActive",
                        "RevisePaused",
                        "UpdatePlanningConfigActive",
                        "UpdatePlanningConfigPaused",
                        "SyncTargetSnapshotActive",
                        "SyncTargetSnapshotPaused",
                        "DeleteActive",
                        "DeletePaused",
                    ])
                    .effects(&["SupersedePendingOccurrences"]),
            )],
            &[
                scenario(
                    "schedule_pause_resume_delete",
                    "schedule transitions through create, pause, resume, and delete while advancing revision",
                    CoverageClaims::none().transitions(&["CreateSchedule"]),
                ),
                scenario(
                    "schedule_revision_and_planning",
                    "active or paused schedules revise, update planning config active or paused, record planning windows, sync target snapshots for materialized session bindings, confirm superseded occurrences, supersede pending occurrences, maintain positive revision, and require occurrence progress for planning cursor",
                    CoverageClaims::none()
                        .transitions(&[
                            "ReviseActive",
                            "RevisePaused",
                            "UpdatePlanningConfigActive",
                            "UpdatePlanningConfigPaused",
                            "RecordPlanningWindowActive",
                            "SyncTargetSnapshotActive",
                            "SyncTargetSnapshotPaused",
                            "ConfirmOccurrencesSupersededActive",
                            "ConfirmOccurrencesSupersededPaused",
                        ])
                        .effects(&["SupersedePendingOccurrences"])
                        .invariants(&["revision_is_positive"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_occurrence_lifecycle_machine(),
            &[machine_anchor(
                "occurrence_lifecycle",
                "OccurrenceLifecycleMachine",
                "crates/meerkat-schedule/src/lifecycle.rs",
                "Occurrence::planned_from_schedule and Occurrence::apply domain-facing lifecycle transition seam over plan occurrence from pending, sync target snapshot from pending or claimed materialized bindings, record receipt from pending, claimed, dispatching, awaiting completion, completed, skipped, misfired, superseded, or delivery failed result projection, classify due no action, due claim eligible, due misfire required, due lease expired, claim, claimed, dispatch, await completion, complete, resolve runtime completion outcome, completed, skip, skipped, misfire, misfired, supersede, superseded, delivery failure, lease expiry, live owner, revision, and failure classification",
                CoverageClaims::none()
                    .transitions(&[
                        "PlanOccurrenceFromPending",
                        "ClassifyDuePendingMisfire",
                        "ClassifyDuePendingClaimEligible",
                        "ClassifyDueClaimedLeaseExpired",
                        "ClassifyDueDispatchingLeaseExpired",
                        "ClassifyDueAwaitingCompletionLeaseExpired",
                        "SyncTargetSnapshotPending",
                        "SyncTargetSnapshotClaimed",
                        "RecordReceiptPending",
                        "RecordReceiptClaimed",
                        "RecordReceiptDispatching",
                        "RecordReceiptAwaitingCompletion",
                        "RecordReceiptCompleted",
                        "RecordReceiptSkipped",
                        "RecordReceiptMisfired",
                        "RecordReceiptSuperseded",
                        "RecordReceiptDeliveryFailed",
                        "ClaimPending",
                        "AwaitCompletionFromDispatching",
                        "RuntimeCompletionCompleted",
                        "DueMisfirePending",
                        "RenewLeaseFromDispatching",
                        "RenewLeaseFromAwaitingCompletion",
                        "LeaseExpiredFromClaimed",
                        "LeaseExpiredFromDispatching",
                        "LeaseExpiredFromAwaitingCompletion",
                    ])
                    .effects(&[
                        "Claimed",
                        "AwaitingCompletion",
                        "Completed",
                        "Skipped",
                        "Misfired",
                        "Superseded",
                        "DueClaimEligible",
                        "DueMisfireRequired",
                        "DueLeaseExpired",
                        "DeliveryFailed",
                        "LeaseExpired",
                        "LeaseRenewed",
                    ]),
            )],
            &[
                scenario(
                    "occurrence_start_complete_fail",
                    "occurrence transitions through pending, running, and terminal lifecycle states",
                    CoverageClaims::none(),
                ),
                scenario(
                    "occurrence_claim_dispatch_completion",
                    "plan occurrence from pending, sync target snapshot from pending or claimed materialized bindings, record receipt from pending, claimed, dispatching, awaiting completion, completed, skipped, misfired, superseded, or delivery failed result projection, claim pending occurrence, persist dispatch intent from claimed, record target admission without rewriting its correlation, await completion, complete from dispatching or awaiting, resolve runtime completion outcome, and record claimed/dispatch/accept/await/completed effects",
                    CoverageClaims::none()
                        .transitions(&[
                            "PlanOccurrenceFromPending",
                            "SyncTargetSnapshotPending",
                            "SyncTargetSnapshotClaimed",
                            "RecordReceiptPending",
                            "RecordReceiptClaimed",
                            "RecordReceiptDispatching",
                            "RecordReceiptAwaitingCompletion",
                            "RecordReceiptCompleted",
                            "RecordReceiptSkipped",
                            "RecordReceiptMisfired",
                            "RecordReceiptSuperseded",
                            "RecordReceiptDeliveryFailed",
                            "ClaimPending",
                            "DispatchStartedFromClaimed",
                            "DispatchAcceptedFromDispatching",
                            "DispatchDeduplicatedFromDispatching",
                            "AwaitCompletionFromDispatching",
                            "RuntimeCompletionCompleted",
                        ])
                        .effects(&[
                            "Claimed",
                            "DispatchStarted",
                            "DispatchAccepted",
                            "AwaitingCompletion",
                            "Completed",
                            "Skipped",
                            "Misfired",
                            "Superseded",
                            "DeliveryFailed",
                        ]),
                ),
                scenario(
                    "occurrence_terminal_classification",
                    "skip/skipped, misfire/misfired, supersede/superseded, delivery failed, occurrences superseded, records revision and explicit failure class for terminal occurrence outcomes",
                    CoverageClaims::none()
                        .effects(&[
                            "Skipped",
                            "Misfired",
                            "Superseded",
                            "OccurrencesSuperseded",
                            "DeliveryFailed",
                        ])
                        .invariants(&[
                            "superseded_records_revision",
                            "delivery_failed_records_failure_class",
                        ]),
                ),
                scenario(
                    "occurrence_recorded_dispatch_reclaim",
                    "classify a pending occurrence whose earlier attempt recorded its dispatch as claim eligible past its misfire deadline up to five attempts and as reclaim exhausted after them, reclaim it after a recorded admission or an unproven dispatch start, keep such a redelivery claimed when its target is busy under skip if running, end an exhausted admitted occurrence delivery failed lease lost and an exhausted or never-admitted unproven one misfired",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClassifyDuePendingReclaimExhausted",
                            "ClaimPendingAfterAdmission",
                            "ClaimPendingAfterUnprovenDispatch",
                            "TargetProbeBusyExistingRedelivery",
                            "ReclaimExhaustedAfterAdmission",
                            "ReclaimExhaustedAfterUnprovenDispatch",
                            "UnprovenLateNotAdmittedFromClaimed",
                            "UnprovenLateNotAdmittedFromDispatching",
                        ])
                        .effects(&[
                            "DueReclaimExhausted",
                            "ReclaimedAfterAdmission",
                            "ReclaimedAfterUnprovenDispatch",
                        ]),
                ),
                scenario(
                    "occurrence_lease_recovery",
                    "classify due no action, due claim eligible, due misfire required, due lease expired, lease renewal by the live claim-token holder from dispatching or awaiting completion, and lease expired from claimed, dispatching, or awaiting completion returns live claimed work to owner-aware recovery",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClassifyDueClaimedLeaseExpired",
                            "ClassifyDueDispatchingLeaseExpired",
                            "ClassifyDueAwaitingCompletionLeaseExpired",
                            "AwaitCompletionFromDispatching",
                            "RenewLeaseFromDispatching",
                            "RenewLeaseFromAwaitingCompletion",
                            "LeaseExpiredFromClaimed",
                            "LeaseExpiredFromDispatching",
                            "LeaseExpiredFromAwaitingCompletion",
                        ])
                        .effects(&[
                            "Claimed",
                            "AwaitingCompletion",
                            "DueClaimEligible",
                            "DueMisfireRequired",
                            "DueLeaseExpired",
                            "LeaseExpired",
                            "LeaseRenewed",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_auth_machine(),
            &[
                machine_anchor(
                    "auth_lease_handle",
                    "AuthMachine",
                    "crates/meerkat-runtime/src/handles/auth_lease.rs",
                    "per-binding AuthMachine registry; AuthLeaseHandle trait impl drives acquire, observe credential freshness, expiring, expired, refresh, reauth, publication refusal, release, source-credential publication, lifecycle event, and wake loop DSL transitions through it",
                    CoverageClaims::none()
                        .transitions(&[
                            "Acquire",
                            "AcquireFromExpiring",
                            "AcquireFromExpired",
                            "ObserveCredentialFreshnessExpiring",
                            "ObserveCredentialFreshnessExpired",
                            "Release",
                            "MarkPublicationRefusedFromValid",
                            "MarkPublicationRefusedFromExpiring",
                            "MarkPublicationRefusedFromExpired",
                            "MarkPublicationRefusedFromRefreshing",
                            "MarkPublicationRefusedSupersededValid",
                            "MarkPublicationRefusedSupersededExpiring",
                            "MarkPublicationRefusedSupersededExpired",
                            "MarkPublicationRefusedSupersededRefreshing",
                            "MarkPublicationRefusedWithdrawnReauthRequired",
                            "MarkPublicationRefusedWithdrawnReleased",
                            "ResolveSourceCredentialPublicationNewMaterialValid",
                            "ResolveSourceCredentialPublicationNewMaterialExpiring",
                            "ResolveSourceCredentialPublicationNewMaterialExpired",
                            "ResolveSourceCredentialPublicationNewMaterialRefreshing",
                            "ResolveSourceCredentialPublicationNewMaterialReauthRequired",
                            "ResolveSourceCredentialPublicationNewMaterialReleased",
                            "ResolveSourceCredentialPublicationRenewalExpiring",
                            "ResolveSourceCredentialPublicationRenewalExpired",
                            "ResolveSourceCredentialPublicationAlreadyPublishedValid",
                            "ResolveSourceCredentialPublicationAlreadyPublishedRefreshing",
                            "ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired",
                            "ResolveSourceCredentialPublicationAlreadyPublishedReleased",
                        ])
                        .effects(&["WakeRefreshLoop", "SourceCredentialPublicationResolved"]),
                ),
                machine_anchor(
                    "oauth_flow_handle",
                    "AuthMachine",
                    "crates/meerkat-runtime/src/handles/oauth_flow.rs",
                    "per-binding AuthMachine-owned OAuth browser and device flow lifecycle authority for admit, verify, begin poll, finish poll, consume, expire, valid, expiring, expired, refreshing, and reauth required phases",
                    CoverageClaims::none().transitions(&[
                        "AdmitOAuthBrowserFlowValid",
                        "AdmitOAuthBrowserFlowExpiring",
                        "AdmitOAuthBrowserFlowExpired",
                        "AdmitOAuthBrowserFlowRefreshing",
                        "AdmitOAuthBrowserFlowReauthRequired",
                        "VerifyOAuthBrowserFlowValid",
                        "VerifyOAuthBrowserFlowExpiring",
                        "VerifyOAuthBrowserFlowExpired",
                        "VerifyOAuthBrowserFlowRefreshing",
                        "VerifyOAuthBrowserFlowReauthRequired",
                        "ConsumeOAuthBrowserFlowValid",
                        "ConsumeOAuthBrowserFlowExpiring",
                        "ConsumeOAuthBrowserFlowExpired",
                        "ConsumeOAuthBrowserFlowRefreshing",
                        "ConsumeOAuthBrowserFlowReauthRequired",
                        "ExpireOAuthBrowserFlowValid",
                        "ExpireOAuthBrowserFlowExpiring",
                        "ExpireOAuthBrowserFlowExpired",
                        "ExpireOAuthBrowserFlowRefreshing",
                        "ExpireOAuthBrowserFlowReauthRequired",
                        "AdmitOAuthDeviceFlowValid",
                        "AdmitOAuthDeviceFlowExpiring",
                        "AdmitOAuthDeviceFlowExpired",
                        "AdmitOAuthDeviceFlowRefreshing",
                        "AdmitOAuthDeviceFlowReauthRequired",
                        "VerifyOAuthDeviceFlowValid",
                        "VerifyOAuthDeviceFlowExpiring",
                        "VerifyOAuthDeviceFlowExpired",
                        "VerifyOAuthDeviceFlowRefreshing",
                        "VerifyOAuthDeviceFlowReauthRequired",
                        "BeginOAuthDevicePollValid",
                        "BeginOAuthDevicePollExpiring",
                        "BeginOAuthDevicePollExpired",
                        "BeginOAuthDevicePollRefreshing",
                        "BeginOAuthDevicePollReauthRequired",
                        "FinishOAuthDevicePollValid",
                        "FinishOAuthDevicePollExpiring",
                        "FinishOAuthDevicePollExpired",
                        "FinishOAuthDevicePollRefreshing",
                        "FinishOAuthDevicePollReauthRequired",
                        "ConsumeOAuthDeviceFlowValid",
                        "ConsumeOAuthDeviceFlowExpiring",
                        "ConsumeOAuthDeviceFlowExpired",
                        "ConsumeOAuthDeviceFlowRefreshing",
                        "ConsumeOAuthDeviceFlowReauthRequired",
                        "ExpireOAuthDeviceFlowValid",
                        "ExpireOAuthDeviceFlowExpiring",
                        "ExpireOAuthDeviceFlowExpired",
                        "ExpireOAuthDeviceFlowRefreshing",
                        "ExpireOAuthDeviceFlowReauthRequired",
                    ]),
                ),
            ],
            &[
                scenario(
                    "acquire_expire_refresh_complete",
                    "lease transitions through valid, expiring, expired, refreshing, and back to valid on successful refresh",
                    CoverageClaims::none().transitions(&["Acquire", "CompleteRefresh"]),
                ),
                scenario(
                    "reauth_release_and_publication",
                    "reauth required from valid/expiring/expired/refreshing, observe credential freshness for released state, release lease, emit lifecycle event, and wake refresh loop publication",
                    CoverageClaims::none()
                        .transitions(&[
                            "ObserveCredentialFreshnessValid",
                            "ObserveCredentialFreshnessExpiringFromValid",
                            "ObserveCredentialFreshnessExpiredFromValid",
                            "ObserveCredentialFreshnessExpiring",
                            "ObserveCredentialFreshnessExpiredFromExpiring",
                            "ObserveCredentialFreshnessExpired",
                            "ObserveCredentialFreshnessRefreshing",
                            "ObserveCredentialFreshnessReauthRequired",
                            "ObserveCredentialFreshnessReleased",
                            "Release",
                        ])
                        .effects(&["EmitLifecycleEvent", "WakeRefreshLoop"]),
                ),
                scenario(
                    "oauth_browser_flow_lifecycle",
                    "OAuth browser flow admit, verify, consume, and expire operations stay under the per-binding AuthMachine lifecycle authority",
                    CoverageClaims::none(),
                ),
                scenario(
                    "oauth_device_flow_lifecycle",
                    "OAuth device flow admit, verify, begin poll, finish poll, consume, and expire operations stay under the per-binding AuthMachine lifecycle authority",
                    CoverageClaims::none(),
                ),
                scenario(
                    "publication_refusal",
                    "a consumer's refusal names the publication it refuses by credential generation and recorded fingerprint: it withdraws the lease to reauth required only while the lease carries that publication, and a late refusal of an earlier or another value, or of a lease already refused or released, changes nothing",
                    CoverageClaims::none()
                        .transitions(&[
                            "MarkPublicationRefusedFromValid",
                            "MarkPublicationRefusedFromExpiring",
                            "MarkPublicationRefusedFromExpired",
                            "MarkPublicationRefusedFromRefreshing",
                            "MarkPublicationRefusedSupersededValid",
                            "MarkPublicationRefusedSupersededExpiring",
                            "MarkPublicationRefusedSupersededExpired",
                            "MarkPublicationRefusedSupersededRefreshing",
                            "MarkPublicationRefusedWithdrawnReauthRequired",
                            "MarkPublicationRefusedWithdrawnReleased",
                        ])
                        .effects(&["EmitLifecycleEvent"]),
                ),
                scenario(
                    "source_credential_publication",
                    "a publisher that re-reads its credential value from a source asks for the publication verdict with the value's fingerprint and acquires only on publish: a new value publishes, the recorded value publishes again only when its declared freshness window ran out, and a refused or logged-out value is never published again",
                    CoverageClaims::none()
                        .transitions(&[
                            "Acquire",
                            "AcquireFromExpiring",
                            "AcquireFromExpired",
                            "ResolveSourceCredentialPublicationNewMaterialValid",
                            "ResolveSourceCredentialPublicationNewMaterialExpiring",
                            "ResolveSourceCredentialPublicationNewMaterialExpired",
                            "ResolveSourceCredentialPublicationNewMaterialRefreshing",
                            "ResolveSourceCredentialPublicationNewMaterialReauthRequired",
                            "ResolveSourceCredentialPublicationNewMaterialReleased",
                            "ResolveSourceCredentialPublicationRenewalExpiring",
                            "ResolveSourceCredentialPublicationRenewalExpired",
                            "ResolveSourceCredentialPublicationAlreadyPublishedValid",
                            "ResolveSourceCredentialPublicationAlreadyPublishedRefreshing",
                            "ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired",
                            "ResolveSourceCredentialPublicationAlreadyPublishedReleased",
                        ])
                        .effects(&["SourceCredentialPublicationResolved"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_approval_lifecycle_machine(),
            &[machine_anchor(
                "approval_lifecycle_authority",
                "ApprovalLifecycleMachine",
                "crates/meerkat-core/src/generated/approval_lifecycle.rs",
                "generated ApprovalLifecycleMachine owner for CreateRejectedEmptyAllowedDecisions, CreateRejectedAlreadyExists, CreatePending, CreateConsentRejectedEmptyAllowedDecisions, CreateConsentRejectedAlreadyExists, CreateConsentPending, RestoreRejectedDuplicate, RestoreRejectedEmptyAllowedDecisions, RestorePending, RestoreExpired, RestoreCancelled, RestoreApproved, RestoreDenied, RestoreRejectedInvalidRecord, ReconcileRejectedMissing, ReconcileRejectedLinked, ReconcileRejectedInvalidRecord, ReconcileAppliedPending, ReconcileAppliedExpired, ReconcileAppliedCancelled, ReconcileAppliedApproved, ReconcileAppliedDenied, ObserveExpiryRejectedMissing, ObserveExpiryExpiresPending, ObserveExpiryPendingNoop, ObserveExpiryApprovedNoop, ObserveExpiryDeniedNoop, ObserveExpiryExpiredNoop, ObserveExpiryCancelledNoop, DecideRejectedMissing, DecideRejectedExpired, DecideRejectedAlreadyDecided, DecideRejectedAuthenticationRequired, DecideRejectedApproveNotAllowed, DecideRejectedDenyNotAllowed, DecideApprove, DecideDeny, DecideConsentRejectedMissing, DecideConsentRejectedMismatch, DecideConsentRejectedExpired, DecideConsentRejectedAlreadyDecided, DecideConsentRejectedAuthenticationRequired, DecideConsentRejectedNotAllowed, DecideConsentApprove, DecideConsentDeny, ConsumeConsentRejectedMissing, ConsumeConsentRejectedAlreadyConsumed, ConsumeConsentRejectedMismatch, ConsumeConsentRejectedNotSatisfied, ConsumeConsentForEntry, WithdrawConsentRejectedMissing, WithdrawConsentRejectedMismatch, WithdrawConsentPending, WithdrawConsentSettled, SettleUnlinkedRejectedMissing, SettleUnlinkedRejectedNotConsent, SettleUnlinkedRejectedLinked, SettleUnlinkedRejectedConsumed, SettleUnlinkedRejectedExpired, SettleUnlinkedRejectedSettled, SettleUnlinkedPending, SettleUnlinkedApproved, BeginReviewRejectedDuplicate, BeginReviewPending, RecordReviewVerdictRejectedMissing, RecordReviewVerdictRejectedConsentLinked, RecordReviewVerdictRejectedRetired, RecordReviewVerdictRejectedSettled, RecordReviewVerdictAllowed, RecordReviewVerdictDenied, RecordReviewVerdictEscalated, RecordReviewUnavailableRejectedMissing, RecordReviewUnavailableRejectedConsentLinked, RecordReviewUnavailableRejectedRetired, RecordReviewUnavailableRejectedSettled, RecordReviewUnavailable, RetireReviewRejectedMissing, RetireReviewRejectedConsentLinked, RetireReviewRejectedRetired, RetireReviewRejectedSettled, RetireReview, ConsumeReviewRejectedMissing, ConsumeReviewRejectedConsentLinked, ConsumeReviewRejectedRetired, ConsumeReviewRejectedUsed, ConsumeReviewRejectedNotSatisfied, ConsumeReviewForEntry, ReleaseReviewRejectedMissing, ReleaseReviewRejectedConsentLinked, ReleaseReviewRejectedPending, ReleaseReviewAllowed, ReleaseReviewDenied, ReleaseReviewEscalated, ReleaseReviewUnavailable, ReleaseReviewRetired, ReleaseReviewUsed, AdmitEnteredStepRejectedMissing, AdmitEnteredStepRejectedConsentLinked, AdmitEnteredStepRejectedRetired, AdmitEnteredStepRejectedNotEntered, AdmitEnteredStep, AdmitEnteredStepRejectedClosing, ReleaseReviewUsedClosing, ReleaseReviewRejectedClosing, FinishEnteredStepRejectedMissing, FinishEnteredStepRejectedNotInFlight, FinishEnteredStepOpen, FinishEnteredStepClosing, FinishEnteredStepReleases, ApprovalStatusResolved, ApprovalLifecycleRejected, ReviewStatusResolved, and ReviewLifecycleRejected",
                CoverageClaims::none()
                    .transitions(&[
                        "CreateRejectedEmptyAllowedDecisions",
                        "CreateRejectedAlreadyExists",
                        "CreatePending",
                        "CreateConsentRejectedEmptyAllowedDecisions",
                        "CreateConsentRejectedAlreadyExists",
                        "CreateConsentPending",
                        "RestoreRejectedDuplicate",
                        "RestoreRejectedEmptyAllowedDecisions",
                        "RestorePending",
                        "RestoreExpired",
                        "RestoreCancelled",
                        "RestoreApproved",
                        "RestoreDenied",
                        "RestoreRejectedInvalidRecord",
                        "ReconcileRejectedMissing",
                        "ReconcileRejectedLinked",
                        "ReconcileRejectedInvalidRecord",
                        "ReconcileAppliedPending",
                        "ReconcileAppliedExpired",
                        "ReconcileAppliedCancelled",
                        "ReconcileAppliedApproved",
                        "ReconcileAppliedDenied",
                        "ObserveExpiryRejectedMissing",
                        "ObserveExpiryExpiresPending",
                        "ObserveExpiryPendingNoop",
                        "ObserveExpiryApprovedNoop",
                        "ObserveExpiryDeniedNoop",
                        "ObserveExpiryExpiredNoop",
                        "ObserveExpiryCancelledNoop",
                        "DecideRejectedMissing",
                        "DecideRejectedExpired",
                        "DecideRejectedAlreadyDecided",
                        "DecideRejectedAuthenticationRequired",
                        "DecideRejectedApproveNotAllowed",
                        "DecideRejectedDenyNotAllowed",
                        "DecideApprove",
                        "DecideDeny",
                        "DecideConsentRejectedMissing",
                        "DecideConsentRejectedMismatch",
                        "DecideConsentRejectedExpired",
                        "DecideConsentRejectedAlreadyDecided",
                        "DecideConsentRejectedAuthenticationRequired",
                        "DecideConsentRejectedNotAllowed",
                        "DecideConsentApprove",
                        "DecideConsentDeny",
                        "ConsumeConsentRejectedMissing",
                        "ConsumeConsentRejectedAlreadyConsumed",
                        "ConsumeConsentRejectedMismatch",
                        "ConsumeConsentRejectedNotSatisfied",
                        "ConsumeConsentForEntry",
                        "WithdrawConsentRejectedMissing",
                        "WithdrawConsentRejectedMismatch",
                        "WithdrawConsentPending",
                        "WithdrawConsentSettled",
                        "SettleUnlinkedRejectedMissing",
                        "SettleUnlinkedRejectedNotConsent",
                        "SettleUnlinkedRejectedLinked",
                        "SettleUnlinkedRejectedConsumed",
                        "SettleUnlinkedRejectedExpired",
                        "SettleUnlinkedRejectedSettled",
                        "SettleUnlinkedPending",
                        "SettleUnlinkedApproved",
                        "BeginReviewRejectedDuplicate",
                        "BeginReviewPending",
                        "RecordReviewVerdictRejectedMissing",
                        "RecordReviewVerdictRejectedConsentLinked",
                        "RecordReviewVerdictRejectedRetired",
                        "RecordReviewVerdictRejectedSettled",
                        "RecordReviewVerdictAllowed",
                        "RecordReviewVerdictDenied",
                        "RecordReviewVerdictEscalated",
                        "RecordReviewUnavailableRejectedMissing",
                        "RecordReviewUnavailableRejectedConsentLinked",
                        "RecordReviewUnavailableRejectedRetired",
                        "RecordReviewUnavailableRejectedSettled",
                        "RecordReviewUnavailable",
                        "RetireReviewRejectedMissing",
                        "RetireReviewRejectedConsentLinked",
                        "RetireReviewRejectedRetired",
                        "RetireReviewRejectedSettled",
                        "RetireReview",
                        "ConsumeReviewRejectedMissing",
                        "ConsumeReviewRejectedConsentLinked",
                        "ConsumeReviewRejectedRetired",
                        "ConsumeReviewRejectedUsed",
                        "ConsumeReviewRejectedNotSatisfied",
                        "ConsumeReviewForEntry",
                        "ReleaseReviewRejectedMissing",
                        "ReleaseReviewRejectedConsentLinked",
                        "ReleaseReviewRejectedPending",
                        "ReleaseReviewAllowed",
                        "ReleaseReviewDenied",
                        "ReleaseReviewEscalated",
                        "ReleaseReviewUnavailable",
                        "ReleaseReviewRetired",
                        "ReleaseReviewUsed",
                        "AdmitEnteredStepRejectedMissing",
                        "AdmitEnteredStepRejectedConsentLinked",
                        "AdmitEnteredStepRejectedRetired",
                        "AdmitEnteredStepRejectedNotEntered",
                        "AdmitEnteredStep",
                        "AdmitEnteredStepRejectedClosing",
                        "ReleaseReviewUsedClosing",
                        "ReleaseReviewRejectedClosing",
                        "FinishEnteredStepRejectedMissing",
                        "FinishEnteredStepRejectedNotInFlight",
                        "FinishEnteredStepOpen",
                        "FinishEnteredStepClosing",
                        "FinishEnteredStepReleases",
                    ])
                    .effects(&[
                        "ApprovalStatusResolved",
                        "ApprovalLifecycleRejected",
                        "ReviewStatusResolved",
                        "ReviewLifecycleRejected",
                    ]),
            )],
            &[
                scenario(
                    "approval_request_pending",
                    "CreateRejectedEmptyAllowedDecisions, CreateRejectedAlreadyExists, CreatePending, CreateConsentRejectedEmptyAllowedDecisions, CreateConsentRejectedAlreadyExists, CreateConsentPending keep request creation, and a consent approval created atomically with its linked human attempt, under ApprovalStatusResolved or ApprovalLifecycleRejected",
                    CoverageClaims::none()
                        .transitions(&[
                            "CreateRejectedEmptyAllowedDecisions",
                            "CreateRejectedAlreadyExists",
                            "CreatePending",
                            "CreateConsentRejectedEmptyAllowedDecisions",
                            "CreateConsentRejectedAlreadyExists",
                            "CreateConsentPending",
                        ])
                        .effects(&["ApprovalStatusResolved", "ApprovalLifecycleRejected"]),
                ),
                scenario(
                    "approval_decide_terminal",
                    "DecideRejectedMissing, DecideRejectedExpired, DecideRejectedAlreadyDecided, DecideRejectedAuthenticationRequired, DecideRejectedApproveNotAllowed, DecideRejectedDenyNotAllowed, DecideApprove, DecideDeny move Pending approvals to Approved or Denied only when generated allowed-decision state admits the terminal decision; a consent approval is refused here and decided only through DecideConsent",
                    CoverageClaims::none()
                        .transitions(&[
                            "DecideRejectedMissing",
                            "DecideRejectedExpired",
                            "DecideRejectedAlreadyDecided",
                            "DecideRejectedAuthenticationRequired",
                            "DecideRejectedApproveNotAllowed",
                            "DecideRejectedDenyNotAllowed",
                            "DecideApprove",
                            "DecideDeny",
                        ]),
                ),
                scenario(
                    "approval_consent_link_and_spend",
                    "DecideConsentRejectedMissing, DecideConsentRejectedMismatch, DecideConsentRejectedExpired, DecideConsentRejectedAlreadyDecided, DecideConsentRejectedAuthenticationRequired, DecideConsentRejectedNotAllowed, DecideConsentApprove, DecideConsentDeny, ConsumeConsentRejectedMissing, ConsumeConsentRejectedAlreadyConsumed, ConsumeConsentRejectedMismatch, ConsumeConsentRejectedNotSatisfied, ConsumeConsentForEntry, WithdrawConsentRejectedMissing, WithdrawConsentRejectedMismatch, WithdrawConsentPending, WithdrawConsentSettled decide, spend once and withdraw a consent approval only together with its linked live attempt: an authenticated decision allows the attempt, the spend requires an approved authenticated unconsumed approval and an allowed attempt and records the one-use fact, and a withdrawal cancels a pending approval or keeps approved history while retiring the attempt",
                    CoverageClaims::none()
                        .transitions(&[
                            "DecideConsentRejectedMissing",
                            "DecideConsentRejectedMismatch",
                            "DecideConsentRejectedExpired",
                            "DecideConsentRejectedAlreadyDecided",
                            "DecideConsentRejectedAuthenticationRequired",
                            "DecideConsentRejectedNotAllowed",
                            "DecideConsentApprove",
                            "DecideConsentDeny",
                            "ConsumeConsentRejectedMissing",
                            "ConsumeConsentRejectedAlreadyConsumed",
                            "ConsumeConsentRejectedMismatch",
                            "ConsumeConsentRejectedNotSatisfied",
                            "ConsumeConsentForEntry",
                            "WithdrawConsentRejectedMissing",
                            "WithdrawConsentRejectedMismatch",
                            "WithdrawConsentPending",
                            "WithdrawConsentSettled",
                        ])
                        .effects(&["ApprovalStatusResolved", "ApprovalLifecycleRejected", "ReviewStatusResolved"]),
                ),
                scenario(
                    "approval_consent_unlinked_settlement",
                    "SettleUnlinkedRejectedMissing, SettleUnlinkedRejectedNotConsent, SettleUnlinkedRejectedLinked, SettleUnlinkedRejectedConsumed, SettleUnlinkedRejectedExpired, SettleUnlinkedRejectedSettled, SettleUnlinkedPending, SettleUnlinkedApproved settle a consent row no attempt is linked to, without any candidate, after its owner's retained withdrawal duty or a proven owner loss: a pending row is cancelled whatever its deadline, approved unspent history is kept, and a missing, non-consent, linked (held here), spent, expired or already settled row is refused",
                    CoverageClaims::none()
                        .transitions(&[
                            "SettleUnlinkedRejectedMissing",
                            "SettleUnlinkedRejectedNotConsent",
                            "SettleUnlinkedRejectedLinked",
                            "SettleUnlinkedRejectedConsumed",
                            "SettleUnlinkedRejectedExpired",
                            "SettleUnlinkedRejectedSettled",
                            "SettleUnlinkedPending",
                            "SettleUnlinkedApproved",
                        ])
                        .effects(&["ApprovalStatusResolved", "ApprovalLifecycleRejected"]),
                ),
                scenario(
                    "approval_expiry_feedback",
                    "ObserveExpiryRejectedMissing, ObserveExpiryExpiresPending, ObserveExpiryPendingNoop, ObserveExpiryApprovedNoop, ObserveExpiryDeniedNoop, ObserveExpiryExpiredNoop, ObserveExpiryCancelledNoop consume typed time observation and emit Expired or unchanged status without handwritten status mutation",
                    CoverageClaims::none()
                        .transitions(&[
                            "ObserveExpiryRejectedMissing",
                            "ObserveExpiryExpiresPending",
                            "ObserveExpiryPendingNoop",
                            "ObserveExpiryApprovedNoop",
                            "ObserveExpiryDeniedNoop",
                            "ObserveExpiryExpiredNoop",
                            "ObserveExpiryCancelledNoop",
                        ]),
                ),
                scenario(
                    "approval_restore_consistency",
                    "RestoreRejectedDuplicate, RestoreRejectedEmptyAllowedDecisions, RestorePending, RestoreExpired, RestoreCancelled, RestoreApproved, RestoreDenied, RestoreRejectedInvalidRecord validate persisted status, decision audit, allowed-decision compatibility and consent history (authenticated and consumed) before rehydrating approval lifecycle truth, never as a live link",
                    CoverageClaims::none()
                        .transitions(&[
                            "RestoreRejectedDuplicate",
                            "RestoreRejectedEmptyAllowedDecisions",
                            "RestorePending",
                            "RestoreExpired",
                            "RestoreCancelled",
                            "RestoreApproved",
                            "RestoreDenied",
                            "RestoreRejectedInvalidRecord",
                        ])
                        .effects(&["ApprovalLifecycleRejected"]),
                ),
                scenario(
                    "approval_reconcile_from_store",
                    "ReconcileRejectedMissing, ReconcileRejectedLinked, ReconcileRejectedInvalidRecord, ReconcileAppliedPending, ReconcileAppliedExpired, ReconcileAppliedCancelled, ReconcileAppliedApproved, ReconcileAppliedDenied replace one existing unlinked row's state from its stored row after restore validation, never undoing a spend and never creating a link",
                    CoverageClaims::none()
                        .transitions(&[
                            "ReconcileRejectedMissing",
                            "ReconcileRejectedLinked",
                            "ReconcileRejectedInvalidRecord",
                            "ReconcileAppliedPending",
                            "ReconcileAppliedExpired",
                            "ReconcileAppliedCancelled",
                            "ReconcileAppliedApproved",
                            "ReconcileAppliedDenied",
                        ])
                        .effects(&["ApprovalStatusResolved", "ApprovalLifecycleRejected"]),
                ),
                scenario(
                    "approval_review_attempt_retirement",
                    "BeginReviewRejectedDuplicate, BeginReviewPending, RecordReviewVerdictRejectedMissing, RecordReviewVerdictRejectedConsentLinked, RecordReviewVerdictRejectedRetired, RecordReviewVerdictRejectedSettled, RecordReviewVerdictAllowed, RecordReviewVerdictDenied, RecordReviewVerdictEscalated, RecordReviewUnavailableRejectedMissing, RecordReviewUnavailableRejectedConsentLinked, RecordReviewUnavailableRejectedRetired, RecordReviewUnavailableRejectedSettled, RecordReviewUnavailable, RetireReviewRejectedMissing, RetireReviewRejectedConsentLinked, RetireReviewRejectedRetired, RetireReviewRejectedSettled, RetireReview, ConsumeReviewRejectedMissing, ConsumeReviewRejectedConsentLinked, ConsumeReviewRejectedRetired, ConsumeReviewRejectedUsed, ConsumeReviewRejectedNotSatisfied, ConsumeReviewForEntry, ReleaseReviewRejectedMissing, ReleaseReviewRejectedConsentLinked, ReleaseReviewRejectedPending, ReleaseReviewAllowed, ReleaseReviewDenied, ReleaseReviewEscalated, ReleaseReviewUnavailable, ReleaseReviewRetired, ReleaseReviewUsed keep one process-local retained review attempt under generated status: a retired attempt rejects late verdicts and entry, an allow is consumed at most once, release disposes only settled attempts, and a linked human attempt is refused by every generic review input",
                    CoverageClaims::none()
                        .transitions(&[
                            "BeginReviewRejectedDuplicate",
                            "BeginReviewPending",
                            "RecordReviewVerdictRejectedMissing",
                            "RecordReviewVerdictRejectedConsentLinked",
                            "RecordReviewVerdictRejectedRetired",
                            "RecordReviewVerdictRejectedSettled",
                            "RecordReviewVerdictAllowed",
                            "RecordReviewVerdictDenied",
                            "RecordReviewVerdictEscalated",
                            "RecordReviewUnavailableRejectedMissing",
                            "RecordReviewUnavailableRejectedConsentLinked",
                            "RecordReviewUnavailableRejectedRetired",
                            "RecordReviewUnavailableRejectedSettled",
                            "RecordReviewUnavailable",
                            "RetireReviewRejectedMissing",
                            "RetireReviewRejectedConsentLinked",
                            "RetireReviewRejectedRetired",
                            "RetireReviewRejectedSettled",
                            "RetireReview",
                            "ConsumeReviewRejectedMissing",
                            "ConsumeReviewRejectedConsentLinked",
                            "ConsumeReviewRejectedRetired",
                            "ConsumeReviewRejectedUsed",
                            "ConsumeReviewRejectedNotSatisfied",
                            "ConsumeReviewForEntry",
                            "ReleaseReviewRejectedMissing",
                            "ReleaseReviewRejectedConsentLinked",
                            "ReleaseReviewRejectedPending",
                            "ReleaseReviewAllowed",
                            "ReleaseReviewDenied",
                            "ReleaseReviewEscalated",
                            "ReleaseReviewUnavailable",
                            "ReleaseReviewRetired",
                            "ReleaseReviewUsed",
                        ])
                        .effects(&["ReviewStatusResolved", "ReviewLifecycleRejected"]),
                ),
                scenario(
                    "approval_entered_effect_steps",
                    "AdmitEnteredStepRejectedMissing, AdmitEnteredStepRejectedConsentLinked, AdmitEnteredStepRejectedRetired, AdmitEnteredStepRejectedNotEntered, AdmitEnteredStep, AdmitEnteredStepRejectedClosing, ReleaseReviewUsedClosing, ReleaseReviewRejectedClosing, FinishEnteredStepRejectedMissing, FinishEnteredStepRejectedNotInFlight, FinishEnteredStepOpen, FinishEnteredStepClosing, FinishEnteredStepReleases keep the entered state of a spent attempt's effect: a later step begins only against the attempt its entry spent once while that effect is open, and ends with its finish; neither spends; the admitting dispatch's end releases the attempt with no step in flight and otherwise closes the effect, which admits no new step and is released by its last step's finish; an unknown or released, consent-linked, retired or never spent attempt admits none",
                    CoverageClaims::none()
                        .transitions(&[
                            "AdmitEnteredStepRejectedMissing",
                            "AdmitEnteredStepRejectedConsentLinked",
                            "AdmitEnteredStepRejectedRetired",
                            "AdmitEnteredStepRejectedNotEntered",
                            "AdmitEnteredStep",
                            "AdmitEnteredStepRejectedClosing",
                            "ReleaseReviewUsedClosing",
                            "ReleaseReviewRejectedClosing",
                            "FinishEnteredStepRejectedMissing",
                            "FinishEnteredStepRejectedNotInFlight",
                            "FinishEnteredStepOpen",
                            "FinishEnteredStepClosing",
                            "FinishEnteredStepReleases",
                        ])
                        .effects(&["ReviewStatusResolved", "ReviewLifecycleRejected"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &super::dsl::dsl_durable_decision_machine(),
            &[machine_anchor(
                "durable_decision",
                "DurableDecisionMachine",
                "crates/meerkat-runtime/src/decision/dsl.rs",
                "DurableDecisionMachine owns one durable decision: the hold and its sealed binding, the presentation of the held subject, the attested human or reviewer decision bound to the subject digest, the execution permit and the executed fact, expiry at the sealed deadline, withdrawal, the requester notice an ended decision owes, the cleanup an owner's execution opens under its permit and settles after the end, and an executed decision's one reply; ended decisions are terminal",
                CoverageClaims::none()
                    .transitions(&[
                        "HoldHuman",
                        "HoldReview",
                        "HoldRefusedWindow",
                        "HoldRefusedSelfReview",
                        "HoldReplayedOpen",
                        "HoldReplayedApproved",
                        "HoldReplayedRejected",
                        "HoldReplayedExpired",
                        "HoldReplayedWithdrawn",
                        "HoldReplayedExecuted",
                        "HoldReplayedExecutionRefused",
                        "HoldConflictOpen",
                        "HoldConflictApproved",
                        "HoldConflictRejected",
                        "HoldConflictExpired",
                        "HoldConflictWithdrawn",
                        "HoldConflictExecuted",
                        "HoldConflictExecutionRefused",
                        "PresentAtDeadline",
                        "PresentRefusedSubjectChanged",
                        "PresentRefusedIncomplete",
                        "PresentToApprover",
                        "PresentRefusedUntimed",
                        "PresentRefusedWrongApproverAudience",
                        "PresentToReviewer",
                        "PresentRefusedWrongReviewerAudience",
                        "PresentRefusedNotOpenApproved",
                        "PresentRefusedNotOpenRejected",
                        "PresentRefusedNotOpenExpired",
                        "PresentRefusedNotOpenWithdrawn",
                        "PresentRefusedNotOpenExecuted",
                        "PresentRefusedNotOpenExecutionRefused",
                        "DecideAtDeadline",
                        "DecideRefusedReviewStage",
                        "DecideRefusedEvidenceRequired",
                        "DecideRefusedSubjectChanged",
                        "DecideRefusedNotEligible",
                        "DecideRefusedSelfApproval",
                        "DecideRefusedPresentationIncomplete",
                        "DecideRefusedDecidedBeforePresentation",
                        "DecideApproved",
                        "DecideRejected",
                        "DecideRefusedNotOpenApproved",
                        "DecideRefusedNotOpenRejected",
                        "DecideRefusedNotOpenExpired",
                        "DecideRefusedNotOpenWithdrawn",
                        "DecideRefusedNotOpenExecuted",
                        "DecideRefusedNotOpenExecutionRefused",
                        "ReviewAtDeadline",
                        "ReviewRefusedHumanStage",
                        "ReviewRefusedWrongReviewer",
                        "ReviewRefusedEvidenceRequired",
                        "ReviewRefusedSubjectChanged",
                        "ReviewRefusedPresentationIncomplete",
                        "ReviewAllowed",
                        "ReviewDenied",
                        "ReviewEscalated",
                        "ReviewRefusedNotOpenApproved",
                        "ReviewRefusedNotOpenRejected",
                        "ReviewRefusedNotOpenExpired",
                        "ReviewRefusedNotOpenWithdrawn",
                        "ReviewRefusedNotOpenExecuted",
                        "ReviewRefusedNotOpenExecutionRefused",
                        "WithdrawAtDeadline",
                        "WithdrawByHost",
                        "WithdrawByRequester",
                        "WithdrawRefusedNotRequester",
                        "WithdrawRefusedNotOpenApproved",
                        "WithdrawRefusedNotOpenRejected",
                        "WithdrawRefusedNotOpenExpired",
                        "WithdrawRefusedNotOpenWithdrawn",
                        "WithdrawRefusedNotOpenExecuted",
                        "WithdrawRefusedNotOpenExecutionRefused",
                        "ExpireOpenDue",
                        "ExpireOpenNotDue",
                        "ExpireApprovedDue",
                        "ExpireApprovedSettlementOwed",
                        "ExpireApprovedNotDue",
                        "ExpireSettledRejected",
                        "ExpireSettledExpired",
                        "ExpireSettledWithdrawn",
                        "ExpireSettledExecuted",
                        "ExpireSettledExecutionRefused",
                        "AuthorizeExecution",
                        "AuthorizeExecutionAtDeadline",
                        "AuthorizeExecutionRefusedSettlementOwed",
                        "AuthorizeExecutionRefusedBinding",
                        "AuthorizeExecutionRefusedNotApprovedOpen",
                        "AuthorizeExecutionRefusedNotApprovedRejected",
                        "AuthorizeExecutionRefusedNotApprovedExpired",
                        "AuthorizeExecutionRefusedNotApprovedWithdrawn",
                        "AuthorizeExecutionRefusedNotApprovedExecuted",
                        "AuthorizeExecutionRefusedNotApprovedExecutionRefused",
                        "ReleaseExecution",
                        "ReleaseExecutionAtDeadline",
                        "ReleaseExecutionRefusedNotAuthorized",
                        "ReleaseExecutionRefusedNotApprovedOpen",
                        "ReleaseExecutionRefusedNotApprovedRejected",
                        "ReleaseExecutionRefusedNotApprovedExpired",
                        "ReleaseExecutionRefusedNotApprovedWithdrawn",
                        "ReleaseExecutionRefusedNotApprovedExecuted",
                        "ReleaseExecutionRefusedNotApprovedExecutionRefused",
                        "RecordExecuted",
                        "RecordExecutedRefusedNotAuthorized",
                        "RecordExecutedRefusedBinding",
                        "RecordExecutedReplayed",
                        "RecordExecutedReplayRefusedBinding",
                        "RecordExecutedRefusedNotApprovedOpen",
                        "RecordExecutedRefusedNotApprovedRejected",
                        "RecordExecutedRefusedNotApprovedExpired",
                        "RecordExecutedRefusedNotApprovedWithdrawn",
                        "RecordExecutedRefusedNotApprovedExecutionRefused",
                        "CloseRefused",
                        "CloseRefusedWithPermit",
                        "CloseRefusedAtDeadline",
                        "CloseRefusedNotApprovedOpen",
                        "CloseRefusedNotApprovedRejected",
                        "CloseRefusedNotApprovedExpired",
                        "CloseRefusedNotApprovedWithdrawn",
                        "CloseRefusedNotApprovedExecuted",
                        "CloseRefusedNotApprovedExecutionRefused",
                        "SettleNoticeDeliveredRejected",
                        "SettleNoticeDeliveredExpired",
                        "SettleNoticeDeliveredWithdrawn",
                        "SettleNoticeDeliveredExecuted",
                        "SettleNoticeDeliveredExecutionRefused",
                        "SettleNoticeFailedRejected",
                        "SettleNoticeFailedExpired",
                        "SettleNoticeFailedWithdrawn",
                        "SettleNoticeFailedExecuted",
                        "SettleNoticeFailedExecutionRefused",
                        "SettleNoticeReplayedRejected",
                        "SettleNoticeReplayedExpired",
                        "SettleNoticeReplayedWithdrawn",
                        "SettleNoticeReplayedExecuted",
                        "SettleNoticeReplayedExecutionRefused",
                        "SettleNoticeRefusedRejected",
                        "SettleNoticeRefusedExpired",
                        "SettleNoticeRefusedWithdrawn",
                        "SettleNoticeRefusedExecuted",
                        "SettleNoticeRefusedExecutionRefused",
                        "SettleNoticeRefusedNotEndedOpen",
                        "SettleNoticeRefusedNotEndedApproved",
                        "AuthorizeExecutionRefusedApproverRevoked",
                        "AuthorizeExecutionRefusedRevokedSettlementOwed",
                        "OweCleanup",
                        "OweCleanupReplayed",
                        "OweCleanupRefusedNotAuthorized",
                        "OweCleanupRefusedNotApprovedOpen",
                        "OweCleanupRefusedNotApprovedRejected",
                        "OweCleanupRefusedNotApprovedExpired",
                        "OweCleanupRefusedNotApprovedWithdrawn",
                        "OweCleanupRefusedNotApprovedExecuted",
                        "OweCleanupRefusedNotApprovedExecutionRefused",
                        "SettleCleanupExecuted",
                        "SettleCleanupExecutionRefused",
                        "SettleCleanupExpired",
                        "SettleCleanupRefusedNotOwedRejected",
                        "SettleCleanupRefusedNotOwedExpired",
                        "SettleCleanupRefusedNotOwedWithdrawn",
                        "SettleCleanupRefusedNotOwedExecuted",
                        "SettleCleanupRefusedNotOwedExecutionRefused",
                        "SettleCleanupRefusedNotEndedOpen",
                        "SettleCleanupRefusedNotEndedApproved",
                        "SettleReply",
                        "SettleReplyReplayed",
                        "SettleReplyRefusedOther",
                        "SettleReplyRefusedNotExecutedOpen",
                        "SettleReplyRefusedNotExecutedApproved",
                        "SettleReplyRefusedNotExecutedRejected",
                        "SettleReplyRefusedNotExecutedExpired",
                        "SettleReplyRefusedNotExecutedWithdrawn",
                        "SettleReplyRefusedNotExecutedExecutionRefused",
                    ])
                    .effects(&[
                        "Held",
                        "HoldReplayed",
                        "Presented",
                        "Escalated",
                        "Approved",
                        "Rejected",
                        "Expired",
                        "Withdrawn",
                        "ExecutionAuthorized",
                        "ExecutionReleased",
                        "Executed",
                        "ExecutionReplayed",
                        "ExecutionRefused",
                        "NoticeSettled",
                        "Refused",
                        "CleanupOwed",
                        "CleanupSettled",
                        "ReplySettled",
                    ])
                    .invariants(&[
                        "unheld_is_empty",
                        "held_records_are_named",
                        "review_stage_names_another_reviewer",
                        "reviewer_presentation_needs_a_reviewer",
                        "first_presentation_is_a_reading",
                        "open_has_no_outcome",
                        "approved_has_not_ended",
                        "evidence_and_decision_time_agree",
                        "decided_decisions_are_attested",
                        "permit_is_outstanding_only_while_approved",
                        "executed_names_its_held_request",
                        "only_executed_records_an_execution",
                        "ended_decisions_record_their_end",
                        "expiry_never_precedes_its_deadline",
                        "withdrawal_precedes_the_deadline",
                        "ended_decisions_owe_their_notice",
                        "cleanup_follows_a_permit",
                        "cleanup_settles_after_the_end",
                        "only_executed_settles_a_reply",
                    ]),
            )],
            &[
                scenario(
                    "durable_decision_hold",
                    "durable_decision_machine.rs::hold_seals_the_binding_and_opens_by_stage and hold_replays_the_same_binding_and_refuses_another hold a decision by stage with its sealed binding, refuse a past or empty window and a self review, replay the same hold in every held phase and refuse a hold that changes any sealed field",
                    CoverageClaims::none()
                        .transitions(&[
                            "HoldHuman",
                            "HoldReview",
                            "HoldRefusedWindow",
                            "HoldRefusedSelfReview",
                            "HoldReplayedOpen",
                            "HoldReplayedApproved",
                            "HoldReplayedRejected",
                            "HoldReplayedExpired",
                            "HoldReplayedWithdrawn",
                            "HoldReplayedExecuted",
                            "HoldReplayedExecutionRefused",
                            "HoldConflictOpen",
                            "HoldConflictApproved",
                            "HoldConflictRejected",
                            "HoldConflictExpired",
                            "HoldConflictWithdrawn",
                            "HoldConflictExecuted",
                            "HoldConflictExecutionRefused",
                        ])
                        .effects(&[
                            "Held",
                            "HoldReplayed",
                            "Refused",
                        ])
                        .invariants(&[
                            "unheld_is_empty",
                            "held_records_are_named",
                            "review_stage_names_another_reviewer",
                        ]),
                ),
                scenario(
                    "durable_decision_human_decision",
                    "durable_decision_machine.rs::each_decide_conjunct_alone_refuses, the_first_valid_decision_wins_and_end_phases_latch, a_human_decision_is_ordered_after_its_first_presentation and a_presentation_time_of_zero_is_no_presentation refuse a human decision for each missing conjunct alone (evidence, digest, approver, eligibility, the requester as decider, presentation, presentation order, stage), record a complete presentation with the earliest time it reached the approver, refuse a presentation at 0 recorded or carried, refuse a decision observed before that first presentation and accept one in the same millisecond, and let the first valid decision win",
                    CoverageClaims::none()
                        .transitions(&[
                            "DecideRefusedReviewStage",
                            "DecideRefusedEvidenceRequired",
                            "DecideRefusedSubjectChanged",
                            "DecideRefusedNotEligible",
                            "DecideRefusedSelfApproval",
                            "DecideRefusedPresentationIncomplete",
                            "DecideRefusedDecidedBeforePresentation",
                            "DecideApproved",
                            "DecideRejected",
                            "PresentRefusedSubjectChanged",
                            "PresentRefusedIncomplete",
                            "PresentToApprover",
                            "PresentRefusedUntimed",
                            "PresentRefusedWrongApproverAudience",
                        ])
                        .effects(&[
                            "Presented",
                            "Approved",
                            "Rejected",
                            "Refused",
                        ])
                        .invariants(&[
                            "first_presentation_is_a_reading",
                            "open_has_no_outcome",
                            "evidence_and_decision_time_agree",
                            "decided_decisions_are_attested",
                        ]),
                ),
                scenario(
                    "durable_decision_review",
                    "durable_decision_machine.rs::review_allows_denies_escalates_and_refuses_another_reviewer lets the sealed reviewer allow, deny or escalate a presented decision, hands an escalation to the human approver, and refuses another reviewer, missing evidence, a changed subject, a missing presentation and a verdict in the human stage",
                    CoverageClaims::none()
                        .transitions(&[
                            "ReviewRefusedHumanStage",
                            "ReviewRefusedWrongReviewer",
                            "ReviewRefusedEvidenceRequired",
                            "ReviewRefusedSubjectChanged",
                            "ReviewRefusedPresentationIncomplete",
                            "ReviewAllowed",
                            "ReviewDenied",
                            "ReviewEscalated",
                            "PresentToReviewer",
                            "PresentRefusedWrongReviewerAudience",
                        ])
                        .effects(&[
                            "Presented",
                            "Escalated",
                            "Approved",
                            "Rejected",
                            "Refused",
                        ])
                        .invariants(&[
                            "review_stage_names_another_reviewer",
                            "reviewer_presentation_needs_a_reviewer",
                        ]),
                ),
                scenario(
                    "durable_decision_deadline",
                    "durable_decision_machine.rs::a_touch_at_the_deadline_records_expiry and an_approved_decision_expires_at_its_deadline_unless_a_permit_is_outstanding record the expiry of an open decision at any touch at or after its deadline, let an approved decision with no outstanding permit lapse at its deadline, and hold the expiry off while a permit is outstanding",
                    CoverageClaims::none()
                        .transitions(&[
                            "PresentAtDeadline",
                            "DecideAtDeadline",
                            "ReviewAtDeadline",
                            "WithdrawAtDeadline",
                            "ExpireOpenDue",
                            "ExpireOpenNotDue",
                            "ExpireApprovedDue",
                            "ExpireApprovedSettlementOwed",
                            "ExpireApprovedNotDue",
                            "AuthorizeExecutionAtDeadline",
                            "ReleaseExecutionAtDeadline",
                            "CloseRefusedAtDeadline",
                        ])
                        .effects(&[
                            "Expired",
                            "ExecutionReleased",
                            "Refused",
                        ])
                        .invariants(&[
                            "expiry_never_precedes_its_deadline",
                            "ended_decisions_record_their_end",
                        ]),
                ),
                scenario(
                    "durable_decision_withdrawal",
                    "durable_decision_machine.rs::withdraw_is_open_only_by_requester_or_host withdraws an open decision by its requester or the host before its deadline and refuses another withdrawer and a decided decision",
                    CoverageClaims::none()
                        .transitions(&[
                            "WithdrawByHost",
                            "WithdrawByRequester",
                            "WithdrawRefusedNotRequester",
                        ])
                        .effects(&[
                            "Withdrawn",
                            "Refused",
                        ])
                        .invariants(&[
                            "withdrawal_precedes_the_deadline",
                        ]),
                ),
                scenario(
                    "durable_decision_execution",
                    "durable_decision_machine.rs::execution_is_authorized_only_while_approved_with_the_held_binding, executed_replays_and_a_mismatched_binding_is_refused, a_permit_outstanding_across_the_deadline_settles_executed_or_expired and close_refused_never_follows_executed authorize a permit only for the held binding of an approved decision, record the execution only under an outstanding permit, replay it, release a permit with no commit, and close a permanent refusal",
                    CoverageClaims::none()
                        .transitions(&[
                            "AuthorizeExecution",
                            "AuthorizeExecutionRefusedSettlementOwed",
                            "AuthorizeExecutionRefusedBinding",
                            "ReleaseExecution",
                            "ReleaseExecutionRefusedNotAuthorized",
                            "RecordExecuted",
                            "RecordExecutedRefusedNotAuthorized",
                            "RecordExecutedRefusedBinding",
                            "RecordExecutedReplayed",
                            "RecordExecutedReplayRefusedBinding",
                            "CloseRefused",
                            "CloseRefusedWithPermit",
                        ])
                        .effects(&[
                            "ExecutionAuthorized",
                            "ExecutionReleased",
                            "Executed",
                            "ExecutionReplayed",
                            "ExecutionRefused",
                            "Refused",
                        ])
                        .invariants(&[
                            "approved_has_not_ended",
                            "permit_is_outstanding_only_while_approved",
                            "executed_names_its_held_request",
                            "only_executed_records_an_execution",
                        ]),
                ),
                scenario(
                    "durable_decision_approver_currentness",
                    "durable_decision_machine.rs::an_approver_who_is_no_longer_current_gets_no_permit refuses a permit when the approver who decided is no longer current, ends a decision with no outstanding permit refused with its notice owed, and holds one whose permit is outstanding until its owner settles it",
                    CoverageClaims::none()
                        .transitions(&[
                            "AuthorizeExecutionRefusedApproverRevoked",
                            "AuthorizeExecutionRefusedRevokedSettlementOwed",
                        ])
                        .effects(&[
                            "ExecutionRefused",
                            "Refused",
                        ])
                        .invariants(&[
                            "permit_is_outstanding_only_while_approved",
                            "ended_decisions_owe_their_notice",
                        ]),
                ),
                scenario(
                    "durable_decision_notice",
                    "durable_decision_machine.rs::notice_is_owed_once_at_the_end_for_routable_decisions owes one requester notice at every end of a routable decision, settles it delivered or failed, replays the same receipt and refuses a contradicting one, an unroutable requester's and a notice before the end",
                    CoverageClaims::none()
                        .transitions(&[
                            "SettleNoticeDeliveredRejected",
                            "SettleNoticeDeliveredExpired",
                            "SettleNoticeDeliveredWithdrawn",
                            "SettleNoticeDeliveredExecuted",
                            "SettleNoticeDeliveredExecutionRefused",
                            "SettleNoticeFailedRejected",
                            "SettleNoticeFailedExpired",
                            "SettleNoticeFailedWithdrawn",
                            "SettleNoticeFailedExecuted",
                            "SettleNoticeFailedExecutionRefused",
                            "SettleNoticeReplayedRejected",
                            "SettleNoticeReplayedExpired",
                            "SettleNoticeReplayedWithdrawn",
                            "SettleNoticeReplayedExecuted",
                            "SettleNoticeReplayedExecutionRefused",
                            "SettleNoticeRefusedRejected",
                            "SettleNoticeRefusedExpired",
                            "SettleNoticeRefusedWithdrawn",
                            "SettleNoticeRefusedExecuted",
                            "SettleNoticeRefusedExecutionRefused",
                            "SettleNoticeRefusedNotEndedOpen",
                            "SettleNoticeRefusedNotEndedApproved",
                        ])
                        .effects(&[
                            "NoticeSettled",
                            "Refused",
                        ])
                        .invariants(&[
                            "ended_decisions_owe_their_notice",
                        ]),
                ),
                scenario(
                    "durable_decision_cleanup",
                    "durable_decision_machine.rs::a_cleanup_is_opened_under_a_permit_and_settled_after_the_end opens an owner's cleanup only while it holds its permit, replays an open cleanup, keeps it owed across a release, a refusal and an expiry, settles it only after the decision ended, refuses a settlement before the end and once nothing is owed, and refuses an opening outside an approved decision",
                    CoverageClaims::none()
                        .transitions(&[
                            "OweCleanup",
                            "OweCleanupReplayed",
                            "OweCleanupRefusedNotAuthorized",
                            "OweCleanupRefusedNotApprovedOpen",
                            "OweCleanupRefusedNotApprovedRejected",
                            "OweCleanupRefusedNotApprovedExpired",
                            "OweCleanupRefusedNotApprovedWithdrawn",
                            "OweCleanupRefusedNotApprovedExecuted",
                            "OweCleanupRefusedNotApprovedExecutionRefused",
                            "SettleCleanupExecuted",
                            "SettleCleanupExecutionRefused",
                            "SettleCleanupExpired",
                            "SettleCleanupRefusedNotOwedRejected",
                            "SettleCleanupRefusedNotOwedExpired",
                            "SettleCleanupRefusedNotOwedWithdrawn",
                            "SettleCleanupRefusedNotOwedExecuted",
                            "SettleCleanupRefusedNotOwedExecutionRefused",
                            "SettleCleanupRefusedNotEndedOpen",
                            "SettleCleanupRefusedNotEndedApproved",
                        ])
                        .effects(&[
                            "CleanupOwed",
                            "CleanupSettled",
                            "Refused",
                        ])
                        .invariants(&[
                            "cleanup_follows_a_permit",
                            "cleanup_settles_after_the_end",
                        ]),
                ),
                scenario(
                    "durable_decision_reply",
                    "durable_decision_machine.rs::one_reply_settles_for_an_executed_decision settles the first reply of an executed decision by its digest, replays the same one, refuses another, and refuses a reply of a decision that did not execute",
                    CoverageClaims::none()
                        .transitions(&[
                            "SettleReply",
                            "SettleReplyReplayed",
                            "SettleReplyRefusedOther",
                            "SettleReplyRefusedNotExecutedOpen",
                            "SettleReplyRefusedNotExecutedApproved",
                            "SettleReplyRefusedNotExecutedRejected",
                            "SettleReplyRefusedNotExecutedExpired",
                            "SettleReplyRefusedNotExecutedWithdrawn",
                            "SettleReplyRefusedNotExecutedExecutionRefused",
                        ])
                        .effects(&[
                            "ReplySettled",
                            "Refused",
                        ])
                        .invariants(&[
                            "only_executed_settles_a_reply",
                        ]),
                ),
                scenario(
                    "durable_decision_terminal_latch",
                    "durable_decision_machine.rs::every_command_class_in_every_phase_is_total_and_only_mutates_where_intended and recover_from_state_refuses_each_torn_shape refuse every input an ended or approved decision does not accept with its typed refusal and a byte-identical state, and refuse a recovered row that breaks any invariant",
                    CoverageClaims::none()
                        .transitions(&[
                            "PresentRefusedNotOpenApproved",
                            "PresentRefusedNotOpenRejected",
                            "PresentRefusedNotOpenExpired",
                            "PresentRefusedNotOpenWithdrawn",
                            "PresentRefusedNotOpenExecuted",
                            "PresentRefusedNotOpenExecutionRefused",
                            "DecideRefusedNotOpenApproved",
                            "DecideRefusedNotOpenRejected",
                            "DecideRefusedNotOpenExpired",
                            "DecideRefusedNotOpenWithdrawn",
                            "DecideRefusedNotOpenExecuted",
                            "DecideRefusedNotOpenExecutionRefused",
                            "ReviewRefusedNotOpenApproved",
                            "ReviewRefusedNotOpenRejected",
                            "ReviewRefusedNotOpenExpired",
                            "ReviewRefusedNotOpenWithdrawn",
                            "ReviewRefusedNotOpenExecuted",
                            "ReviewRefusedNotOpenExecutionRefused",
                            "WithdrawRefusedNotOpenApproved",
                            "WithdrawRefusedNotOpenRejected",
                            "WithdrawRefusedNotOpenExpired",
                            "WithdrawRefusedNotOpenWithdrawn",
                            "WithdrawRefusedNotOpenExecuted",
                            "WithdrawRefusedNotOpenExecutionRefused",
                            "ExpireSettledRejected",
                            "ExpireSettledExpired",
                            "ExpireSettledWithdrawn",
                            "ExpireSettledExecuted",
                            "ExpireSettledExecutionRefused",
                            "AuthorizeExecutionRefusedNotApprovedOpen",
                            "AuthorizeExecutionRefusedNotApprovedRejected",
                            "AuthorizeExecutionRefusedNotApprovedExpired",
                            "AuthorizeExecutionRefusedNotApprovedWithdrawn",
                            "AuthorizeExecutionRefusedNotApprovedExecuted",
                            "AuthorizeExecutionRefusedNotApprovedExecutionRefused",
                            "ReleaseExecutionRefusedNotApprovedOpen",
                            "ReleaseExecutionRefusedNotApprovedRejected",
                            "ReleaseExecutionRefusedNotApprovedExpired",
                            "ReleaseExecutionRefusedNotApprovedWithdrawn",
                            "ReleaseExecutionRefusedNotApprovedExecuted",
                            "ReleaseExecutionRefusedNotApprovedExecutionRefused",
                            "RecordExecutedRefusedNotApprovedOpen",
                            "RecordExecutedRefusedNotApprovedRejected",
                            "RecordExecutedRefusedNotApprovedExpired",
                            "RecordExecutedRefusedNotApprovedWithdrawn",
                            "RecordExecutedRefusedNotApprovedExecutionRefused",
                            "CloseRefusedNotApprovedOpen",
                            "CloseRefusedNotApprovedRejected",
                            "CloseRefusedNotApprovedExpired",
                            "CloseRefusedNotApprovedWithdrawn",
                            "CloseRefusedNotApprovedExecuted",
                            "CloseRefusedNotApprovedExecutionRefused",
                        ])
                        .effects(&[
                            "Refused",
                        ])
                        .invariants(&[
                            "unheld_is_empty",
                            "held_records_are_named",
                            "review_stage_names_another_reviewer",
                            "reviewer_presentation_needs_a_reviewer",
                            "first_presentation_is_a_reading",
                            "open_has_no_outcome",
                            "approved_has_not_ended",
                            "evidence_and_decision_time_agree",
                            "decided_decisions_are_attested",
                            "permit_is_outstanding_only_while_approved",
                            "executed_names_its_held_request",
                            "only_executed_records_an_execution",
                            "ended_decisions_record_their_end",
                            "expiry_never_precedes_its_deadline",
                            "withdrawal_precedes_the_deadline",
                            "ended_decisions_owe_their_notice",
                            "cleanup_follows_a_permit",
                            "cleanup_settles_after_the_end",
                            "only_executed_settles_a_reply",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_detached_job_machine(),
            &[machine_anchor(
                "detached_job_authority",
                "DetachedJobMachine",
                "crates/meerkat-jobs/src/service.rs",
                "generated detached-job lifecycle authority with mechanical CAS and typed projection",
                CoverageClaims::none()
                    .transitions(&[
                        "SubmitQueued",
                        "ClaimQueued",
                        "ClaimRetryScheduled",
                        "RenewRunningLease",
                        "RenewExternalWaitLease",
                        "ReportRunningProgress",
                        "ReportExternalWaitProgress",
                        "EmitRunningNotification",
                        "EmitExternalWaitNotification",
                        "SuppressRunningNotificationReplay",
                        "SuppressExternalWaitNotificationReplay",
                        "RecordRunningCheckpoint",
                        "RecordExternalWaitCheckpoint",
                        "WaitExternalFromRunning",
                        "ResumeRunningFromExternal",
                        "RequestCancelRunning",
                        "RequestCancelWaitingExternal",
                        "RequestCancelAlreadyRequestedRunning",
                        "RequestCancelAlreadyRequestedWaitingExternal",
                        "RequestCancelAlreadyCancelled",
                        "RequestCancelQueued",
                        "RequestCancelRetryScheduled",
                        "RequestCancelLossObserved",
                        "LeaseExpiresRunning",
                        "LeaseExpiresWaitingExternal",
                        "ScheduleRetryAfterLoss",
                        "ClassifyNonResumableWorkerLoss",
                        "CompleteRunningAttempt",
                        "CompleteWaitingExternalAttempt",
                        "FailRunningAttempt",
                        "FailWaitingExternalAttempt",
                        "AcknowledgeRunningCancel",
                        "AcknowledgeWaitingExternalCancel",
                        "MarkQueuedNeedsAttention",
                        "MarkRunningNeedsAttention",
                        "MarkWaitingExternalNeedsAttention",
                        "MarkLossObservedNeedsAttention",
                        "MarkRetryScheduledNeedsAttention",
                        "ApplySucceededDelivery",
                        "ApplyFailedDelivery",
                        "ApplyCancelledDelivery",
                        "ApplyWorkerLostDelivery",
                        "ApplyNeedsAttentionDelivery",
                        "ApplyRunningNotificationDelivery",
                        "ApplyWaitingExternalNotificationDelivery",
                        "ApplyLossObservedNotificationDelivery",
                        "ApplyRetryScheduledNotificationDelivery",
                        "ApplySucceededNotificationDelivery",
                        "ApplyFailedNotificationDelivery",
                        "ApplyCancelledNotificationDelivery",
                        "ApplyWorkerLostNotificationDelivery",
                        "ApplyNeedsAttentionNotificationDelivery",
                        "ObserveRunningNotificationDeliveryAlreadyApplied",
                        "ObserveWaitingExternalNotificationDeliveryAlreadyApplied",
                        "ObserveLossObservedNotificationDeliveryAlreadyApplied",
                        "ObserveRetryScheduledNotificationDeliveryAlreadyApplied",
                        "ObserveSucceededNotificationDeliveryAlreadyApplied",
                        "ObserveFailedNotificationDeliveryAlreadyApplied",
                        "ObserveCancelledNotificationDeliveryAlreadyApplied",
                        "ObserveWorkerLostNotificationDeliveryAlreadyApplied",
                        "ObserveNeedsAttentionNotificationDeliveryAlreadyApplied",
                        "ObserveSucceededDeliveryAlreadyApplied",
                        "ObserveFailedDeliveryAlreadyApplied",
                        "ObserveCancelledDeliveryAlreadyApplied",
                        "ObserveWorkerLostDeliveryAlreadyApplied",
                        "ObserveNeedsAttentionDeliveryAlreadyApplied",
                    ])
                    .effects(&[
                        "JobSubmitted",
                        "AttemptClaimed",
                        "LeaseRenewed",
                        "ProgressAccepted",
                        "NotificationCommitted",
                        "NotificationSuppressed",
                        "CheckpointAccepted",
                        "ExternalWaitAccepted",
                        "RunningResumed",
                        "CancelRequested",
                        "LeaseExpiryRecorded",
                        "RetryScheduled",
                        "TerminalCommitted",
                        "DeliveryApplied",
                    ])
                    .invariants(&[
                        "fence_tracks_claim_count",
                        "no_attempt_has_no_attempt_authority",
                        "checkpoint_requires_attempt",
                        "active_execution_requires_attempt_authority",
                        "notification_identity_and_sequence_cardinality_match",
                        "applied_notifications_are_committed",
                        "terminal_requires_delivery",
                        "nonterminal_has_no_terminal_delivery",
                        "terminal_delivery_follows_every_notification",
                    ]),
            )],
            &[
                scenario(
                    "detached_job_reopen_preserves_committed_authority",
                    "recovery rehydrates the committed attempt, fence, lease, checkpoint, and runner handle without minting new authority",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClaimQueued",
                            "RecordRunningCheckpoint",
                            "LeaseExpiresRunning",
                            "ScheduleRetryAfterLoss",
                            "ClaimRetryScheduled",
                        ])
                        .effects(&[
                            "AttemptClaimed",
                            "CheckpointAccepted",
                            "LeaseExpiryRecorded",
                            "RetryScheduled",
                        ]),
                ),
                scenario(
                    "detached_job_terminal_outbox_is_atomic",
                    "all terminal kinds commit typed result delivery and acknowledge it through generated authority",
                    CoverageClaims::none()
                        .effects(&["TerminalCommitted", "DeliveryApplied"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_runtime_delivery_machine(),
            &[machine_anchor(
                "runtime_delivery_authority",
                "RuntimeDeliveryMachine",
                "crates/meerkat-runtime/src/delivery_inbox.rs",
                "generated runtime delivery identity, sequence, ordered application, and out-of-band acknowledgement authority with mechanical store CAS",
                CoverageClaims::none()
                    .transitions(&[
                        "CommitNewDelivery",
                        "ReuseCommittedDelivery",
                        "ApplyNextDelivery",
                        "ObserveAlreadyAppliedDelivery",
                        "AcknowledgeNextDelivery",
                        "AcknowledgeAheadOfCursor",
                        "ObserveAlreadyAppliedAcknowledgement",
                        "AdvanceOverAcknowledgedDelivery",
                        "AdvanceAcknowledgedPrefixNothingParked",
                    ])
                    .effects(&[
                        "DeliveryCommitted",
                        "DeliveryReused",
                        "DeliveryApplied",
                        "DeliveryAcknowledged",
                        "AcknowledgedPrefixAdvanced",
                        "AcknowledgedPrefixAtRest",
                    ])
                    .invariants(&[
                        "applied_cursor_does_not_pass_committed_sequence",
                        "empty_delivery_set_has_zero_sequence",
                        "delivery_identity_and_sequence_cardinality_match",
                        "committed_sequence_cardinality_tracks_high_water",
                        "applied_cursor_is_never_acknowledged_pending",
                    ]),
            )],
            &[
                scenario(
                    "runtime_delivery_idempotent_commit",
                    "a stable delivery identity receives one generated sequence and exact replay reuses it",
                    CoverageClaims::none()
                        .transitions(&["CommitNewDelivery", "ReuseCommittedDelivery"])
                        .effects(&["DeliveryCommitted", "DeliveryReused"]),
                ),
                scenario(
                    "runtime_delivery_ordered_application",
                    "generated cursor authority applies each committed delivery exactly once in order",
                    CoverageClaims::none()
                        .transitions(&[
                            "ApplyNextDelivery",
                            "ObserveAlreadyAppliedDelivery",
                        ])
                        .effects(&["DeliveryApplied"]),
                ),
                scenario(
                    "runtime_delivery_out_of_band_acknowledgement",
                    "an acknowledgement at the cursor applies the row; one ahead of the cursor is recorded instead of refused, and the cursor later advances over the contiguous acknowledged prefix without re-application, so out-of-order acknowledgement never wedges the queue",
                    CoverageClaims::none()
                        .transitions(&[
                            "AcknowledgeNextDelivery",
                            "AcknowledgeAheadOfCursor",
                            "ObserveAlreadyAppliedAcknowledgement",
                            "AdvanceOverAcknowledgedDelivery",
                            "AdvanceAcknowledgedPrefixNothingParked",
                        ])
                        .effects(&[
                            "DeliveryApplied",
                            "DeliveryAcknowledged",
                            "AcknowledgedPrefixAdvanced",
                            "AcknowledgedPrefixAtRest",
                        ])
                        .invariants(&["applied_cursor_is_never_acknowledged_pending"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_session_document_machine(),
            &[machine_anchor(
                "session_document_authority",
                "SessionDocumentMachine",
                "crates/meerkat-core/src/generated/session_document.rs",
                "generated SessionDocumentMachine owner for MarkSessionInitialTurnPendingInactiveOrPending, MarkSessionInitialTurnPendingConsumed, StartSessionInitialTurnPending, StartSessionInitialTurnInactive, StartSessionInitialTurnConsumed, ResolveSessionFirstTurnOverridesAllowed, ResolveSessionFirstTurnOverridesDenied, StageSessionInitialPromptStore, StageSessionInitialPromptClear, StageSessionToolResults, ConsumeSessionDeferredInputsPending, ConsumeSessionDeferredInputsInactive, ConsumeSessionDeferredInputsConsumed, RestoreSessionConsumedInputs, RestoreSessionConsumedInputsNoPhaseRollback, RecoverSessionFirstTurnPhase, ResolveRealtimeItemObservedDiscardedAssistant, ResolveRealtimeItemObservedPresent, ResolveRealtimeItemSkipped, ResolveRealtimeUserTranscriptFinalEmpty, ResolveRealtimeUserTranscriptFinalStore, ResolveRealtimeUserTranscriptFinalReplayOrConflict, ResolveRealtimeAssistantDeltaInvalidOrDuplicate, ResolveRealtimeAssistantDeltaDiscarded, ResolveRealtimeAssistantDeltaLaneConflict, ResolveRealtimeAssistantDeltaAccepted, ResolveRealtimeAssistantReplacementInvalid, ResolveRealtimeAssistantReplacementDiscarded, ResolveRealtimeAssistantReplacementLocked, ResolveRealtimeAssistantReplacementLaneConflict, ResolveRealtimeAssistantReplacementAccepted, ResolveRealtimeAssistantTurnCompletedInvalid, ResolveRealtimeAssistantTurnCompletedDiscard, ResolveRealtimeAssistantTurnCompletedToolUse, ResolveRealtimeAssistantTurnCompletedRecord, ResolveRealtimeAssistantTurnInterruptedInvalid, ResolveRealtimeAssistantTurnInterruptedValid, ResolveRealtimeMaterializeAlreadyDone, ResolveRealtimeMaterializeWaitForPredecessor, ResolveRealtimeMaterializeSkipped, ResolveRealtimeMaterializeWaitForReadyText, ResolveRealtimeMaterializeUser, ResolveRealtimeMaterializeAssistant, ResolveRealtimeMaterializeAssistantMissingCompletion, AuthorizeRestoreRealtimeTranscriptState, SessionFirstTurnPhaseResolved, SessionFirstTurnOverridesResolved, SessionInitialPromptStageResolved, SessionToolResultsStageResolved, SessionConsumedInputsRestoreResolved, SessionFirstTurnPhaseRecovered, RealtimeTranscriptEventResolved, RealtimeMaterializeCandidateResolved, RealtimeTranscriptSnapshotRestoreAuthorized, AuthorizeSessionMetadataPersist, AuthorizeSessionBuildStatePersist, RestoreSessionBuildState, SessionMetadataPersistAuthorized, SessionBuildStatePersistAuthorized, and SessionBuildStateRestoreAuthorized",
                CoverageClaims::none()
                    .transitions(&[
                        "MarkSessionInitialTurnPendingInactiveOrPending",
                        "MarkSessionInitialTurnPendingConsumed",
                        "StartSessionInitialTurnPending",
                        "StartSessionInitialTurnInactive",
                        "StartSessionInitialTurnConsumed",
                        "ResolveSessionFirstTurnOverridesAllowed",
                        "ResolveSessionFirstTurnOverridesDenied",
                        "StageSessionInitialPromptStore",
                        "StageSessionInitialPromptClear",
                        "StageSessionToolResults",
                        "ConsumeSessionDeferredInputsPending",
                        "ConsumeSessionDeferredInputsInactive",
                        "ConsumeSessionDeferredInputsConsumed",
                        "RestoreSessionConsumedInputs",
                        "RestoreSessionConsumedInputsNoPhaseRollback",
                        "RecoverSessionFirstTurnPhase",
                        "ResolveRealtimeItemObservedDiscardedAssistant",
                        "ResolveRealtimeItemObservedPresent",
                        "ResolveRealtimeItemSkipped",
                        "ResolveRealtimeUserTranscriptFinalEmpty",
                        "ResolveRealtimeUserTranscriptFinalStore",
                        "ResolveRealtimeUserTranscriptFinalReplayOrConflict",
                        "ResolveRealtimeAssistantDeltaInvalidOrDuplicate",
                        "ResolveRealtimeAssistantDeltaDiscarded",
                        "ResolveRealtimeAssistantDeltaLaneConflict",
                        "ResolveRealtimeAssistantDeltaAccepted",
                        "ResolveRealtimeAssistantReplacementInvalid",
                        "ResolveRealtimeAssistantReplacementDiscarded",
                        "ResolveRealtimeAssistantReplacementLocked",
                        "ResolveRealtimeAssistantReplacementLaneConflict",
                        "ResolveRealtimeAssistantReplacementAccepted",
                        "ResolveRealtimeAssistantTurnCompletedInvalid",
                        "ResolveRealtimeAssistantTurnCompletedDiscard",
                        "ResolveRealtimeAssistantTurnCompletedToolUse",
                        "ResolveRealtimeAssistantTurnCompletedRecord",
                        "ResolveRealtimeAssistantTurnInterruptedInvalid",
                        "ResolveRealtimeAssistantTurnInterruptedValid",
                        "ResolveRealtimeMaterializeAlreadyDone",
                        "ResolveRealtimeMaterializeWaitForPredecessor",
                        "ResolveRealtimeMaterializeSkipped",
                        "ResolveRealtimeMaterializeWaitForReadyText",
                        "ResolveRealtimeMaterializeUser",
                        "ResolveRealtimeMaterializeAssistant",
                        "ResolveRealtimeMaterializeAssistantMissingCompletion",
                        "AuthorizeRestoreRealtimeTranscriptState",
                        "AuthorizeSessionMetadataPersist",
                        "AuthorizeSessionBuildStatePersist",
                        "RestoreSessionBuildState",
                        "ApplyPendingToolResults",
                        "ResolveRuntimeCheckpointProjectionActive",
                        "ResolveRuntimeCheckpointProjectionArchived",
                        "ResolveSessionDocumentLifecycleMergeArchivedAbsorbing",
                        "ResolveSessionDocumentLifecycleMergeAuthority",
                    ])
                    .effects(&[
                        "SessionFirstTurnPhaseResolved",
                        "SessionFirstTurnOverridesResolved",
                        "SessionInitialPromptStageResolved",
                        "SessionToolResultsStageResolved",
                        "SessionConsumedInputsRestoreResolved",
                        "SessionFirstTurnPhaseRecovered",
                        "RealtimeTranscriptEventResolved",
                        "RealtimeMaterializeCandidateResolved",
                        "RealtimeTranscriptSnapshotRestoreAuthorized",
                        "SessionMetadataPersistAuthorized",
                        "SessionBuildStatePersistAuthorized",
                        "SessionBuildStateRestoreAuthorized",
                        "RuntimeCheckpointProjectionResolved",
                        "SessionDocumentLifecycleMergeResolved",
                    ]),
            )],
            &[
                scenario(
                    "session_first_turn_pending_consume",
                    "MarkSessionInitialTurnPendingInactiveOrPending, MarkSessionInitialTurnPendingConsumed, StartSessionInitialTurnPending, StartSessionInitialTurnInactive, StartSessionInitialTurnConsumed, ConsumeSessionDeferredInputsPending, ConsumeSessionDeferredInputsInactive, and ConsumeSessionDeferredInputsConsumed own the per-session first-turn phase registry and emit SessionFirstTurnPhaseResolved without handwritten phase mutation",
                    CoverageClaims::none()
                        .transitions(&[
                            "MarkSessionInitialTurnPendingInactiveOrPending",
                            "MarkSessionInitialTurnPendingConsumed",
                            "StartSessionInitialTurnPending",
                            "StartSessionInitialTurnInactive",
                            "StartSessionInitialTurnConsumed",
                            "ConsumeSessionDeferredInputsPending",
                            "ConsumeSessionDeferredInputsInactive",
                            "ConsumeSessionDeferredInputsConsumed",
                        ])
                        .effects(&["SessionFirstTurnPhaseResolved"]),
                ),
                scenario(
                    "session_initial_inputs_stage",
                    "StageSessionInitialPromptStore, StageSessionInitialPromptClear, StageSessionToolResults, ResolveSessionFirstTurnOverridesAllowed, and ResolveSessionFirstTurnOverridesDenied resolve initial-prompt and tool-results staging plus build-override legality from the machine-owned phase map under SessionInitialPromptStageResolved, SessionToolResultsStageResolved, and SessionFirstTurnOverridesResolved",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveSessionFirstTurnOverridesAllowed",
                            "ResolveSessionFirstTurnOverridesDenied",
                            "StageSessionInitialPromptStore",
                            "StageSessionInitialPromptClear",
                            "StageSessionToolResults",
                        ])
                        .effects(&[
                            "SessionFirstTurnPhaseResolved",
                            "SessionFirstTurnOverridesResolved",
                            "SessionInitialPromptStageResolved",
                            "SessionToolResultsStageResolved",
                        ]),
                ),
                scenario(
                    "session_first_turn_restore_recover",
                    "RestoreSessionConsumedInputs, RestoreSessionConsumedInputsNoPhaseRollback, and RecoverSessionFirstTurnPhase rehydrate the per-session phase and presence/count registry from consumed-input rollback and durable snapshots under SessionConsumedInputsRestoreResolved and SessionFirstTurnPhaseRecovered",
                    CoverageClaims::none()
                        .transitions(&[
                            "RestoreSessionConsumedInputs",
                            "RestoreSessionConsumedInputsNoPhaseRollback",
                            "RecoverSessionFirstTurnPhase",
                        ])
                        .effects(&[
                            "SessionFirstTurnPhaseResolved",
                            "SessionConsumedInputsRestoreResolved",
                            "SessionFirstTurnPhaseRecovered",
                        ]),
                ),
                scenario(
                    "session_realtime_transcript_event_resolve",
                    "ResolveRealtimeItemObservedDiscardedAssistant, ResolveRealtimeItemObservedPresent, ResolveRealtimeItemSkipped, ResolveRealtimeUserTranscriptFinalEmpty, ResolveRealtimeUserTranscriptFinalStore, ResolveRealtimeUserTranscriptFinalReplayOrConflict, ResolveRealtimeAssistantDeltaInvalidOrDuplicate, ResolveRealtimeAssistantDeltaDiscarded, ResolveRealtimeAssistantDeltaLaneConflict, ResolveRealtimeAssistantDeltaAccepted, ResolveRealtimeAssistantReplacementInvalid, ResolveRealtimeAssistantReplacementDiscarded, ResolveRealtimeAssistantReplacementLocked, ResolveRealtimeAssistantReplacementLaneConflict, ResolveRealtimeAssistantReplacementAccepted, ResolveRealtimeAssistantTurnCompletedInvalid, ResolveRealtimeAssistantTurnCompletedDiscard, ResolveRealtimeAssistantTurnCompletedToolUse, ResolveRealtimeAssistantTurnInterruptedInvalid, and ResolveRealtimeAssistantTurnInterruptedValid resolve the realtime-transcript action vector from typed raw observations (set membership, segment concat emptiness, lane, completion) under RealtimeTranscriptEventResolved without the shell deciding; the shell mirrors the emitted action vector onto its bulky SessionRealtimeTranscriptState",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveRealtimeItemObservedDiscardedAssistant",
                            "ResolveRealtimeItemObservedPresent",
                            "ResolveRealtimeItemSkipped",
                            "ResolveRealtimeUserTranscriptFinalEmpty",
                            "ResolveRealtimeUserTranscriptFinalStore",
                            "ResolveRealtimeUserTranscriptFinalReplayOrConflict",
                            "ResolveRealtimeAssistantDeltaInvalidOrDuplicate",
                            "ResolveRealtimeAssistantDeltaDiscarded",
                            "ResolveRealtimeAssistantDeltaLaneConflict",
                            "ResolveRealtimeAssistantDeltaAccepted",
                            "ResolveRealtimeAssistantReplacementInvalid",
                            "ResolveRealtimeAssistantReplacementDiscarded",
                            "ResolveRealtimeAssistantReplacementLocked",
                            "ResolveRealtimeAssistantReplacementLaneConflict",
                            "ResolveRealtimeAssistantReplacementAccepted",
                            "ResolveRealtimeAssistantTurnCompletedInvalid",
                            "ResolveRealtimeAssistantTurnCompletedDiscard",
                            "ResolveRealtimeAssistantTurnCompletedToolUse",
                            "ResolveRealtimeAssistantTurnInterruptedInvalid",
                            "ResolveRealtimeAssistantTurnInterruptedValid",
                        ])
                        .effects(&["RealtimeTranscriptEventResolved"]),
                ),
                scenario(
                    "session_realtime_transcript_materialize_and_restore",
                    "ResolveRealtimeAssistantTurnCompletedRecord, ResolveRealtimeMaterializeAlreadyDone, ResolveRealtimeMaterializeWaitForPredecessor, ResolveRealtimeMaterializeSkipped, ResolveRealtimeMaterializeWaitForReadyText, ResolveRealtimeMaterializeUser, ResolveRealtimeMaterializeAssistant, ResolveRealtimeMaterializeAssistantMissingCompletion, and AuthorizeRestoreRealtimeTranscriptState resolve the per-item materialize verdict and durable snapshot-restore legality under RealtimeMaterializeCandidateResolved and RealtimeTranscriptSnapshotRestoreAuthorized; the shell performs only the topological ordering and message assembly",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveRealtimeItemSkipped",
                            "ResolveRealtimeAssistantTurnCompletedRecord",
                            "ResolveRealtimeMaterializeAlreadyDone",
                            "ResolveRealtimeMaterializeWaitForPredecessor",
                            "ResolveRealtimeMaterializeSkipped",
                            "ResolveRealtimeMaterializeWaitForReadyText",
                            "ResolveRealtimeMaterializeUser",
                            "ResolveRealtimeMaterializeAssistant",
                            "ResolveRealtimeMaterializeAssistantMissingCompletion",
                            "AuthorizeRestoreRealtimeTranscriptState",
                        ])
                        .effects(&[
                            "RealtimeMaterializeCandidateResolved",
                            "RealtimeTranscriptSnapshotRestoreAuthorized",
                        ]),
                ),
                scenario(
                    "session_durable_config_authorize_restore",
                    "AuthorizeSessionMetadataPersist, AuthorizeSessionBuildStatePersist, and RestoreSessionBuildState decide durable-config persist/restore admission from typed presence/count/kind observations the meerkat-core shell extracts from SessionMetadata and SessionBuildState under SessionMetadataPersistAuthorized, SessionBuildStatePersistAuthorized, and SessionBuildStateRestoreAuthorized; a rejected request matches no transition and surfaces as Err, and the shell mirrors the verdict and passes the original typed value through unchanged",
                    CoverageClaims::none()
                        .transitions(&[
                            "AuthorizeSessionMetadataPersist",
                            "AuthorizeSessionBuildStatePersist",
                            "RestoreSessionBuildState",
                        ])
                        .effects(&[
                            "SessionMetadataPersistAuthorized",
                            "SessionBuildStatePersistAuthorized",
                            "SessionBuildStateRestoreAuthorized",
                        ]),
                ),
                scenario(
                    "session_operator_instruction_region",
                    "RecoverSessionInstructionState, RecoverSessionInstructionTarget and RecoverSessionInstructionEffective recover the per-session owner and the mob it names, the target generation and the entry sequence, then the recorded target and the slots in effect per slot (revision, effect, digest, body bytes) with the generation they realize and the later entry-sequence high-water, and refuse a torn projection; RecordInstructionTargetAdvance, RecordInstructionTargetActiveBudgetExceeded, RecordInstructionTargetSlotLimitExceeded, RecordInstructionTargetAlreadyRecorded, RecordInstructionTargetOwnedBySession and RecordInstructionTargetOwnedByOtherMob record a mob snapshot by generation alone for the mob that owns the target, within the slot limit and the active budget, and refuse one over either; RecordInstructionTargetAdopt, RecordInstructionTargetAdoptActiveBudgetExceeded and RecordInstructionTargetAdoptSlotLimitExceeded take over, in one step, the session-owned target of a mob member's session (its host wrote it before the mob seated the session: an attach) within the same limits, and a session-owned target of a session no mob seated refuses the record; SetSessionInstructionNew, SetSessionInstructionAdvance, SetSessionInstructionActiveBudgetExceeded, SetSessionInstructionDuplicate, SetSessionInstructionStale, SetSessionInstructionConflict, SetSessionInstructionOwnedByMob, SetSessionInstructionSlotLimitExceeded and SetSessionInstructionUnknownSlot decide a session-owned write per slot from the recorded slot, and SetSessionInstructionMemberSession refuses every write of its own host on a mob member's session, from the session's binding fact; RebindInstructionOwner attaches a mob to a session-owned target from the slots in effect and RebindInstructionOwnerUnowned starts a new owner of an unowned target from that empty target, each checking ownership in a guard of its own, RebindInstructionOwnerMemberSession refuses a mob member's session to its own host, and no rebind takes a mob-owned target; ReleaseInstructionTarget, ReleaseInstructionTargetAlreadyUnowned, ReleaseInstructionTargetOwnedByOtherMob and ReleaseInstructionTargetOwnedBySession let only the owning mob release its target, which empties it so that the next fresh run start revokes what the mob had in effect, and the release verdict says whether the mob owned it; ResolveRunStartInstructionsApply, ResolveRunStartInstructionsNoChange, ResolveRunStartInstructionsDeferredLeadingPrefix and ResolveRunStartInstructionsDeferredUnavailable decide at a run start, from the machine's own target and slots in effect, whether one coalesced entry applies the pending changes, which puts the target's Active slots in effect; AuthorizeInstructionFoldAtRunStart and AuthorizeInstructionFoldEffective decide the set a compaction fold renders. The shell persists the machine's state and decides nothing",
                    CoverageClaims::none()
                        .transitions(&[
                            "RecoverSessionInstructionState",
                            "RecoverSessionInstructionTarget",
                            "RecoverSessionInstructionEffective",
                            "RecordInstructionTargetAdvance",
                            "RecordInstructionTargetActiveBudgetExceeded",
                            "RecordInstructionTargetSlotLimitExceeded",
                            "RecordInstructionTargetAlreadyRecorded",
                            "RecordInstructionTargetOwnedBySession",
                            "RecordInstructionTargetOwnedByOtherMob",
                            "RecordInstructionTargetAdopt",
                            "RecordInstructionTargetAdoptActiveBudgetExceeded",
                            "RecordInstructionTargetAdoptSlotLimitExceeded",
                            "SetSessionInstructionNew",
                            "SetSessionInstructionAdvance",
                            "SetSessionInstructionActiveBudgetExceeded",
                            "SetSessionInstructionDuplicate",
                            "SetSessionInstructionStale",
                            "SetSessionInstructionConflict",
                            "SetSessionInstructionOwnedByMob",
                            "SetSessionInstructionSlotLimitExceeded",
                            "SetSessionInstructionUnknownSlot",
                            "SetSessionInstructionMemberSession",
                            "RebindInstructionOwner",
                            "RebindInstructionOwnerUnowned",
                            "RebindInstructionOwnerMemberSession",
                            "ReleaseInstructionTarget",
                            "ReleaseInstructionTargetAlreadyUnowned",
                            "ReleaseInstructionTargetOwnedByOtherMob",
                            "ReleaseInstructionTargetOwnedBySession",
                            "ResolveRunStartInstructionsApply",
                            "ResolveRunStartInstructionsNoChange",
                            "ResolveRunStartInstructionsDeferredLeadingPrefix",
                            "ResolveRunStartInstructionsDeferredUnavailable",
                            "AuthorizeInstructionFoldAtRunStart",
                            "AuthorizeInstructionFoldEffective",
                        ])
                        .effects(&[
                            "SessionInstructionStateRecovered",
                            "InstructionTargetRecorded",
                            "InstructionTargetRefused",
                            "InstructionOwnerRebound",
                            "InstructionTargetReleased",
                            "InstructionEntryAuthorized",
                            "InstructionEntryNotNeeded",
                            "InstructionApplicationDeferred",
                            "InstructionFoldAuthorized",
                        ])
                        .invariants(&[
                            "instruction_state_maps_lockstep",
                            "instruction_owner_present_with_target",
                            "instruction_slot_count_bounded",
                            "instruction_active_bytes_bounded",
                            "instruction_entry_sequence_covers_effective",
                            "instruction_mob_owner_names_its_mob",
                        ]),
                ),
                scenario(
                    "session_activation_body_retirement_region",
                    "RecoverSessionActivationBodies recovers, per instruction activation key, how many activation rows the session's transcript holds, how many of them (oldest first) carry a retired body and whether the newest row is the session's own, and refuses a torn projection (maps naming different keys, a key without rows, more retired rows than rows, a retired own newest row); AuthorizeActivationBodyRetirement decides, under ActivationBodyRetirementAuthorized, that a compaction retires every row a later row of its key follows, never lowers a recovered count and never retires an own newest row. The shell maps the retired count of each key onto that key's oldest rows and decides nothing",
                    CoverageClaims::none()
                        .transitions(&[
                            "RecoverSessionActivationBodies",
                            "AuthorizeActivationBodyRetirement",
                        ])
                        .effects(&["ActivationBodyRetirementAuthorized"])
                        .invariants(&[
                            "activation_body_maps_lockstep",
                            "activation_effective_body_live",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_session_turn_admission_machine(),
            &[machine_anchor(
                "session_turn_admission_authority",
                "SessionTurnAdmissionMachine",
                "crates/meerkat-session/src/generated/session_turn_admission.rs",
                "generated SessionTurnAdmissionMachine owner for the ephemeral turn-admission lifecycle: ProjectTurnAdmission, ClaimTurn, AbortClaim, BeginTurn, ResolveTurn, FinalizeTurnToShutdown, FinalizeTurnToIdle, RequestInterruptAdmittedFirst, RequestInterruptAdmittedDuplicate, RequestInterruptRunningFirst, RequestInterruptRunningDuplicate, RequestShutdownImmediateIdle, RequestShutdownImmediateAdmitted, RequestShutdownDeferredRunning, RequestShutdownDeferredCompleting, RequestShutdownAlreadyShuttingDown, ResolvePendingAdmissionDrained, AuthorizeSessionTeardown, AuthorizeCancelAfterBoundaryAdmitted, AuthorizeCancelAfterBoundaryRunning, AuthorizeStartTurnDispatchAdmitted, AuthorizeStartTurnDispatchShuttingDown, ResolveDispositionContentTurn, ResolveDispositionResumePendingWithBoundary, ResolveDispositionResumePendingWithoutBoundary, ResolveDispositionDirectPrompt, ResolveDispositionDirectPending, ResolveDispositionDirectNoPending, ResolveDispositionResumeRun, ResolveRuntimeKeepAliveEnable, ResolveRuntimeKeepAlivePreserve, and ResolveLastStartTurnPublicTerminalNoPending; effects TurnAdmissionProjected, TurnInterruptRequested, PendingAdmissionDrainRequested, SessionTeardownAuthorized, StartTurnDispatchResolved, CancelAfterBoundaryAuthorized, StartTurnDispositionResolved, StartTurnPublicTerminalResolved, RuntimeKeepAliveResolved; invariants shutdown_phase_is_not_active, drain_obligation_only_while_shutting_down, and teardown_authorization_only_after_drain",
                CoverageClaims::none()
                    .transitions(&[
                        "ProjectTurnAdmissionIdle",
                        "ProjectTurnAdmissionAdmitted",
                        "ProjectTurnAdmissionRunning",
                        "ProjectTurnAdmissionCompleting",
                        "ProjectTurnAdmissionShuttingDown",
                        "ClaimTurn",
                        "AbortClaim",
                        "BeginTurn",
                        "ResolveTurn",
                        "FinalizeTurnToShutdown",
                        "FinalizeTurnToIdle",
                        "RequestInterruptAdmittedFirst",
                        "RequestInterruptAdmittedDuplicate",
                        "RequestInterruptRunningFirst",
                        "RequestInterruptRunningDuplicate",
                        "RequestShutdownImmediateIdle",
                        "RequestShutdownImmediateAdmitted",
                        "RequestShutdownDeferredRunning",
                        "RequestShutdownDeferredCompleting",
                        "RequestShutdownAlreadyShuttingDown",
                        "ResolvePendingAdmissionDrained",
                        "AuthorizeSessionTeardown",
                        "AuthorizeCancelAfterBoundaryAdmitted",
                        "AuthorizeStartTurnDispatchAdmitted",
                        "AuthorizeStartTurnDispatchShuttingDown",
                        "AuthorizeCancelAfterBoundaryRunning",
                        "ResolveDispositionContentTurn",
                        "ResolveDispositionResumePendingWithBoundary",
                        "ResolveDispositionResumePendingWithoutBoundary",
                        "ResolveDispositionDirectPrompt",
                        "ResolveDispositionDirectPending",
                        "ResolveDispositionDirectNoPending",
                        "ResolveDispositionResumeRun",
                        "ResolveRuntimeKeepAliveEnable",
                        "ResolveRuntimeKeepAlivePreserve",
                        "ResolveLastStartTurnPublicTerminalNoPendingIdle",
                        "ResolveLastStartTurnPublicTerminalNoPendingAdmitted",
                        "ResolveLastStartTurnPublicTerminalNoPendingRunning",
                        "ResolveLastStartTurnPublicTerminalNoPendingCompleting",
                        "ResolveLastStartTurnPublicTerminalNoPendingShuttingDown",
                    ])
                    .effects(&[
                        "TurnAdmissionProjected",
                        "TurnInterruptRequested",
                        "PendingAdmissionDrainRequested",
                        "SessionTeardownAuthorized",
                        "StartTurnDispatchResolved",
                        "CancelAfterBoundaryAuthorized",
                        "StartTurnDispositionResolved",
                        "StartTurnPublicTerminalResolved",
                        "RuntimeKeepAliveResolved",
                    ])
                    .invariants(&[
                        "shutdown_phase_is_not_active",
                        "drain_obligation_only_while_shutting_down",
                        "teardown_authorization_only_after_drain",
                    ]),
            )],
            &[
                scenario(
                    "turn_admission_claim_run_finalize",
                    "ClaimTurn, BeginTurn, ResolveTurn, FinalizeTurnToIdle, FinalizeTurnToShutdown, AbortClaim, and ProjectTurnAdmission own the Idle/Admitted/Running/Completing/ShuttingDown turn-admission phase and emit TurnAdmissionProjected without handwritten phase mutation",
                    CoverageClaims::none()
                        .transitions(&[
                            "ProjectTurnAdmissionIdle",
                            "ProjectTurnAdmissionAdmitted",
                            "ProjectTurnAdmissionRunning",
                            "ProjectTurnAdmissionCompleting",
                            "ProjectTurnAdmissionShuttingDown",
                            "ClaimTurn",
                            "AbortClaim",
                            "BeginTurn",
                            "ResolveTurn",
                            "FinalizeTurnToShutdown",
                            "FinalizeTurnToIdle",
                        ])
                        .effects(&["TurnAdmissionProjected"]),
                ),
                scenario(
                    "turn_admission_interrupt_and_shutdown",
                    "RequestInterruptAdmittedFirst, RequestInterruptAdmittedDuplicate, RequestInterruptRunningFirst, RequestInterruptRunningDuplicate, RequestShutdownImmediateIdle, RequestShutdownImmediateAdmitted, RequestShutdownDeferredRunning, RequestShutdownDeferredCompleting, and RequestShutdownAlreadyShuttingDown resolve interrupt wake feedback and immediate-or-deferred shutdown under TurnInterruptRequested and TurnAdmissionProjected while preserving the shutdown-not-active invariant",
                    CoverageClaims::none()
                        .transitions(&[
                            "ProjectTurnAdmissionIdle",
                            "ProjectTurnAdmissionAdmitted",
                            "ProjectTurnAdmissionRunning",
                            "ProjectTurnAdmissionCompleting",
                            "ProjectTurnAdmissionShuttingDown",
                            "ResolveTurn",
                            "RequestInterruptAdmittedFirst",
                            "RequestInterruptAdmittedDuplicate",
                            "RequestInterruptRunningFirst",
                            "RequestInterruptRunningDuplicate",
                            "RequestShutdownImmediateIdle",
                            "RequestShutdownImmediateAdmitted",
                            "RequestShutdownDeferredRunning",
                            "RequestShutdownDeferredCompleting",
                            "RequestShutdownAlreadyShuttingDown",
                        ])
                        .effects(&["TurnAdmissionProjected", "TurnInterruptRequested"]),
                ),
                scenario(
                    "turn_admission_shutdown_drain_and_teardown",
                    "RequestShutdownImmediateIdle and RequestShutdownImmediateAdmitted establish the generated PendingAdmissionDrainRequested obligation immediately; RequestShutdownDeferredRunning and RequestShutdownDeferredCompleting record shutdown_pending so FinalizeTurnToShutdown establishes that obligation after the active turn resolves; RequestShutdownAlreadyShuttingDown preserves rather than remints it; ResolvePendingAdmissionDrained closes it only in ShuttingDown, and AuthorizeSessionTeardown emits SessionTeardownAuthorized exactly once after the shell has drained queued admission work, so every normal session-task exit consumes singular generated teardown authority",
                    CoverageClaims::none()
                        .transitions(&[
                            "FinalizeTurnToShutdown",
                            "RequestShutdownImmediateIdle",
                            "RequestShutdownImmediateAdmitted",
                            "RequestShutdownDeferredRunning",
                            "RequestShutdownDeferredCompleting",
                            "RequestShutdownAlreadyShuttingDown",
                            "ResolvePendingAdmissionDrained",
                            "AuthorizeSessionTeardown",
                        ])
                        .effects(&[
                            "PendingAdmissionDrainRequested",
                            "SessionTeardownAuthorized",
                        ])
                        .invariants(&[
                            "drain_obligation_only_while_shutting_down",
                            "teardown_authorization_only_after_drain",
                        ]),
                ),
                scenario(
                    "turn_admission_dispatch_and_boundary_cancel",
                    "AuthorizeStartTurnDispatchAdmitted, AuthorizeStartTurnDispatchShuttingDown, AuthorizeCancelAfterBoundaryAdmitted, and AuthorizeCancelAfterBoundaryRunning resolve start-turn dispatch authorization and boundary-cancel legality from the admission phase under StartTurnDispatchResolved and CancelAfterBoundaryAuthorized",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveTurn",
                            "AuthorizeCancelAfterBoundaryAdmitted",
                            "AuthorizeStartTurnDispatchAdmitted",
                            "AuthorizeStartTurnDispatchShuttingDown",
                            "AuthorizeCancelAfterBoundaryRunning",
                        ])
                        .effects(&["StartTurnDispatchResolved", "CancelAfterBoundaryAuthorized"]),
                ),
                scenario(
                    "turn_admission_start_turn_disposition",
                    "ResolveDispositionContentTurn, ResolveDispositionResumePendingWithBoundary, ResolveDispositionResumePendingWithoutBoundary, ResolveDispositionDirectPrompt, ResolveDispositionDirectPending, ResolveDispositionDirectNoPending, ResolveDispositionResumeRun, and ResolveLastStartTurnPublicTerminalNoPending resolve the start-turn disposition from the execution kind, prompt content observation, and the SessionDocumentMachine-emitted PendingContinuationDisposition under StartTurnDispositionResolved and StartTurnPublicTerminalResolved (a resumed run resolves from its execution kind alone: its boundary is the session run cursor); the shell mirrors the disposition and never decides",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveTurn",
                            "ResolveDispositionContentTurn",
                            "ResolveDispositionResumePendingWithBoundary",
                            "ResolveDispositionResumePendingWithoutBoundary",
                            "ResolveDispositionDirectPrompt",
                            "ResolveDispositionDirectPending",
                            "ResolveDispositionDirectNoPending",
                            "ResolveDispositionResumeRun",
                        ])
                        .effects(&[
                            "StartTurnDispositionResolved",
                            "StartTurnPublicTerminalResolved",
                        ]),
                ),
                scenario(
                    "turn_admission_runtime_keep_alive",
                    "ResolveRuntimeKeepAliveEnable and ResolveRuntimeKeepAlivePreserve resolve runtime keep-alive persistence from the typed keep-alive-policy-present observation under RuntimeKeepAliveResolved",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveTurn",
                            "ResolveRuntimeKeepAliveEnable",
                            "ResolveRuntimeKeepAlivePreserve",
                        ])
                        .effects(&["RuntimeKeepAliveResolved"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_workgraph_lifecycle_machine(),
            &[machine_anchor(
                "workgraph_lifecycle",
                "WorkGraphLifecycleMachine",
                "crates/meerkat-workgraph/src/machine.rs",
                "WorkGraphMachine domain-facing lifecycle transition seam over CreateDefaultOrOpen, CreateRequestedBlocked, CreateOpen, CreateBlocked, CreateOpenRejectedUnpairedAdmission, CreateBlockedRejectedUnpairedAdmission, UpdateOpen, UpdateInProgress, UpdateBlocked, ClaimOpen, ClaimExpiredInProgress, ReleaseInProgress, BlockOpen, BlockInProgress, BlockBlocked, RefreshEligibilityOpen, RefreshEligibilityInProgress, RefreshEligibilityBlocked, ClassifyBlockerSatisfiedCompleted, ClassifyBlockerUnsatisfiedAbsent, ClassifyBlockerUnsatisfiedOpen, ClassifyBlockerUnsatisfiedInProgress, ClassifyBlockerUnsatisfiedBlocked, ClassifyBlockerUnsatisfiedCancelled, ClassifyBlockerUnsatisfiedFailed, ClassifyTerminalityAbsent, ClassifyTerminalityOpen, ClassifyTerminalityInProgress, ClassifyTerminalityBlocked, ClassifyTerminalityCompleted, ClassifyTerminalityCancelled, ClassifyTerminalityFailed, ValidateLink, CloseOpenDefaultOrCompleted, CloseInProgressDefaultOrCompleted, CloseBlockedDefaultOrCompleted, CloseOpenRequestedCancelled, CloseInProgressRequestedCancelled, CloseBlockedRequestedCancelled, CloseOpenRequestedFailed, CloseInProgressRequestedFailed, CloseBlockedRequestedFailed, CloseOpenCompleted, CloseInProgressCompleted, CloseBlockedCompleted, CloseOpenCancelled, CloseInProgressCancelled, CloseBlockedCancelled, CloseOpenFailed, CloseInProgressFailed, CloseBlockedFailed, AddEvidenceOpen, AddEvidenceInProgress, AddEvidenceBlocked, AddEvidenceCompleted, AddEvidenceCancelled, AddEvidenceFailed, ClassifyCreateStatusAdmissionOpen, ClassifyCreateStatusAdmissionBlocked, ClassifyCreateStatusAdmissionDeniedAbsent, ClassifyCreateStatusAdmissionDeniedInProgress, ClassifyCreateStatusAdmissionDeniedCompleted, ClassifyCreateStatusAdmissionDeniedCancelled, ClassifyCreateStatusAdmissionDeniedFailed, ClassifyPublicConfirmationAdmissionSelfAttest, ClassifyPublicConfirmationAdmissionHostConfirmed, ClassifyPublicConfirmationAdmissionPrincipalConfirmed, ClassifyPublicConfirmationAdmissionSupervisor, ClassifyPublicConfirmationAdmissionReviewerQuorum, ClassifyCompletionPolicyMutationAdmissionUnchanged, ClassifyCompletionPolicyMutationAdmissionChanged; effects Created, UnpairedAdmissionIdentityRejected, Updated, Claimed, Released, Blocked, BlockerSatisfied, BlockerUnsatisfied, LifecycleTerminal, LifecycleNonTerminal, LinkValidated, Closed, EvidenceAdded, CreateStatusAdmissionClassified, PublicConfirmationAdmissionClassified, CompletionPolicyMutationAdmissionClassified; invariants absent_has_zero_revision, live_has_positive_revision, terminal_has_terminal_time, claim_only_in_progress, blocked_has_no_claim, terminal_has_no_claim; revision, leases, due eligibility, unresolved blockers, blocker satisfaction, public status defaults, terminality classification, create status admission, public confirmation admission, completion policy mutation admission, and topology legality",
                CoverageClaims::none()
                    .transitions(&[
                        "CreateOpen",
                        "CreateBlocked",
                        "CreateOpenRejectedUnpairedAdmission",
                        "CreateBlockedRejectedUnpairedAdmission",
                        "UpdateOpen",
                        "UpdateInProgress",
                        "UpdateBlocked",
                        "ClaimOpen",
                        "ClaimExpiredInProgress",
                        "ReleaseInProgress",
                        "BlockOpen",
                        "BlockInProgress",
                        "BlockBlocked",
                        "RefreshEligibilityOpen",
                        "RefreshEligibilityInProgress",
                        "RefreshEligibilityBlocked",
                        "ValidateLink",
                        "CloseOpenCompleted",
                        "CloseInProgressCompleted",
                        "CloseBlockedCompleted",
                        "CloseOpenCancelled",
                        "CloseInProgressCancelled",
                        "CloseBlockedCancelled",
                        "CloseOpenFailed",
                        "CloseInProgressFailed",
                        "CloseBlockedFailed",
                        "AddEvidenceOpen",
                        "AddEvidenceInProgress",
                        "AddEvidenceBlocked",
                        "AddEvidenceCompleted",
                        "AddEvidenceCancelled",
                        "AddEvidenceFailed",
                        "ClassifyTerminalityTerminalCompleted",
                        "ClassifyTerminalityTerminalCancelled",
                        "ClassifyTerminalityTerminalFailed",
                        "ClassifyTerminalityLiveAbsent",
                        "ClassifyTerminalityLiveOpen",
                        "ClassifyTerminalityLiveInProgress",
                        "ClassifyTerminalityLiveBlocked",
                        "ClassifyBlockerSatisfactionAbsent",
                        "ClassifyBlockerSatisfactionOpen",
                        "ClassifyBlockerSatisfactionInProgress",
                        "ClassifyBlockerSatisfactionBlocked",
                        "ClassifyBlockerSatisfactionCompleted",
                        "ClassifyBlockerSatisfactionCancelled",
                        "ClassifyBlockerSatisfactionFailed",
                        "ClassifyCreateStatusAdmissionOpenAbsent",
                        "ClassifyCreateStatusAdmissionOpenOpen",
                        "ClassifyCreateStatusAdmissionOpenInProgress",
                        "ClassifyCreateStatusAdmissionOpenBlocked",
                        "ClassifyCreateStatusAdmissionOpenCompleted",
                        "ClassifyCreateStatusAdmissionOpenCancelled",
                        "ClassifyCreateStatusAdmissionOpenFailed",
                        "ClassifyCreateStatusAdmissionBlockedAbsent",
                        "ClassifyCreateStatusAdmissionBlockedOpen",
                        "ClassifyCreateStatusAdmissionBlockedInProgress",
                        "ClassifyCreateStatusAdmissionBlockedBlocked",
                        "ClassifyCreateStatusAdmissionBlockedCompleted",
                        "ClassifyCreateStatusAdmissionBlockedCancelled",
                        "ClassifyCreateStatusAdmissionBlockedFailed",
                        "ClassifyCreateStatusAdmissionDeniedAbsentAbsent",
                        "ClassifyCreateStatusAdmissionDeniedAbsentOpen",
                        "ClassifyCreateStatusAdmissionDeniedAbsentInProgress",
                        "ClassifyCreateStatusAdmissionDeniedAbsentBlocked",
                        "ClassifyCreateStatusAdmissionDeniedAbsentCompleted",
                        "ClassifyCreateStatusAdmissionDeniedAbsentCancelled",
                        "ClassifyCreateStatusAdmissionDeniedAbsentFailed",
                        "ClassifyCreateStatusAdmissionDeniedInProgressAbsent",
                        "ClassifyCreateStatusAdmissionDeniedInProgressOpen",
                        "ClassifyCreateStatusAdmissionDeniedInProgressInProgress",
                        "ClassifyCreateStatusAdmissionDeniedInProgressBlocked",
                        "ClassifyCreateStatusAdmissionDeniedInProgressCompleted",
                        "ClassifyCreateStatusAdmissionDeniedInProgressCancelled",
                        "ClassifyCreateStatusAdmissionDeniedInProgressFailed",
                        "ClassifyCreateStatusAdmissionDeniedCompletedAbsent",
                        "ClassifyCreateStatusAdmissionDeniedCompletedOpen",
                        "ClassifyCreateStatusAdmissionDeniedCompletedInProgress",
                        "ClassifyCreateStatusAdmissionDeniedCompletedBlocked",
                        "ClassifyCreateStatusAdmissionDeniedCompletedCompleted",
                        "ClassifyCreateStatusAdmissionDeniedCompletedCancelled",
                        "ClassifyCreateStatusAdmissionDeniedCompletedFailed",
                        "ClassifyCreateStatusAdmissionDeniedCancelledAbsent",
                        "ClassifyCreateStatusAdmissionDeniedCancelledOpen",
                        "ClassifyCreateStatusAdmissionDeniedCancelledInProgress",
                        "ClassifyCreateStatusAdmissionDeniedCancelledBlocked",
                        "ClassifyCreateStatusAdmissionDeniedCancelledCompleted",
                        "ClassifyCreateStatusAdmissionDeniedCancelledCancelled",
                        "ClassifyCreateStatusAdmissionDeniedCancelledFailed",
                        "ClassifyCreateStatusAdmissionDeniedFailedAbsent",
                        "ClassifyCreateStatusAdmissionDeniedFailedOpen",
                        "ClassifyCreateStatusAdmissionDeniedFailedInProgress",
                        "ClassifyCreateStatusAdmissionDeniedFailedBlocked",
                        "ClassifyCreateStatusAdmissionDeniedFailedCompleted",
                        "ClassifyCreateStatusAdmissionDeniedFailedCancelled",
                        "ClassifyCreateStatusAdmissionDeniedFailedFailed",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled",
                        "ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled",
                        "ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled",
                        "ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorOpen",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled",
                        "ClassifyCreateCompletionPolicyAdmissionSupervisorFailed",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled",
                        "ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed",
                        "ClassifyCloseStatusAdmissionCompletedAbsent",
                        "ClassifyCloseStatusAdmissionCompletedOpen",
                        "ClassifyCloseStatusAdmissionCompletedInProgress",
                        "ClassifyCloseStatusAdmissionCompletedBlocked",
                        "ClassifyCloseStatusAdmissionCompletedCompleted",
                        "ClassifyCloseStatusAdmissionCompletedCancelled",
                        "ClassifyCloseStatusAdmissionCompletedFailed",
                        "ClassifyCloseStatusAdmissionCancelledAbsent",
                        "ClassifyCloseStatusAdmissionCancelledOpen",
                        "ClassifyCloseStatusAdmissionCancelledInProgress",
                        "ClassifyCloseStatusAdmissionCancelledBlocked",
                        "ClassifyCloseStatusAdmissionCancelledCompleted",
                        "ClassifyCloseStatusAdmissionCancelledCancelled",
                        "ClassifyCloseStatusAdmissionCancelledFailed",
                        "ClassifyCloseStatusAdmissionFailedAbsent",
                        "ClassifyCloseStatusAdmissionFailedOpen",
                        "ClassifyCloseStatusAdmissionFailedInProgress",
                        "ClassifyCloseStatusAdmissionFailedBlocked",
                        "ClassifyCloseStatusAdmissionFailedCompleted",
                        "ClassifyCloseStatusAdmissionFailedCancelled",
                        "ClassifyCloseStatusAdmissionFailedFailed",
                        "ClassifyCloseStatusAdmissionDeniedAbsentAbsent",
                        "ClassifyCloseStatusAdmissionDeniedAbsentOpen",
                        "ClassifyCloseStatusAdmissionDeniedAbsentInProgress",
                        "ClassifyCloseStatusAdmissionDeniedAbsentBlocked",
                        "ClassifyCloseStatusAdmissionDeniedAbsentCompleted",
                        "ClassifyCloseStatusAdmissionDeniedAbsentCancelled",
                        "ClassifyCloseStatusAdmissionDeniedAbsentFailed",
                        "ClassifyCloseStatusAdmissionDeniedOpenAbsent",
                        "ClassifyCloseStatusAdmissionDeniedOpenOpen",
                        "ClassifyCloseStatusAdmissionDeniedOpenInProgress",
                        "ClassifyCloseStatusAdmissionDeniedOpenBlocked",
                        "ClassifyCloseStatusAdmissionDeniedOpenCompleted",
                        "ClassifyCloseStatusAdmissionDeniedOpenCancelled",
                        "ClassifyCloseStatusAdmissionDeniedOpenFailed",
                        "ClassifyCloseStatusAdmissionDeniedInProgressAbsent",
                        "ClassifyCloseStatusAdmissionDeniedInProgressOpen",
                        "ClassifyCloseStatusAdmissionDeniedInProgressInProgress",
                        "ClassifyCloseStatusAdmissionDeniedInProgressBlocked",
                        "ClassifyCloseStatusAdmissionDeniedInProgressCompleted",
                        "ClassifyCloseStatusAdmissionDeniedInProgressCancelled",
                        "ClassifyCloseStatusAdmissionDeniedInProgressFailed",
                        "ClassifyCloseStatusAdmissionDeniedBlockedAbsent",
                        "ClassifyCloseStatusAdmissionDeniedBlockedOpen",
                        "ClassifyCloseStatusAdmissionDeniedBlockedInProgress",
                        "ClassifyCloseStatusAdmissionDeniedBlockedBlocked",
                        "ClassifyCloseStatusAdmissionDeniedBlockedCompleted",
                        "ClassifyCloseStatusAdmissionDeniedBlockedCancelled",
                        "ClassifyCloseStatusAdmissionDeniedBlockedFailed",
                        "ClassifyPublicConfirmationAdmissionSelfAttestAbsent",
                        "ClassifyPublicConfirmationAdmissionSelfAttestOpen",
                        "ClassifyPublicConfirmationAdmissionSelfAttestInProgress",
                        "ClassifyPublicConfirmationAdmissionSelfAttestBlocked",
                        "ClassifyPublicConfirmationAdmissionSelfAttestCompleted",
                        "ClassifyPublicConfirmationAdmissionSelfAttestCancelled",
                        "ClassifyPublicConfirmationAdmissionSelfAttestFailed",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedAbsent",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedOpen",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedInProgress",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedBlocked",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedCompleted",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedCancelled",
                        "ClassifyPublicConfirmationAdmissionHostConfirmedFailed",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled",
                        "ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed",
                        "ClassifyPublicConfirmationAdmissionSupervisorAbsent",
                        "ClassifyPublicConfirmationAdmissionSupervisorOpen",
                        "ClassifyPublicConfirmationAdmissionSupervisorInProgress",
                        "ClassifyPublicConfirmationAdmissionSupervisorBlocked",
                        "ClassifyPublicConfirmationAdmissionSupervisorCompleted",
                        "ClassifyPublicConfirmationAdmissionSupervisorCancelled",
                        "ClassifyPublicConfirmationAdmissionSupervisorFailed",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumOpen",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled",
                        "ClassifyPublicConfirmationAdmissionReviewerQuorumFailed",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedOpen",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled",
                        "ClassifyCompletionPolicyMutationAdmissionUnchangedFailed",
                        "ClassifyCompletionPolicyMutationAdmissionChangedAbsent",
                        "ClassifyCompletionPolicyMutationAdmissionChangedOpen",
                        "ClassifyCompletionPolicyMutationAdmissionChangedInProgress",
                        "ClassifyCompletionPolicyMutationAdmissionChangedBlocked",
                        "ClassifyCompletionPolicyMutationAdmissionChangedCompleted",
                        "ClassifyCompletionPolicyMutationAdmissionChangedCancelled",
                        "ClassifyCompletionPolicyMutationAdmissionChangedFailed",
                    ])
                    .effects(&[
                        "Created",
                        "UnpairedAdmissionIdentityRejected",
                        "Updated",
                        "Claimed",
                        "Released",
                        "Blocked",
                        "LinkValidated",
                        "Closed",
                        "EvidenceAdded",
                        "BlockerSatisfactionClassified",
                        "CreateStatusAdmissionClassified",
                        "CreateCompletionPolicyAdmissionClassified",
                        "CloseStatusAdmissionClassified",
                        "PublicConfirmationAdmissionClassified",
                        "CompletionPolicyMutationAdmissionClassified",
                        "ConfirmationAdmissionClassified",
                    ])
                    .invariants(&[
                        "absent_has_zero_revision",
                        "live_has_positive_revision",
                        "terminal_has_terminal_time",
                        "claim_only_in_progress",
                        "blocked_has_no_claim",
                        "terminal_has_no_claim",
                    ]),
            )],
            &[
                scenario(
                    "workgraph_create_update_ready_claim",
                    "CreateDefaultOrOpen, CreateRequestedBlocked, CreateOpen, CreateBlocked, a half-present admission identity refused (CreateOpenRejectedUnpairedAdmission, CreateBlockedRejectedUnpairedAdmission, UnpairedAdmissionIdentityRejected), UpdateOpen, UpdateInProgress, UpdateBlocked, RefreshEligibilityOpen, RefreshEligibilityInProgress, RefreshEligibilityBlocked, Created, Updated, ClaimOpen, ClaimExpiredInProgress, Claimed, due eligibility, blocker satisfaction, public create status defaulting, create status admission classifies open and blocked as admissible creation states and denies the rest, and CAS revision",
                    CoverageClaims::none()
                        .transitions(&[
                            "CreateOpen",
                            "CreateBlocked",
                            "CreateOpenRejectedUnpairedAdmission",
                            "CreateBlockedRejectedUnpairedAdmission",
                            "UpdateOpen",
                            "UpdateInProgress",
                            "UpdateBlocked",
                            "ClaimOpen",
                            "ClaimExpiredInProgress",
                            "BlockOpen",
                            "BlockInProgress",
                            "BlockBlocked",
                            "RefreshEligibilityOpen",
                            "RefreshEligibilityInProgress",
                            "RefreshEligibilityBlocked",
                        ])
                        .effects(&[
                            "Created",
                            "UnpairedAdmissionIdentityRejected",
                            "Updated",
                            "Claimed",
                            "Blocked",
                        ]),
                ),
                scenario(
                    "workgraph_claim_release_recovery",
                    "only one active claim exists, ReleaseInProgress, Released, expired leases become recoverable through machine-approved claim, claim_only_in_progress, blocked_has_no_claim, and terminal_has_no_claim",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClaimExpiredInProgress",
                            "ReleaseInProgress",
                            "BlockInProgress",
                            "BlockBlocked",
                        ])
                        .effects(&["Released", "Blocked"])
                        .invariants(&[
                            "claim_only_in_progress",
                            "blocked_has_no_claim",
                            "terminal_has_no_claim",
                        ]),
                ),
                scenario(
                    "workgraph_block_close_evidence",
                    "BlockOpen, BlockInProgress, BlockBlocked, Blocked, CloseOpenDefaultOrCompleted, CloseInProgressDefaultOrCompleted, CloseBlockedDefaultOrCompleted, CloseOpenRequestedCancelled, CloseInProgressRequestedCancelled, CloseBlockedRequestedCancelled, CloseOpenRequestedFailed, CloseInProgressRequestedFailed, CloseBlockedRequestedFailed, CloseOpenCompleted, CloseInProgressCompleted, CloseBlockedCompleted, CloseOpenCancelled, CloseInProgressCancelled, CloseBlockedCancelled, CloseOpenFailed, CloseInProgressFailed, CloseBlockedFailed, Closed, AddEvidenceOpen, AddEvidenceInProgress, AddEvidenceBlocked, AddEvidenceCompleted, AddEvidenceCancelled, AddEvidenceFailed, EvidenceAdded, public close status defaulting, public confirmation admission admits only a self-attested completion policy and denies every other policy as requiring trusted host, absent_has_zero_revision, live_has_positive_revision, and terminal_has_terminal_time",
                    CoverageClaims::none()
                        .transitions(&[
                            "BlockOpen",
                            "BlockInProgress",
                            "BlockBlocked",
                            "CloseOpenCompleted",
                            "CloseInProgressCompleted",
                            "CloseBlockedCompleted",
                            "CloseOpenCancelled",
                            "CloseInProgressCancelled",
                            "CloseBlockedCancelled",
                            "CloseOpenFailed",
                            "CloseInProgressFailed",
                            "CloseBlockedFailed",
                            "AddEvidenceOpen",
                            "AddEvidenceInProgress",
                            "AddEvidenceBlocked",
                            "AddEvidenceCompleted",
                            "AddEvidenceCancelled",
                            "AddEvidenceFailed",
                        ])
                        .effects(&["Blocked", "Closed", "EvidenceAdded"])
                        .invariants(&[
                            "absent_has_zero_revision",
                            "live_has_positive_revision",
                            "terminal_has_terminal_time",
                        ]),
                ),
                scenario(
                    "workgraph_topology_legality",
                    "ClassifyBlockerSatisfiedCompleted, ClassifyBlockerUnsatisfiedAbsent, ClassifyBlockerUnsatisfiedOpen, ClassifyBlockerUnsatisfiedInProgress, ClassifyBlockerUnsatisfiedBlocked, ClassifyBlockerUnsatisfiedCancelled, ClassifyBlockerUnsatisfiedFailed, ClassifyTerminalityAbsent, ClassifyTerminalityOpen, ClassifyTerminalityInProgress, ClassifyTerminalityBlocked, ClassifyTerminalityCompleted, ClassifyTerminalityCancelled, ClassifyTerminalityFailed, BlockerSatisfied, BlockerUnsatisfied, LifecycleTerminal, LifecycleNonTerminal, ValidateLink, and LinkValidated reject missing endpoints, self edges, duplicate edges, dependency cycles, and unsatisfied blockers without adding a separate topology machine",
                    CoverageClaims::none()
                        .transitions(&[
                            "BlockOpen",
                            "BlockInProgress",
                            "BlockBlocked",
                            "ValidateLink",
                            "ClassifyTerminalityTerminalCompleted",
                            "ClassifyTerminalityTerminalCancelled",
                            "ClassifyTerminalityTerminalFailed",
                        ])
                        .effects(&["Blocked", "LinkValidated"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_work_item_admission_machine(),
            &[machine_anchor(
                "work_item_admission",
                "WorkItemAdmissionMachine",
                "crates/meerkat-workgraph/src/machine.rs",
                "WorkItemAdmissionMachine owner of a work item's exact keyed admission identity: BindKeyed and BindUnkeyed record (or decline) the identity delivered by the lifecycle Created route, and ClassifyAdmissionReplayExact, ClassifyAdmissionReplayConflict and ClassifyAdmissionReplayKeyMismatch decide, over the recovered identity, whether a keyed create that found an existing item is an exact replay, a typed conflict, or a store-index mismatch; effects Bound, AdmissionReplayClassified; invariants admitted_has_identity, non_admitted_has_no_identity",
                CoverageClaims::none()
                    .transitions(&[
                        "BindKeyed",
                        "BindUnkeyed",
                        "ClassifyAdmissionReplayExactUnkeyed",
                        "ClassifyAdmissionReplayExactAdmitted",
                        "ClassifyAdmissionReplayConflictUnkeyed",
                        "ClassifyAdmissionReplayConflictAdmitted",
                        "ClassifyAdmissionReplayKeyMismatchAbsent",
                        "ClassifyAdmissionReplayKeyMismatchUnkeyed",
                        "ClassifyAdmissionReplayKeyMismatchAdmitted",
                    ])
                    .effects(&["Bound", "AdmissionReplayClassified"])
                    .invariants(&["admitted_has_identity", "non_admitted_has_no_identity"]),
            )],
            &[scenario(
                "work_item_admission_replay",
                "a keyed create binds its identity once; an exact replay under the same key and digest is Replayed, the same key with another digest is Conflict, and another key (or an unkeyed or never-bound item) is KeyMismatch, in every phase",
                CoverageClaims::none()
                    .transitions(&[
                        "BindKeyed",
                        "BindUnkeyed",
                        "ClassifyAdmissionReplayExactUnkeyed",
                        "ClassifyAdmissionReplayExactAdmitted",
                        "ClassifyAdmissionReplayConflictUnkeyed",
                        "ClassifyAdmissionReplayConflictAdmitted",
                        "ClassifyAdmissionReplayKeyMismatchAbsent",
                        "ClassifyAdmissionReplayKeyMismatchUnkeyed",
                        "ClassifyAdmissionReplayKeyMismatchAdmitted",
                    ])
                    .effects(&["Bound", "AdmissionReplayClassified"])
                    .invariants(&["admitted_has_identity", "non_admitted_has_no_identity"]),
            )],
        ),
        machine_manifest_from_schema(
            &dsl_work_attention_lifecycle_machine(),
            &[
                machine_anchor(
                    "work_attention_lifecycle",
                    "WorkAttentionLifecycleMachine",
                    "crates/meerkat-workgraph/src/machine.rs",
                    "WorkAttentionMachine domain-facing lifecycle transition seam over Pause, Resume, Stop, and Supersede; effects AttentionPaused, AttentionResumed, AttentionStopped, AttentionSuperseded; invariants live_has_no_terminal_time, paused_has_pause_state, superseded_records_successor; Paused may have no deadline; revision, timed pause eligibility, stopped state, and supersession target ownership",
                    CoverageClaims::none()
                        .transitions(&[
                            "PauseActive",
                            "PausePaused",
                            "ResumePaused",
                            "SupersedeActive",
                            "SupersedePaused",
                            "StopActive",
                            "StopPaused",
                        ])
                        .effects(&[
                            "AttentionPaused",
                            "AttentionResumed",
                            "AttentionSuperseded",
                            "AttentionStopped",
                        ])
                        .invariants(&["paused_has_pause_state"]),
                ),
                machine_anchor(
                    "work_attention_weighing",
                    "WorkAttentionLifecycleMachine",
                    "crates/meerkat-workgraph/src/store/attention_weighing.rs",
                    "crate-private seam that hands the machine a binding's weighing record, the item's revision, the store's claim observation and the ledger's evidence, and mirrors the first record written with the binding, the verdict, the unweighed mark, the claim binding, the committed turn start and the turn completion; the memory store and the ledger of the durable store, with no caller yet",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClassifyWeighingOptedOut",
                            "ClassifyWeighingContinuityNotCarried",
                            "ClassifyWeighingNoRecord",
                            "ClassifyWeighingUntrusted",
                            "ClassifyWeighingUnresolved",
                            "ClassifyWeighingClaimLost",
                            "ClassifyWeighingClaimChanged",
                            "ClassifyWeighingNeverWeighed",
                            "ClassifyWeighingStartedBehind",
                            "ClassifyWeighingStartedCurrent",
                            "ClassifyWeighingBehind",
                            "ClassifyWeighingCurrent",
                            "ClassifyWeighingNotActivePaused",
                            "ClassifyWeighingNotActiveSuperseded",
                            "ClassifyWeighingNotActiveStopped",
                            "InitializeWeighingAtCreation",
                            "InitializeWeighingUnresolved",
                            "InitializeWeighingOwed",
                            "InitializeWeighingUnresolvedOverOwedWork",
                            "MarkUnweighedClaimed",
                            "MarkUnweighedUnclaimed",
                            "BindClaimActive",
                            "TurnStartFirst",
                            "TurnCompletedActive",
                            "TurnCompletedPaused",
                            "TurnCompletedSuperseded",
                            "TurnCompletedStopped",
                            "WithdrawTurnStartActive",
                            "WithdrawTurnStartPaused",
                            "WithdrawTurnStartSuperseded",
                            "WithdrawTurnStartStopped",
                            "InitializeWeighingUnresolvedNotActivePaused",
                            "InitializeWeighingUnresolvedNotActiveSuperseded",
                            "InitializeWeighingUnresolvedNotActiveStopped",
                            "ReconcileWeighingActive",
                            "ReconcileWeighingPaused",
                            "ReconcileWeighingSuperseded",
                            "ReconcileWeighingStopped",
                            "ObserveContinuityCarriedActive",
                            "ObserveContinuityCarriedPaused",
                            "ObserveContinuityCarriedSuperseded",
                            "ObserveContinuityCarriedStopped",
                            "ObserveContinuityNotCarriedActive",
                            "ObserveContinuityNotCarriedPaused",
                            "ObserveContinuityNotCarriedSuperseded",
                            "ObserveContinuityNotCarriedStopped",
                            "ClassifyAttemptOptedOut",
                            "ClassifyAttemptContinuityNotCarried",
                            "ClassifyAttemptUntrusted",
                            "ClassifyAttemptNotTheStandingStart",
                            "ClassifyAttemptClaimLost",
                            "ClassifyAttemptAnotherTarget",
                            "ClassifyAttemptDoNotResubmit",
                            "ClassifyAttemptHandOverAgain",
                            "ClassifyAttemptNotActivePaused",
                            "ClassifyAttemptNotActiveSuperseded",
                            "ClassifyAttemptNotActiveStopped",
                            "WeighPursuerWriteBaselinedActive",
                            "WeighPursuerWriteBaselinedPaused",
                            "WeighPursuerWriteWeighedActive",
                            "WeighPursuerWriteWeighedPaused",
                            "TurnEndedIncomplete",
                            "TurnEndedNeverStaged",
                            "MarkAnothersWriteWhileStarted",
                            "MarkAnothersWriteAfterIncompleteEnd",
                            "ClassifyWeighingEndedIncomplete",
                            "ClassifyWeighingOwedAfterIncompleteEnd",
                            "TurnStartAfterIncompleteEnd",
                            "ClassifyAttemptEndedIncomplete",
                            "ReconcileAcknowledgingIncompleteEndActive",
                            "ReconcileAcknowledgingIncompleteEndPaused",
                            "ReconcileAcknowledgingIncompleteEndSuperseded",
                            "ReconcileAcknowledgingIncompleteEndStopped",
                            "AcknowledgeIncompleteEndActive",
                            "AcknowledgeIncompleteEndPaused",
                            "AcknowledgeIncompleteEndSuperseded",
                            "AcknowledgeIncompleteEndStopped",
                            "TurnCompletedKeepingAnothersMarkActive",
                            "TurnCompletedKeepingAnothersMarkPaused",
                            "TurnCompletedKeepingAnothersMarkSuperseded",
                            "TurnCompletedKeepingAnothersMarkStopped",
                            "MarkAnothersWriteWhileTheMarkerStands",
                            "ClassifyWeighingClosedWhileTheMarkerStands",
                            "ClassifyWeighingOwedWhileTheMarkerStands",
                            "TurnStartWhileTheMarkerStands",
                            "WithdrawTurnStartRestoringTheMark",
                            "WithdrawTurnStartUnderTheMarker",
                            "WithdrawTurnStartUnderTheMarkerNotActivePaused",
                            "WithdrawTurnStartUnderTheMarkerNotActiveSuperseded",
                            "WithdrawTurnStartUnderTheMarkerNotActiveStopped",
                            "TurnEndedNeverStagedRestoringTheMark",
                            "TurnEndedNeverStagedUnderTheMarker",
                            "TurnEndedIncompleteOverItsOwnMark",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkActive",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkPaused",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkStopped",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartActive",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartPaused",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartStopped",
                            "WeighPursuerWriteStartedActive",
                            "WeighPursuerWriteStartedPaused",
                            "TurnCompletedOverItsOwnWritesActive",
                            "TurnCompletedOverItsOwnWritesPaused",
                            "TurnCompletedOverItsOwnWritesSuperseded",
                            "TurnCompletedOverItsOwnWritesStopped",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped",
                            "MarkAnothersWriteWhileStartedPaused",
                            "MarkAnothersWriteAfterIncompleteEndPaused",
                            "MarkAnothersWriteWhileTheMarkerStandsPaused",
                        ])
                        .effects(&[
                            "AttentionWeighingClassified",
                            "AttentionWeighingRecorded",
                            "AttentionClaimBound",
                            "AttentionWeighingReconciled",
                            "AttentionAttemptClassified",
                            "AttentionContinuityObserved",
                            "AttentionAnothersWriteMarked",
                            "AttentionIncompleteEndAcknowledged",
                            "AttentionIncompleteEndAcknowledgmentDeferred",
                        ])
                        .invariants(&[
                            "unrecorded_carries_no_revision",
                            "unrecorded_is_unbound",
                            "no_start_counted_means_no_start_claim",
                            "incomplete_end_names_a_counted_start",
                            "ended_incomplete_carries_its_marker",
                            "anothers_write_is_marked_only_past_a_start",
                            "only_a_start_under_the_marker_remembers_what_it_was_made_over",
                            "a_start_under_the_marker_remembers_what_it_was_made_over",
                        ]),
                ),
            ],
            &[
                scenario(
                    "work_attention_pause_resume_stop",
                    "PauseActive, PausePaused, ResumePaused, SupersedeActive, SupersedePaused, StopActive, StopPaused, AttentionPaused, AttentionResumed, AttentionSuperseded, AttentionStopped, live_has_no_terminal_time, paused_has_pause_state, superseded_records_successor, timed pause eligibility, CAS revision, and terminal work item attention stop stay under WorkAttentionLifecycleMachine authority",
                    CoverageClaims::none()
                        .transitions(&[
                            "PauseActive",
                            "PausePaused",
                            "ResumePaused",
                            "SupersedeActive",
                            "SupersedePaused",
                            "StopActive",
                            "StopPaused",
                        ])
                        .effects(&[
                            "AttentionPaused",
                            "AttentionResumed",
                            "AttentionSuperseded",
                            "AttentionStopped",
                        ])
                        .invariants(&[
                            "live_has_no_terminal_time",
                            "paused_has_pause_state",
                            "superseded_records_successor",
                        ]),
                ),
                scenario(
                    "work_attention_turn_start_decision",
                    "whether an owed attention turn may start stays under WorkAttentionLifecycleMachine authority: a first record only from no record and only with its binding, exactly one weighing verdict per observation, nothing weighed on a record that is missing, untrusted or unresolved, a start only while the record's claim stands, once per offered count and only from Active, and a completion only of its own start at the revision that turn was started at",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClassifyWeighingOptedOut",
                            "ClassifyWeighingContinuityNotCarried",
                            "ClassifyWeighingNoRecord",
                            "ClassifyWeighingUntrusted",
                            "ClassifyWeighingUnresolved",
                            "ClassifyWeighingClaimLost",
                            "ClassifyWeighingClaimChanged",
                            "ClassifyWeighingNeverWeighed",
                            "ClassifyWeighingStartedBehind",
                            "ClassifyWeighingStartedCurrent",
                            "ClassifyWeighingBehind",
                            "ClassifyWeighingCurrent",
                            "ClassifyWeighingNotActivePaused",
                            "ClassifyWeighingNotActiveSuperseded",
                            "ClassifyWeighingNotActiveStopped",
                            "InitializeWeighingAtCreation",
                            "InitializeWeighingUnresolved",
                            "InitializeWeighingOwed",
                            "InitializeWeighingUnresolvedOverOwedWork",
                            "MarkUnweighedClaimed",
                            "MarkUnweighedUnclaimed",
                            "BindClaimActive",
                            "TurnStartFirst",
                            "TurnCompletedActive",
                            "TurnCompletedPaused",
                            "TurnCompletedSuperseded",
                            "TurnCompletedStopped",
                            "WithdrawTurnStartActive",
                            "WithdrawTurnStartPaused",
                            "WithdrawTurnStartSuperseded",
                            "WithdrawTurnStartStopped",
                            "InitializeWeighingUnresolvedNotActivePaused",
                            "InitializeWeighingUnresolvedNotActiveSuperseded",
                            "InitializeWeighingUnresolvedNotActiveStopped",
                            "ReconcileWeighingActive",
                            "ReconcileWeighingPaused",
                            "ReconcileWeighingSuperseded",
                            "ReconcileWeighingStopped",
                            "ObserveContinuityCarriedActive",
                            "ObserveContinuityCarriedPaused",
                            "ObserveContinuityCarriedSuperseded",
                            "ObserveContinuityCarriedStopped",
                            "ObserveContinuityNotCarriedActive",
                            "ObserveContinuityNotCarriedPaused",
                            "ObserveContinuityNotCarriedSuperseded",
                            "ObserveContinuityNotCarriedStopped",
                            "ClassifyAttemptOptedOut",
                            "ClassifyAttemptContinuityNotCarried",
                            "ClassifyAttemptUntrusted",
                            "ClassifyAttemptNotTheStandingStart",
                            "ClassifyAttemptClaimLost",
                            "ClassifyAttemptAnotherTarget",
                            "ClassifyAttemptDoNotResubmit",
                            "ClassifyAttemptHandOverAgain",
                            "ClassifyAttemptNotActivePaused",
                            "ClassifyAttemptNotActiveSuperseded",
                            "ClassifyAttemptNotActiveStopped",
                            "WeighPursuerWriteBaselinedActive",
                            "WeighPursuerWriteBaselinedPaused",
                            "WeighPursuerWriteWeighedActive",
                            "WeighPursuerWriteWeighedPaused",
                            "TurnEndedIncomplete",
                            "TurnEndedNeverStaged",
                            "MarkAnothersWriteWhileStarted",
                            "MarkAnothersWriteAfterIncompleteEnd",
                            "ClassifyWeighingEndedIncomplete",
                            "ClassifyWeighingOwedAfterIncompleteEnd",
                            "TurnStartAfterIncompleteEnd",
                            "ClassifyAttemptEndedIncomplete",
                            "ReconcileAcknowledgingIncompleteEndActive",
                            "ReconcileAcknowledgingIncompleteEndPaused",
                            "ReconcileAcknowledgingIncompleteEndSuperseded",
                            "ReconcileAcknowledgingIncompleteEndStopped",
                            "AcknowledgeIncompleteEndActive",
                            "AcknowledgeIncompleteEndPaused",
                            "AcknowledgeIncompleteEndSuperseded",
                            "AcknowledgeIncompleteEndStopped",
                            "TurnCompletedKeepingAnothersMarkActive",
                            "TurnCompletedKeepingAnothersMarkPaused",
                            "TurnCompletedKeepingAnothersMarkSuperseded",
                            "TurnCompletedKeepingAnothersMarkStopped",
                            "MarkAnothersWriteWhileTheMarkerStands",
                            "ClassifyWeighingClosedWhileTheMarkerStands",
                            "ClassifyWeighingOwedWhileTheMarkerStands",
                            "TurnStartWhileTheMarkerStands",
                            "WithdrawTurnStartRestoringTheMark",
                            "WithdrawTurnStartUnderTheMarker",
                            "WithdrawTurnStartUnderTheMarkerNotActivePaused",
                            "WithdrawTurnStartUnderTheMarkerNotActiveSuperseded",
                            "WithdrawTurnStartUnderTheMarkerNotActiveStopped",
                            "TurnEndedNeverStagedRestoringTheMark",
                            "TurnEndedNeverStagedUnderTheMarker",
                            "TurnEndedIncompleteOverItsOwnMark",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded",
                            "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkActive",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkPaused",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded",
                            "AcknowledgeIncompleteEndKeepingAnothersMarkStopped",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartActive",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartPaused",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded",
                            "AcknowledgeIncompleteEndAwaitsTheLaterStartStopped",
                            "WeighPursuerWriteStartedActive",
                            "WeighPursuerWriteStartedPaused",
                            "TurnCompletedOverItsOwnWritesActive",
                            "TurnCompletedOverItsOwnWritesPaused",
                            "TurnCompletedOverItsOwnWritesSuperseded",
                            "TurnCompletedOverItsOwnWritesStopped",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded",
                            "TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped",
                            "MarkAnothersWriteWhileStartedPaused",
                            "MarkAnothersWriteAfterIncompleteEndPaused",
                            "MarkAnothersWriteWhileTheMarkerStandsPaused",
                        ])
                        .effects(&[
                            "AttentionWeighingClassified",
                            "AttentionWeighingRecorded",
                            "AttentionClaimBound",
                            "AttentionWeighingReconciled",
                            "AttentionAttemptClassified",
                            "AttentionContinuityObserved",
                            "AttentionAnothersWriteMarked",
                            "AttentionIncompleteEndAcknowledged",
                            "AttentionIncompleteEndAcknowledgmentDeferred",
                        ])
                        .invariants(&[
                            "unrecorded_carries_no_revision",
                            "unrecorded_is_unbound",
                            "no_start_counted_means_no_start_claim",
                            "incomplete_end_names_a_counted_start",
                            "ended_incomplete_carries_its_marker",
                            "anothers_write_is_marked_only_past_a_start",
                            "only_a_start_under_the_marker_remembers_what_it_was_made_over",
                            "a_start_under_the_marker_remembers_what_it_was_made_over",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_work_execution_lifecycle_machine(),
            &[machine_anchor(
                "work_execution_lifecycle",
                "WorkExecutionLifecycleMachine",
                "crates/meerkat-workgraph/src/execution_machine.rs",
                "WorkExecutionMachine owns the durable bind, launch uncertainty, Flow observation, evidence projection, and WorkGraph closure handoff lifecycle",
                CoverageClaims::none()
                    .transitions(&[
                        "BindExecution",
                        "RecoverLaunchRequest",
                        "RecoverUncertainLaunch",
                        "RecoverRunning",
                        "RecoverEvidenceProjection",
                        "RecoverWorkClosure",
                        "RecoverFlowFailureEvidenceProjection",
                        "RecoverFlowCancellationEvidenceProjection",
                        "RecoverFlowFailure",
                        "RecoverFlowCancellation",
                        "RecoverEvidenceProjected",
                        "RecoverClosedWork",
                        "RecoverLaunchFailure",
                        "AcceptFlowLaunch",
                        "ObserveRunningFlow",
                        "ObserveCompletedFlow",
                        "ObserveFailedFlow",
                        "ObserveCanceledFlow",
                        "RecordUncertainLaunch",
                        "FailLaunch",
                        "CommitEvidenceProjection",
                        "CommitFlowFailureEvidenceProjection",
                        "CommitFlowCancellationEvidenceProjection",
                        "CommitWorkClosure",
                        "RecordWorkClosureRefusal",
                    ])
                    .effects(&[
                        "FlowLaunchRequested",
                        "FlowLaunchAccepted",
                        "FlowLaunchUncertain",
                        "EvidenceProjectionRequested",
                        "FlowFailureEvidenceProjectionRequested",
                        "FlowCancellationEvidenceProjectionRequested",
                        "WorkClosureRequested",
                        "FlowFailed",
                        "FlowCanceled",
                        "LaunchFailed",
                        "EvidenceProjected",
                        "WorkClosed",
                    ])
                    .invariants(&["identified_after_bind"]),
            )],
            &[scenario(
                "work_execution_recovery_and_completion",
                "A binding commits before launch, ambiguous launch remains fail-closed, Flow success requests idempotent evidence, and closure feedback records either WorkClosed or EvidenceProjected",
                CoverageClaims::none()
                    .transitions(&[
                        "BindExecution",
                        "RecordUncertainLaunch",
                        "ObserveCompletedFlow",
                        "CommitEvidenceProjection",
                        "CommitWorkClosure",
                        "RecordWorkClosureRefusal",
                    ])
                    .effects(&[
                        "FlowLaunchRequested",
                        "FlowLaunchUncertain",
                        "EvidenceProjectionRequested",
                        "WorkClosureRequested",
                        "EvidenceProjected",
                        "WorkClosed",
                    ]),
            )],
        ),
        machine_manifest_from_schema(
            &dsl_temporary_council_lifecycle_machine(),
            &[machine_anchor(
                "temporary_council_lifecycle",
                "TemporaryCouncilLifecycleMachine",
                "crates/meerkat-mob/src/machines/temporary_council_lifecycle.rs",
                "TemporaryCouncilLifecycleMachine owns one temporary-council record: request-identity binding, discussion/merge advance, immutable result sealing (executed or coordinator-interrupted), cleanup settlement versus retained debt, and the recovery-sweep verdict",
                CoverageClaims::none()
                    .transitions(&[
                        "ClaimGrantPreparing",
                        "ClaimRenewRunning",
                        "ClaimTakeoverRunning",
                        "ClaimBusyRunning",
                        "ClaimNotOpened",
                        "ClaimSettled",
                        "StartDiscussionFencedRunning",
                        "SealResultFencedMerging",
                        "RecordCleanupSettledFencedConcluded",
                        "OpenEmpty",
                        "OpenEmptyMalformed",
                        "OpenReplayPreparing",
                        "OpenConflictConcluded",
                        "StartDiscussionPreparing",
                        "StartDiscussionReplay",
                        "StartMergeRunning",
                        "StartMergePreparing",
                        "StartMergeReplay",
                        "SealResultMerging",
                        "SealResultReplayConcluded",
                        "SealResultConflictConcluded",
                        "SealInterruptedPreparing",
                        "SealInterruptedRunning",
                        "SealInterruptedMerging",
                        "SealInterruptedReplayConcluded",
                        "RecordCleanupSettledConcluded",
                        "RecordCleanupDebtConcluded",
                        "RecordCleanupDebtRetry",
                        "RecordCleanupSettledAfterDebt",
                        "RecordCleanupSettledReplay",
                        "RecordCleanupDebtAlreadySettled",
                        "ClassifyRecoveryPreparing",
                        "ClassifyRecoveryRunning",
                        "ClassifyRecoveryMerging",
                        "ClassifyRecoveryConcluded",
                        "ClassifyRecoveryCleanupDebt",
                        "ClassifyRecoverySettled",
                    ])
                    .effects(&[
                        "CouncilOpened",
                        "CouncilOpenReplayed",
                        "CouncilOpenRejected",
                        "DiscussionStarted",
                        "DiscussionStartReplayed",
                        "MergeStarted",
                        "MergeStartReplayed",
                        "AdvanceRejected",
                        "ResultSealed",
                        "ResultSealReplayed",
                        "ResultSealRejected",
                        "CleanupSettled",
                        "CleanupDebtRecorded",
                        "CleanupSettlementReplayed",
                        "CleanupRejected",
                        "RecoveryClassified",
                        "ClaimGranted",
                        "ClaimRenewed",
                        "ClaimDenied",
                        "CommandFenced",
                    ])
                    .invariants(&[
                        "claim_identity_and_epoch_agree",
                        "only_a_bound_record_is_claimable",
                        "empty_record_has_no_council_facts",
                        "opened_record_is_fingerprint_bound",
                        "sealed_phase_has_exit_class",
                        "unsealed_phase_has_no_exit_class",
                        "cleanup_attempts_require_a_sealed_result",
                        "debt_and_settlement_have_attempts",
                    ]),
            )],
            &[
                scenario(
                    "temporary_council_request_identity_binding",
                    "One council id binds exactly one canonical request fingerprint: the exact request replays, a materially different request is a typed conflict that never rebinds the identity, and an empty fingerprint is refused outright",
                    CoverageClaims::none()
                        .transitions(&[
                            "OpenEmpty",
                            "OpenEmptyMalformed",
                            "OpenReplayPreparing",
                            "OpenReplayRunning",
                            "OpenReplayConcluded",
                            "OpenReplaySettled",
                            "OpenConflictPreparing",
                            "OpenConflictConcluded",
                            "OpenConflictSettled",
                        ])
                        .effects(&[
                            "CouncilOpened",
                            "CouncilOpenReplayed",
                            "CouncilOpenRejected",
                        ])
                        .invariants(&[
                            "empty_record_has_no_council_facts",
                            "opened_record_is_fingerprint_bound",
                        ]),
                ),
                scenario(
                    "temporary_council_advance_and_result_seal",
                    "A council advances Preparing -> Running -> Merging with idempotent replays, seals exactly one immutable result, and refuses a second seal under a different terminal class; a council that never reached a runnable discussion still enters merge so the explicit merge-back policy can produce its typed not-attempted outcome",
                    CoverageClaims::none()
                        .transitions(&[
                            "StartDiscussionPreparing",
                            "StartDiscussionReplay",
                            "StartDiscussionNotOpened",
                            "StartDiscussionAlreadyAdvancedMerging",
                            "StartDiscussionAlreadyAdvancedConcluded",
                            "StartMergePreparing",
                            "StartMergeRunning",
                            "StartMergeReplay",
                            "StartMergeNotOpened",
                            "StartMergeAlreadyAdvancedConcluded",
                            "SealResultMerging",
                            "SealResultReplayConcluded",
                            "SealResultReplaySettled",
                            "SealResultConflictConcluded",
                            "SealResultNotOpened",
                            "SealResultNotMergingPreparing",
                            "SealResultNotMergingRunning",
                        ])
                        .effects(&[
                            "DiscussionStarted",
                            "DiscussionStartReplayed",
                            "MergeStarted",
                            "MergeStartReplayed",
                            "AdvanceRejected",
                            "ResultSealed",
                            "ResultSealReplayed",
                            "ResultSealRejected",
                        ])
                        .invariants(&[
                            "sealed_phase_has_exit_class",
                            "unsealed_phase_has_no_exit_class",
                        ]),
                ),
                scenario(
                    "temporary_council_single_executor_claim_and_fencing",
                    "Exactly one coordinator executes a council at a time: an unheld record grants, the same holder renews, a second coordinator is refused busy while the lease is not observed expired, an observed-expired lease admits a takeover that advances the epoch, and every command carrying the superseded epoch is fenced without mutating anything",
                    CoverageClaims::none()
                        .transitions(&[
                            "ClaimNotOpened",
                            "ClaimSettled",
                            "ClaimMalformedPreparing",
                            "ClaimGrantPreparing",
                            "ClaimGrantConcluded",
                            "ClaimRenewPreparing",
                            "ClaimRenewRunning",
                            "ClaimTakeoverRunning",
                            "ClaimTakeoverCleanupDebt",
                            "ClaimBusyPreparing",
                            "ClaimBusyRunning",
                            "StartDiscussionFencedPreparing",
                            "StartMergeFencedRunning",
                            "SealResultFencedMerging",
                            "SealInterruptedResultFencedRunning",
                            "RecordCleanupSettledFencedConcluded",
                            "RecordCleanupDebtFencedConcluded",
                        ])
                        .effects(&[
                            "ClaimGranted",
                            "ClaimRenewed",
                            "ClaimDenied",
                            "CommandFenced",
                        ])
                        .invariants(&[
                            "claim_identity_and_epoch_agree",
                            "only_a_bound_record_is_claimable",
                        ]),
                ),
                scenario(
                    "temporary_council_interrupted_recovery_and_cleanup_convergence",
                    "A coordinator that dies in any unsealed phase is sealed exactly once as CoordinatorInterrupted and never re-executed, cleanup debt is retained across attempts with a monotonic attempt count, a later attempt converges to Settled, and the recovery sweep verdict comes from the machine rather than a shell phase predicate",
                    CoverageClaims::none()
                        .transitions(&[
                            "SealInterruptedPreparing",
                            "SealInterruptedRunning",
                            "SealInterruptedMerging",
                            "SealInterruptedReplayConcluded",
                            "SealInterruptedReplaySettled",
                            "SealInterruptedConflictConcluded",
                            "SealInterruptedNotOpened",
                            "RecordCleanupSettledConcluded",
                            "RecordCleanupSettledAfterDebt",
                            "RecordCleanupSettledReplay",
                            "RecordCleanupSettledNotSealedPreparing",
                            "RecordCleanupSettledNotSealedRunning",
                            "RecordCleanupDebtConcluded",
                            "RecordCleanupDebtRetry",
                            "RecordCleanupDebtAlreadySettled",
                            "RecordCleanupDebtNotSealedPreparing",
                            "ClassifyRecoveryEmpty",
                            "ClassifyRecoveryPreparing",
                            "ClassifyRecoveryRunning",
                            "ClassifyRecoveryMerging",
                            "ClassifyRecoveryConcluded",
                            "ClassifyRecoveryCleanupDebt",
                            "ClassifyRecoverySettled",
                        ])
                        .effects(&[
                            "ResultSealed",
                            "ResultSealReplayed",
                            "ResultSealRejected",
                            "CleanupSettled",
                            "CleanupDebtRecorded",
                            "CleanupSettlementReplayed",
                            "CleanupRejected",
                            "RecoveryClassified",
                        ])
                        .invariants(&[
                            "cleanup_attempts_require_a_sealed_result",
                            "debt_and_settlement_have_attempts",
                            "sealed_phase_has_exit_class",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_tool_grant_lifecycle_machine(),
            &[machine_anchor(
                "tool_grant_lifecycle",
                "ToolGrantLifecycleMachine",
                "crates/meerkat-runtime/src/tool_grant/dsl.rs",
                "ToolGrantLifecycleMachine owns one scoped tool grant: issuance against a maximum lifetime, expiry at a supplied clock, revocation before the deadline, the end of the run a run-scoped grant was issued for, its end with its subject (revoked, end reason SubjectEnded, its uses refused as ended with it), and the admission of each use; expired, revoked and run-ended grants are terminal",
                CoverageClaims::none()
                    .transitions(&[
                        "Issue",
                        "IssueRefusedWindow",
                        "IssueRefusedIssuedActive",
                        "IssueRefusedIssuedExpired",
                        "IssueRefusedIssuedRevoked",
                        "ExpireDue",
                        "ExpireNotDue",
                        "ExpireSettledExpired",
                        "ExpireSettledRevoked",
                        "RevokeActive",
                        "RevokeAfterDeadline",
                        "RevokeSettledExpired",
                        "RevokeSettledRevoked",
                        "AdmitLive",
                        "AdmitDue",
                        "AdmitEndedExpired",
                        "AdmitEndedRevoked",
                        "AdmitEndedRunEnded",
                        "AdmitOtherRun",
                        "AdmitOutsideRun",
                        "EndRunMatching",
                        "EndRunAfterDeadline",
                        "EndRunOther",
                        "EndRunSettledExpired",
                        "EndRunSettledRevoked",
                        "EndRunSettledRunEnded",
                        "IssueRefusedIssuedRunEnded",
                        "ExpireSettledRunEnded",
                        "RevokeSettledRunEnded",
                        "EndWithSubjectActive",
                        "EndWithSubjectAfterDeadline",
                        "EndWithSubjectSettledExpired",
                        "EndWithSubjectSettledRevoked",
                        "AdmitEndedWithSubject",
                        "EndWithSubjectSettledRunEnded",
                    ])
                    .effects(&[
                        "Issued",
                        "Expired",
                        "Revoked",
                        "UseAdmitted",
                        "UseRefused",
                        "IssueRefused",
                        "RunEnded",
                    ])
                    .invariants(&[
                        "unissued_is_empty",
                        "issued_window_is_nonempty",
                        "active_has_no_end",
                        "ended_grants_record_their_end",
                        "expiry_never_precedes_its_deadline",
                        "revocation_precedes_the_deadline",
                        "run_ended_records_its_end",
                        "run_scope_set_only_by_issue",
                    ]),
            ),
            machine_anchor(
                "tool_grant_service",
                "ToolGrantLifecycleMachine",
                "crates/meerkat-runtime/src/tool_grant/service.rs",
                "ToolGrantService rebuilds each grant's machine from its stored row, applies one input per adjudication at one clock reading and decides from the effects alone: issuance, revocation, the end of a subject's grants with it (a grant ended with its subject explains no refusal), settlement on list, audit read and timer fire, a boundary's open set in its run, each gated dispatch's admission in its run, and the end of a run",
                CoverageClaims::none()
                    .transitions(&[
                        "Issue",
                        "IssueRefusedWindow",
                        "ExpireDue",
                        "ExpireNotDue",
                        "ExpireSettledExpired",
                        "ExpireSettledRevoked",
                        "RevokeActive",
                        "RevokeAfterDeadline",
                        "RevokeSettledExpired",
                        "RevokeSettledRevoked",
                        "AdmitLive",
                        "AdmitDue",
                        "AdmitEndedExpired",
                        "AdmitEndedRevoked",
                        "AdmitEndedRunEnded",
                        "AdmitOtherRun",
                        "AdmitOutsideRun",
                        "EndRunMatching",
                        "EndRunAfterDeadline",
                        "EndRunOther",
                        "EndRunSettledExpired",
                        "EndRunSettledRevoked",
                        "EndRunSettledRunEnded",
                        "ExpireSettledRunEnded",
                        "RevokeSettledRunEnded",
                        "EndWithSubjectActive",
                        "EndWithSubjectAfterDeadline",
                        "EndWithSubjectSettledExpired",
                        "EndWithSubjectSettledRevoked",
                        "AdmitEndedWithSubject",
                        "EndWithSubjectSettledRunEnded",
                    ])
                    .effects(&[
                        "Issued",
                        "Expired",
                        "Revoked",
                        "UseAdmitted",
                        "UseRefused",
                        "IssueRefused",
                        "RunEnded",
                    ])
                    .invariants(&[
                        "unissued_is_empty",
                        "issued_window_is_nonempty",
                        "active_has_no_end",
                        "ended_grants_record_their_end",
                        "expiry_never_precedes_its_deadline",
                        "revocation_precedes_the_deadline",
                        "run_ended_records_its_end",
                        "run_scope_set_only_by_issue",
                    ]),
            )],
            &[
                scenario(
                    "tool_grant_issue_window",
                    "tool_grant_lifecycle_machine.rs::issue_refuses_a_past_empty_or_overlong_window issues exactly the windows that are non-empty, in the future and within the maximum lifetime, and refuses a second issue of an issued record in every issued phase",
                    CoverageClaims::none()
                        .transitions(&[
                            "Issue",
                            "IssueRefusedWindow",
                            "IssueRefusedIssuedActive",
                            "IssueRefusedIssuedExpired",
                            "IssueRefusedIssuedRevoked",
                        ])
                        .effects(&["Issued", "IssueRefused"])
                        .invariants(&["unissued_is_empty", "issued_window_is_nonempty"]),
                ),
                scenario(
                    "tool_grant_use_admission_at_the_deadline",
                    "tool_grant_lifecycle_machine.rs::use_one_millisecond_before_the_deadline_is_admitted_and_at_the_deadline_expires_and_is_refused admits a use one millisecond before the deadline, expires the grant at the first use at the deadline and refuses it, and refuses every later use",
                    CoverageClaims::none()
                        .transitions(&["AdmitLive", "AdmitDue", "AdmitEndedExpired"])
                        .effects(&["UseAdmitted", "Expired", "UseRefused"])
                        .invariants(&["active_has_no_end", "expiry_never_precedes_its_deadline"]),
                ),
                scenario(
                    "tool_grant_deadline_driver",
                    "tool_grant_lifecycle_machine.rs::expire_before_the_deadline_is_a_byte_identical_noop leaves an early timer fire byte-identical and expires the grant at its deadline, and settled expired grants ignore later expiry observations; every_command_class_in_every_phase_is_total_and_only_mutates_where_intended drives Expire into a revoked grant as a byte-identical self-loop",
                    CoverageClaims::none()
                        .transitions(&[
                            "ExpireDue",
                            "ExpireNotDue",
                            "ExpireSettledExpired",
                            "ExpireSettledRevoked",
                        ])
                        .effects(&["Expired"])
                        .invariants(&[
                            "ended_grants_record_their_end",
                            "expiry_never_precedes_its_deadline",
                        ]),
                ),
                scenario(
                    "tool_grant_revocation",
                    "tool_grant_lifecycle_machine.rs::revoke_after_the_deadline_records_expiry_not_revocation revokes a live grant before its deadline, records expiry for a revoke at or after the deadline, and leaves settled grants unchanged; every_command_class_in_every_phase_is_total_and_only_mutates_where_intended refuses a use of the revoked grant",
                    CoverageClaims::none()
                        .transitions(&[
                            "RevokeActive",
                            "RevokeAfterDeadline",
                            "RevokeSettledExpired",
                            "RevokeSettledRevoked",
                            "AdmitEndedRevoked",
                        ])
                        .effects(&["Revoked", "Expired", "UseRefused"])
                        .invariants(&["revocation_precedes_the_deadline"]),
                ),
                scenario(
                    "tool_grant_subject_end",
                    "tool_grant_lifecycle_machine.rs::a_grant_ended_with_its_subject_refuses_its_use_as_ended_with_it ends a live grant with its subject before its deadline as revoked with the end reason SubjectEnded, refuses every later use as ended with its subject, records the expiry for an end at or after the deadline, and leaves ended grants unchanged; every_command_class_in_every_phase_is_total_and_only_mutates_where_intended drives the end into every phase",
                    CoverageClaims::none()
                        .transitions(&[
                            "EndWithSubjectActive",
                            "EndWithSubjectAfterDeadline",
                            "EndWithSubjectSettledExpired",
                            "EndWithSubjectSettledRevoked",
                            "AdmitEndedWithSubject",
                        ])
                        .effects(&["Revoked", "Expired", "UseRefused"])
                        .invariants(&["revocation_precedes_the_deadline"]),
                ),
                scenario(
                    "tool_grant_terminal_latch",
                    "tool_grant_lifecycle_machine.rs::terminal_grants_refuse_use_after_a_clock_rollback and recover_from_state_rejects_torn_rows keep expired and revoked grants terminal under a rolled-back clock and refuse a recovered row that breaks any invariant",
                    CoverageClaims::none()
                        .transitions(&["AdmitEndedExpired", "AdmitEndedRevoked"])
                        .effects(&["UseRefused"])
                        .invariants(&[
                            "unissued_is_empty",
                            "issued_window_is_nonempty",
                            "active_has_no_end",
                            "ended_grants_record_their_end",
                            "expiry_never_precedes_its_deadline",
                            "revocation_precedes_the_deadline",
                        ]),
                ),
                scenario(
                    "tool_grant_run_scope_admission",
                    "tool_grant_run_scope.rs::machine_admits_a_run_scoped_use_only_in_its_run admits a run-scoped grant's use of its own run only, refuses a use outside any run without ending the grant, ends the grant at a use of another run, and admits any use of a window grant",
                    CoverageClaims::none()
                        .transitions(&["Issue", "AdmitLive", "AdmitOutsideRun", "AdmitOtherRun"])
                        .effects(&["Issued", "UseAdmitted", "UseRefused", "RunEnded"])
                        .invariants(&["run_ended_records_its_end"]),
                ),
                scenario(
                    "tool_grant_run_end",
                    "tool_grant_run_scope.rs::machine_ends_a_grant_only_at_the_end_of_its_own_run ends a run-scoped grant at the end of its own run before the deadline, records the expiry for a run end at or after the deadline, and leaves a window grant and a grant of another run unchanged",
                    CoverageClaims::none()
                        .transitions(&[
                            "EndRunMatching",
                            "EndRunAfterDeadline",
                            "EndRunOther",
                            "AdmitDue",
                        ])
                        .effects(&["RunEnded", "Expired", "UseRefused"])
                        .invariants(&[
                            "run_ended_records_its_end",
                            "expiry_never_precedes_its_deadline",
                        ]),
                ),
                scenario(
                    "tool_grant_run_ended_latch",
                    "tool_grant_run_scope.rs::a_run_ended_grant_is_terminal_and_latched and recover_from_state_rejects_torn_run_scope_rows keep a run-ended grant terminal under every input and a rolled-back clock, settle a run end on every ended grant, and refuse a recovered row with a torn run scope",
                    CoverageClaims::none()
                        .transitions(&[
                            "AdmitEndedRunEnded",
                            "EndRunSettledExpired",
                            "EndRunSettledRevoked",
                            "EndRunSettledRunEnded",
                            "IssueRefusedIssuedRunEnded",
                            "ExpireSettledRunEnded",
                            "RevokeSettledRunEnded",
                        ])
                        .effects(&["UseRefused", "IssueRefused"])
                        .invariants(&[
                            "ended_grants_record_their_end",
                            "run_ended_records_its_end",
                            "run_scope_set_only_by_issue",
                        ]),
                ),
                scenario(
                    "tool_grant_run_ended_subject_end",
                    "tool_grant_lifecycle_machine.rs::every_command_class_in_every_phase_is_total_and_only_mutates_where_intended ends the subject of a grant whose run already ended and leaves it unchanged, as an ended grant settles every other input",
                    CoverageClaims::none()
                        .transitions(&["EndWithSubjectSettledRunEnded"])
                        .invariants(&["run_ended_records_its_end"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_host_store_writer_fence_machine(),
            &[machine_anchor(
                "host_store_writer_fence",
                "HostStoreWriterFenceMachine",
                "crates/meerkat-runtime/src/store/spi/writer_fence.rs",
                "HostStoreWriterFenceMachine owns the writer fence of one host store realm: the writer's phase, the token it commits with, the grant it has not installed, the acquires it gave up on, the holder it waits out, and why it stopped or lost the realm",
                CoverageClaims::none()
                    .transitions(&[
                        "Open",
                        "OpenAgainLive",
                        "OpenAgainStopped",
                        "OpenAgainAcquiring",
                        "OpenAgainProving",
                        "OpenAgainResuming",
                        "OpenAgainWaitingOut",
                        "OpenLost",
                        "WindowClosedLive",
                        "WindowClosedNotLiveStopped",
                        "WindowClosedNotLiveAcquiring",
                        "WindowClosedNotLiveProving",
                        "WindowClosedNotLiveResuming",
                        "WindowClosedNotLiveWaitingOut",
                        "WindowClosedUnopened",
                        "WindowClosedLost",
                        "RenewedInWindow",
                        "RenewedAfterTheWindow",
                        "RenewStaleLive",
                        "RenewFencedOutLive",
                        "RenewFailedLive",
                        "RenewTimedOutLive",
                        "RenewAnsweredStopped",
                        "RenewStaleStopped",
                        "RenewFencedOutStopped",
                        "ResumeRenewed",
                        "ResumeFencedOut",
                        "ResumeRenewFailed",
                        "ResumeRenewTimedOut",
                        "RenewAnsweredNoRenewUnopened",
                        "RenewAnsweredNoRenewAcquiring",
                        "RenewAnsweredNoRenewProving",
                        "RenewAnsweredNoRenewWaitingOut",
                        "RenewAnsweredLost",
                        "BeginReacquire",
                        "BeginReacquireLive",
                        "BeginReacquireInFlightAcquiring",
                        "BeginReacquireInFlightProving",
                        "BeginReacquireInFlightResuming",
                        "BeginReacquireWaitingOut",
                        "BeginReacquireUnopened",
                        "BeginReacquireLost",
                        "AcquireGranted",
                        "AcquireGrantedOutOfOrder",
                        "AcquireHeldByOwnLease",
                        "AcquireHeldByAnother",
                        "AcquireHeldByRenewedHolder",
                        "AcquireHeldByUnrenewedHolder",
                        "AcquireHeldByPossibleLateGrant",
                        "AcquireHeldAtTakeover",
                        "AcquireFailed",
                        "AcquireTimedOut",
                        "AcquireAnsweredNotAcquiringUnopened",
                        "AcquireAnsweredNotAcquiringLive",
                        "AcquireAnsweredNotAcquiringStopped",
                        "AcquireAnsweredNotAcquiringProving",
                        "AcquireAnsweredNotAcquiringResuming",
                        "AcquireAnsweredNotAcquiringWaitingOut",
                        "AcquireAnsweredLost",
                        "LeaseEnded",
                        "LeaseEndedNotWaitingOutUnopened",
                        "LeaseEndedNotWaitingOutLive",
                        "LeaseEndedNotWaitingOutStopped",
                        "LeaseEndedNotWaitingOutAcquiring",
                        "LeaseEndedNotWaitingOutProving",
                        "LeaseEndedNotWaitingOutResuming",
                        "LeaseEndedLost",
                        "ListingClean",
                        "ListingForeign",
                        "ListingFailed",
                        "ListingOtherGrant",
                        "ListingCheckedNotProvingUnopened",
                        "ListingCheckedNotProvingLive",
                        "ListingCheckedNotProvingStopped",
                        "ListingCheckedNotProvingAcquiring",
                        "ListingCheckedNotProvingResuming",
                        "ListingCheckedNotProvingWaitingOut",
                        "ListingCheckedLost",
                        "Poison",
                        "PoisonUnopened",
                        "PoisonLost",
                        "OpenListingFailedLive",
                        "OpenListingFailedStopped",
                        "OpenListingFailedAcquiring",
                        "OpenListingFailedProving",
                        "OpenListingFailedResuming",
                        "OpenListingFailedWaitingOut",
                        "OpenListingFailedUnopened",
                        "OpenListingFailedLost",
                        "BeginReacquireAfterFailedOpen",
                        "ScopeQuarantinedLive",
                        "ScopeQuarantinedStopped",
                        "ScopeQuarantinedAcquiring",
                        "ScopeQuarantinedProving",
                        "ScopeQuarantinedResuming",
                        "ScopeQuarantinedWaitingOut",
                        "ScopeQuarantinedNewKeyLive",
                        "ScopeQuarantinedNewKeyStopped",
                        "ScopeQuarantinedNewKeyAcquiring",
                        "ScopeQuarantinedNewKeyProving",
                        "ScopeQuarantinedNewKeyResuming",
                        "ScopeQuarantinedNewKeyWaitingOut",
                        "ScopeQuarantinedAgainLive",
                        "ScopeQuarantinedAgainStopped",
                        "ScopeQuarantinedAgainAcquiring",
                        "ScopeQuarantinedAgainProving",
                        "ScopeQuarantinedAgainResuming",
                        "ScopeQuarantinedAgainWaitingOut",
                        "ScopeQuarantinedPoisonedLive",
                        "ScopeQuarantinedPoisonedStopped",
                        "ScopeQuarantinedPoisonedAcquiring",
                        "ScopeQuarantinedPoisonedProving",
                        "ScopeQuarantinedPoisonedResuming",
                        "ScopeQuarantinedPoisonedWaitingOut",
                        "ScopeQuarantinedUnopened",
                        "ScopeQuarantinedLost",
                        "ScopePoisonedLive",
                        "ScopePoisonedStopped",
                        "ScopePoisonedAcquiring",
                        "ScopePoisonedProving",
                        "ScopePoisonedResuming",
                        "ScopePoisonedWaitingOut",
                        "ScopePoisonedAgainLive",
                        "ScopePoisonedAgainStopped",
                        "ScopePoisonedAgainAcquiring",
                        "ScopePoisonedAgainProving",
                        "ScopePoisonedAgainResuming",
                        "ScopePoisonedAgainWaitingOut",
                        "ScopePoisonedQuarantinedLive",
                        "ScopePoisonedQuarantinedStopped",
                        "ScopePoisonedQuarantinedAcquiring",
                        "ScopePoisonedQuarantinedProving",
                        "ScopePoisonedQuarantinedResuming",
                        "ScopePoisonedQuarantinedWaitingOut",
                        "ScopePoisonedUnopened",
                        "ScopePoisonedLost",
                    ])
                    .effects(&[
                        "WriterOpened",
                        "WindowAnchored",
                        "WriterStopped",
                        "AcquireRequested",
                        "GrantReceived",
                        "TokenInstalled",
                        "WriterResumed",
                        "HolderWaitedOut",
                        "RealmLost",
                        "RenewIgnored",
                        "RequestRefused",
                        "ScopeQuarantineRecorded",
                        "ScopePoisonRecorded",
                    ])
                    .invariants(&[
                        "unopened_holds_nothing",
                        "live_writer_is_not_stopped",
                        "stopped_and_attempting_writer_is_stopped",
                        "proving_and_resuming_carry_their_grant",
                        "grant_carried_only_while_proving_or_resuming",
                        "own_grant_is_above_the_token",
                        "waiting_out_follows_a_timed_out_acquire",
                        "waited_holder_needs_a_timed_out_acquire",
                        "no_scope_is_quarantined_and_poisoned",
                        "quarantine_records_are_whole",
                    ]),
            )],
            &[
                scenario(
                    "writer_fence_open",
                    "host_store_writer_fence_machine.rs::an_open_installs_its_grant_once makes the writer live under the open's token, whatever token the store answered, and refuses a second open in every later phase",
                    CoverageClaims::none()
                        .transitions(&[
                            "Open",
                            "OpenAgainLive",
                            "OpenAgainStopped",
                            "OpenAgainAcquiring",
                            "OpenAgainProving",
                            "OpenAgainResuming",
                            "OpenAgainWaitingOut",
                            "OpenLost",
                        ])
                        .effects(&["WriterOpened", "RequestRefused"])
                        .invariants(&["unopened_holds_nothing"]),
                ),
                scenario(
                    "writer_fence_stop",
                    "host_store_writer_fence_machine.rs::a_live_writer_stops_on_a_failed_renew_or_a_closed_window anchors the window on a renew that started inside it, and stops the writer on a failed or timed-out renew, a renew that started after the window closed, or a window seen closed",
                    CoverageClaims::none()
                        .transitions(&[
                            "RenewedInWindow",
                            "RenewedAfterTheWindow",
                            "RenewFailedLive",
                            "RenewTimedOutLive",
                            "WindowClosedLive",
                            "WindowClosedNotLiveStopped",
                            "WindowClosedNotLiveAcquiring",
                            "WindowClosedNotLiveProving",
                            "WindowClosedNotLiveResuming",
                            "WindowClosedNotLiveWaitingOut",
                            "WindowClosedUnopened",
                            "WindowClosedLost",
                        ])
                        .effects(&["WindowAnchored", "WriterStopped", "RequestRefused"])
                        .invariants(&[
                            "live_writer_is_not_stopped",
                            "stopped_and_attempting_writer_is_stopped",
                        ]),
                ),
                scenario(
                    "writer_fence_renew_answers",
                    "host_store_writer_fence_machine.rs::renew_answers_never_resume_a_stopped_writer ignores a renew that answers once the writer stopped and a fenced-out answer naming the writer's own newer token, loses the realm to any other fenced-out answer, and refuses a renew answer where no renew can be in flight",
                    CoverageClaims::none()
                        .transitions(&[
                            "RenewStaleLive",
                            "RenewFencedOutLive",
                            "RenewAnsweredStopped",
                            "RenewStaleStopped",
                            "RenewFencedOutStopped",
                            "RenewAnsweredNoRenewUnopened",
                            "RenewAnsweredNoRenewAcquiring",
                            "RenewAnsweredNoRenewProving",
                            "RenewAnsweredNoRenewWaitingOut",
                            "RenewAnsweredLost",
                        ])
                        .effects(&["RenewIgnored", "RealmLost", "RequestRefused"]),
                ),
                scenario(
                    "writer_fence_resume",
                    "host_store_writer_fence_machine.rs::a_stopped_writer_resumes_only_through_a_proved_grant re-acquires from Stopped alone, takes its own recorded lease over, proves the grant with a clean listing, installs its token and resumes on its first renew, and refuses a re-acquire while live, in flight, unopened or lost",
                    CoverageClaims::none()
                        .transitions(&[
                            "BeginReacquire",
                            "BeginReacquireLive",
                            "BeginReacquireInFlightAcquiring",
                            "BeginReacquireInFlightProving",
                            "BeginReacquireInFlightResuming",
                            "BeginReacquireUnopened",
                            "BeginReacquireLost",
                            "AcquireHeldByOwnLease",
                            "AcquireGranted",
                            "ListingClean",
                            "ResumeRenewed",
                        ])
                        .effects(&[
                            "AcquireRequested",
                            "GrantReceived",
                            "TokenInstalled",
                            "WriterResumed",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "proving_and_resuming_carry_their_grant",
                            "grant_carried_only_while_proving_or_resuming",
                        ]),
                ),
                scenario(
                    "writer_fence_failed_attempts",
                    "host_store_writer_fence_machine.rs::a_failed_attempt_leaves_the_writer_stopped returns a failed, timed-out or held takeover acquire, a failed listing and a failed resume renew to Stopped, counts a timed-out acquire, and keeps a grant whose listing failed as the writer's own lease, which the next attempt takes over",
                    CoverageClaims::none()
                        .transitions(&[
                            "AcquireFailed",
                            "AcquireTimedOut",
                            "AcquireHeldAtTakeover",
                            "ListingFailed",
                            "ResumeRenewFailed",
                            "ResumeRenewTimedOut",
                            "AcquireHeldByOwnLease",
                        ])
                        .effects(&["WriterStopped", "AcquireRequested"])
                        .invariants(&["own_grant_is_above_the_token"]),
                ),
                scenario(
                    "writer_fence_open_listing_failed",
                    "host_store_writer_fence_machine.rs::a_realm_whose_open_listing_failed_never_reacquires records that the open's listing failed in every opened phase, refuses it unopened or lost, and refuses every later re-acquire of the stopped writer, changing nothing",
                    CoverageClaims::none()
                        .transitions(&[
                            "OpenListingFailedLive",
                            "OpenListingFailedStopped",
                            "OpenListingFailedAcquiring",
                            "OpenListingFailedProving",
                            "OpenListingFailedResuming",
                            "OpenListingFailedWaitingOut",
                            "OpenListingFailedUnopened",
                            "OpenListingFailedLost",
                            "BeginReacquireAfterFailedOpen",
                        ])
                        .effects(&["RequestRefused"]),
                ),
                scenario(
                    "writer_fence_scope_classification",
                    "host_store_writer_fence_machine.rs::a_quarantine_records_each_conflicted_incarnation_under_its_key, a_recorded_incarnation_quarantines_a_new_key_and_keeps_its_record, a_scope_poison_keeps_its_first_cause, a_scope_is_quarantined_or_poisoned_never_both, scope_classifications_survive_a_stop_a_reacquire_and_a_resume and scope_classifications_are_refused_unopened_or_lost record a key and each conflicted incarnation once, add the key a recorded incarnation is met for without touching its record, keep the first poison cause, refuse a second classification, keep both through a stop, a re-acquire and a resume, and refuse both unopened or lost, in every opened phase",
                    CoverageClaims::none()
                        .transitions(&[
                            "ScopeQuarantinedLive",
                            "ScopeQuarantinedStopped",
                            "ScopeQuarantinedAcquiring",
                            "ScopeQuarantinedProving",
                            "ScopeQuarantinedResuming",
                            "ScopeQuarantinedWaitingOut",
                            "ScopeQuarantinedNewKeyLive",
                            "ScopeQuarantinedNewKeyStopped",
                            "ScopeQuarantinedNewKeyAcquiring",
                            "ScopeQuarantinedNewKeyProving",
                            "ScopeQuarantinedNewKeyResuming",
                            "ScopeQuarantinedNewKeyWaitingOut",
                            "ScopeQuarantinedAgainLive",
                            "ScopeQuarantinedAgainStopped",
                            "ScopeQuarantinedAgainAcquiring",
                            "ScopeQuarantinedAgainProving",
                            "ScopeQuarantinedAgainResuming",
                            "ScopeQuarantinedAgainWaitingOut",
                            "ScopeQuarantinedPoisonedLive",
                            "ScopeQuarantinedPoisonedStopped",
                            "ScopeQuarantinedPoisonedAcquiring",
                            "ScopeQuarantinedPoisonedProving",
                            "ScopeQuarantinedPoisonedResuming",
                            "ScopeQuarantinedPoisonedWaitingOut",
                            "ScopeQuarantinedUnopened",
                            "ScopeQuarantinedLost",
                            "ScopePoisonedLive",
                            "ScopePoisonedStopped",
                            "ScopePoisonedAcquiring",
                            "ScopePoisonedProving",
                            "ScopePoisonedResuming",
                            "ScopePoisonedWaitingOut",
                            "ScopePoisonedAgainLive",
                            "ScopePoisonedAgainStopped",
                            "ScopePoisonedAgainAcquiring",
                            "ScopePoisonedAgainProving",
                            "ScopePoisonedAgainResuming",
                            "ScopePoisonedAgainWaitingOut",
                            "ScopePoisonedQuarantinedLive",
                            "ScopePoisonedQuarantinedStopped",
                            "ScopePoisonedQuarantinedAcquiring",
                            "ScopePoisonedQuarantinedProving",
                            "ScopePoisonedQuarantinedResuming",
                            "ScopePoisonedQuarantinedWaitingOut",
                            "ScopePoisonedUnopened",
                            "ScopePoisonedLost",
                        ])
                        .effects(&[
                            "ScopeQuarantineRecorded",
                            "ScopePoisonRecorded",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "no_scope_is_quarantined_and_poisoned",
                            "quarantine_records_are_whole",
                            "unopened_holds_nothing",
                        ]),
                ),
                scenario(
                    "writer_fence_unknown_holders",
                    "host_store_writer_fence_machine.rs::an_unknown_holder_is_waited_out_only_after_a_timed_out_acquire loses the realm to an unknown holder with no acquire timed out, waits out one while an acquire had timed out, refuses a re-acquire until its lease ended, loses the realm when the same holder still holds the fence with its lease moved later, and waits out again one whose lease did not move",
                    CoverageClaims::none()
                        .transitions(&[
                            "AcquireHeldByAnother",
                            "AcquireHeldByPossibleLateGrant",
                            "AcquireHeldByRenewedHolder",
                            "AcquireHeldByUnrenewedHolder",
                            "BeginReacquireWaitingOut",
                            "LeaseEnded",
                            "LeaseEndedNotWaitingOutUnopened",
                            "LeaseEndedNotWaitingOutLive",
                            "LeaseEndedNotWaitingOutStopped",
                            "LeaseEndedNotWaitingOutAcquiring",
                            "LeaseEndedNotWaitingOutProving",
                            "LeaseEndedNotWaitingOutResuming",
                            "LeaseEndedLost",
                        ])
                        .effects(&["HolderWaitedOut", "RealmLost", "RequestRefused"])
                        .invariants(&[
                            "waiting_out_follows_a_timed_out_acquire",
                            "waited_holder_needs_a_timed_out_acquire",
                        ]),
                ),
                scenario(
                    "writer_fence_loss",
                    "host_store_writer_fence_machine.rs::the_realm_is_lost_once_and_for_good loses the realm to a foreign batch, a fenced-out resume renew, a grant at or below the installed token and a poison, keeps the first cause, and refuses every later input and every answer the writer did not ask for",
                    CoverageClaims::none()
                        .transitions(&[
                            "ListingForeign",
                            "ResumeFencedOut",
                            "AcquireGrantedOutOfOrder",
                            "Poison",
                            "PoisonUnopened",
                            "PoisonLost",
                            "ListingOtherGrant",
                            "ListingCheckedNotProvingUnopened",
                            "ListingCheckedNotProvingLive",
                            "ListingCheckedNotProvingStopped",
                            "ListingCheckedNotProvingAcquiring",
                            "ListingCheckedNotProvingResuming",
                            "ListingCheckedNotProvingWaitingOut",
                            "ListingCheckedLost",
                            "AcquireAnsweredNotAcquiringUnopened",
                            "AcquireAnsweredNotAcquiringLive",
                            "AcquireAnsweredNotAcquiringStopped",
                            "AcquireAnsweredNotAcquiringProving",
                            "AcquireAnsweredNotAcquiringResuming",
                            "AcquireAnsweredNotAcquiringWaitingOut",
                            "AcquireAnsweredLost",
                        ])
                        .effects(&["RealmLost", "RequestRefused"]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_mob_store_restore_lifecycle_machine(),
            &[machine_anchor(
                "mob_store_restore_lifecycle",
                "MobStoreRestoreLifecycleMachine",
                "crates/meerkat-mob/src/machines/mob_store_restore_lifecycle.rs",
                "MobStoreRestoreLifecycleMachine owns one mob store's stay in a host's set: whether its mob is dormant, loading, managed, unloading, held, quarantined, retrying or gone, the single load, re-attempt or unload in flight, the class a quarantine holds, whether an idle mob's store can be unloaded and loaded again, whether the mob's handle may be handed out, and for the store a host's launch declares: that it is its launch's, whether its mob still waits for the launch's first serve, and whether it holds no mob, and a create's hold of its mob's id from before anything of the mob is built until the create is resolved",
                CoverageClaims::none()
                    .transitions(&[
                        "CensusDormant",
                        "CensusQuarantined",
                        "CensusLoading",
                        "CensusManaged",
                        "CensusUnloading",
                        "CensusHeld",
                        "CensusRetrying",
                        "CensusGone",
                        "RegisterDormant",
                        "RegisterManagedHostHandle",
                        "RegisterManagedHostHandleSetRun",
                        "RegisterManagedHostHandleOverEnded",
                        "RegisterLoading",
                        "RegisterUnloading",
                        "RegisterHeld",
                        "RegisterQuarantined",
                        "RegisterRetrying",
                        "RegisterGone",
                        "RequestLoadDormant",
                        "RequestLoadLoading",
                        "RequestLoadManaged",
                        "RequestLoadUnloading",
                        "RequestLoadHeld",
                        "RequestLoadQuarantined",
                        "RequestLoadRetrying",
                        "RequestLoadGone",
                        "ResolveLoadManaged",
                        "ResolveLoadHeld",
                        "ResolveLoadSettled",
                        "ResolveLoadFailed",
                        "ResolveLoadDormant",
                        "ResolveLoadWhileManaged",
                        "ResolveLoadUnloading",
                        "ResolveLoadWhileHeld",
                        "ResolveLoadQuarantined",
                        "ResolveLoadRetrying",
                        "ResolveLoadGone",
                        "RequestRetryQuarantined",
                        "RequestRetryQuarantinedNotRetryable",
                        "RequestRetryRetrying",
                        "RequestRetryDormant",
                        "RequestRetryLoading",
                        "RequestRetryManaged",
                        "RequestRetryUnloading",
                        "RequestRetryHeld",
                        "RequestRetryGone",
                        "ResolveRetryFailed",
                        "ResolveRetryManaged",
                        "ResolveRetryHeld",
                        "ResolveRetrySettled",
                        "ResolveRetryDormant",
                        "ResolveRetryLoading",
                        "ResolveRetryWhileManaged",
                        "ResolveRetryUnloading",
                        "ResolveRetryWhileHeld",
                        "ResolveRetryQuarantined",
                        "ResolveRetryGone",
                        "RequestUnloadManaged",
                        "RequestUnloadManagedNotReloadable",
                        "RequestUnloadUnloading",
                        "RequestUnloadDormant",
                        "RequestUnloadLoading",
                        "RequestUnloadHeld",
                        "RequestUnloadQuarantined",
                        "RequestUnloadRetrying",
                        "RequestUnloadGone",
                        "ResolveUnloadClosed",
                        "ResolveUnloadBusy",
                        "ResolveUnloadDormant",
                        "ResolveUnloadLoading",
                        "ResolveUnloadWhileManaged",
                        "ResolveUnloadHeld",
                        "ResolveUnloadQuarantined",
                        "ResolveUnloadRetrying",
                        "ResolveUnloadGone",
                        "ReleaseHeldManaged",
                        "ReleaseHeldSettled",
                        "ReleaseHeldKept",
                        "ReleaseHeldDormant",
                        "ReleaseHeldLoading",
                        "ReleaseHeldWhileManaged",
                        "ReleaseHeldUnloading",
                        "ReleaseHeldQuarantined",
                        "ReleaseHeldRetrying",
                        "ReleaseHeldGone",
                        "DestroyManaged",
                        "DestroyDormant",
                        "DestroyLoading",
                        "DestroyUnloading",
                        "DestroyHeld",
                        "DestroyQuarantined",
                        "DestroyRetrying",
                        "DestroyGone",
                        "DeclareDormant",
                        "DeclareDormantDeclared",
                        "DeclareLoading",
                        "DeclareManaged",
                        "DeclareUnloading",
                        "DeclareHeld",
                        "DeclareQuarantined",
                        "DeclareRetrying",
                        "DeclareGone",
                        "EndLaunchWaitDormant",
                        "EndLaunchWaitDormantNotAwaited",
                        "EndLaunchWaitLoading",
                        "EndLaunchWaitLoadingNotAwaited",
                        "EndLaunchWaitManaged",
                        "EndLaunchWaitManagedNotAwaited",
                        "EndLaunchWaitUnloading",
                        "EndLaunchWaitHeld",
                        "EndLaunchWaitHeldNotAwaited",
                        "EndLaunchWaitQuarantined",
                        "EndLaunchWaitQuarantinedNotAwaited",
                        "EndLaunchWaitRetrying",
                        "EndLaunchWaitRetryingNotAwaited",
                        "EndLaunchWaitGone",
                        "RegisterDormantLaunchOwned",
                        "RegisterManagedLaunchOwned",
                        "RequestLoadDormantAwaitsLaunch",
                        "RequestLoadDormantVacant",
                        "RequestLoadDormantLaunchOwned",
                        "RequestRetryQuarantinedAwaitsLaunch",
                        "ResolveLoadSettledDeclared",
                        "ResolveRetrySettledDeclared",
                        "ReleaseHeldSettledDeclared",
                        "DestroyManagedLaunchOwned",
                        "CensusCreating",
                        "RegisterCreating",
                        "DeclareCreating",
                        "EndLaunchWaitCreating",
                        "EndLaunchWaitCreatingNotAwaited",
                        "RequestLoadCreating",
                        "ResolveLoadCreating",
                        "RequestRetryCreating",
                        "ResolveRetryCreating",
                        "RequestUnloadCreating",
                        "ResolveUnloadCreating",
                        "ReleaseHeldCreating",
                        "DestroyCreating",
                        "RequestCreateDormant",
                        "RequestCreateDormantKnown",
                        "RequestCreateDormantNotDeclared",
                        "RequestCreateDormantLaunch",
                        "RequestCreateDormantLaunchHoldsAMob",
                        "RequestCreateDormantLaunchOwned",
                        "RequestCreateLoading",
                        "RequestCreateManaged",
                        "RequestCreateUnloading",
                        "RequestCreateHeld",
                        "RequestCreateQuarantined",
                        "RequestCreateRetrying",
                        "RequestCreateGone",
                        "RequestCreateCreating",
                        "ResolveCreateCreated",
                        "ResolveCreateCreatedInMemory",
                        "ResolveCreateCreatedDeclared",
                        "ResolveCreateFailed",
                        "ResolveCreateFailedDeclared",
                        "ResolveCreateDormant",
                        "ResolveCreateLoading",
                        "ResolveCreateManaged",
                        "ResolveCreateUnloading",
                        "ResolveCreateHeld",
                        "ResolveCreateQuarantined",
                        "ResolveCreateRetrying",
                        "ResolveCreateGone",
                        "RequestLoadDormantDemand",
                        "RequestLoadDormantStopped",
                        "RequestLoadDormantStopUnread",
                        "ReadStopDormantStopped",
                        "ReadStopDormantNotStopped",
                        "ReadStopDormantKnown",
                        "ReadStopLoading",
                        "ReadStopManaged",
                        "ReadStopUnloading",
                        "ReadStopHeld",
                        "ReadStopQuarantined",
                        "ReadStopRetrying",
                        "ReadStopGone",
                        "ReadStopCreating",
                    ])
                    .effects(&[
                        "StoreListed",
                        "StoreRegistered",
                        "LoadAdmitted",
                        "StoreLoaded",
                        "StoreQuarantined",
                        "RetryAdmitted",
                        "StoreReleased",
                        "StoreStillQuarantined",
                        "UnloadAdmitted",
                        "StoreUnloaded",
                        "UnloadDeclined",
                        "HoldReleased",
                        "StoreGone",
                        "RequestRefused",
                        "LaunchDeclared",
                        "LaunchWaitEnded",
                        "CreateAdmitted",
                        "CreateReleased",
                        "StopRead",
                    ])
                    .invariants(&[
                        "only_a_quarantine_holds_a_class",
                        "only_a_persisted_store_waits_unloaded",
                        "a_mob_is_handed_out_exactly_while_managed",
                        "only_a_declared_store_awaits_its_launch",
                        "a_store_that_is_gone_awaits_no_launch",
                        "a_store_whose_unload_is_admitted_awaits_no_launch",
                        "a_declared_store_is_never_gone",
                        "only_a_declared_store_that_is_not_loaded_is_vacant",
                        "only_a_store_that_is_not_loaded_knows_its_mobs_stop",
                        "a_record_that_stands_for_nothing_is_as_it_was_filed",
                    ]),
            )],
            &[
                scenario(
                    "mob_store_census",
                    "mob_store_restore_lifecycle_machine.rs::a_census_lists_a_dormant_store_and_finds_a_quarantined_one_afresh lists a dormant store, finds a quarantined one afresh with no class and no attempt, and refuses to list a store the set loads, manages, unloads, holds or re-attempts, or one that is gone",
                    CoverageClaims::none()
                        .transitions(&[
                            "CensusDormant",
                            "CensusQuarantined",
                            "CensusLoading",
                            "CensusManaged",
                            "CensusUnloading",
                            "CensusHeld",
                            "CensusRetrying",
                            "CensusGone",
                        ])
                        .effects(&[
                            "StoreListed",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_registration",
                    "mob_store_restore_lifecycle_machine.rs::a_mob_built_outside_a_load_joins_the_set_as_managed registers a host's handle as managed on a record that stands for nothing yet and on one a census listed, lets it replace the handle of a mob a host inserted, refuses it over a mob the set itself runs while that mob runs and admits it once that mob has ended, registers nothing while an unload is admitted, and refuses every other phase",
                    CoverageClaims::none()
                        .transitions(&[
                            "RegisterDormant",
                            "RegisterManagedHostHandle",
                            "RegisterManagedHostHandleSetRun",
                            "RegisterManagedHostHandleOverEnded",
                            "RegisterLoading",
                            "RegisterUnloading",
                            "RegisterHeld",
                            "RegisterQuarantined",
                            "RegisterRetrying",
                            "RegisterGone",
                        ])
                        .effects(&[
                            "StoreRegistered",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_persisted_store_waits_unloaded",
                        ]),
                ),
                scenario(
                    "mob_store_single_flight_load",
                    "mob_store_restore_lifecycle_machine.rs::one_load_is_in_flight_at_a_time admits one load of a dormant store, refuses a second request while it runs, answers a request that meets an admitted unload with the refusal its caller waits on, and refuses a request in every phase that has nothing to load",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestLoadDormant",
                            "RequestLoadLoading",
                            "RequestLoadManaged",
                            "RequestLoadUnloading",
                            "RequestLoadHeld",
                            "RequestLoadQuarantined",
                            "RequestLoadRetrying",
                            "RequestLoadGone",
                        ])
                        .effects(&[
                            "LoadAdmitted",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_load_outcomes",
                    "mob_store_restore_lifecycle_machine.rs::a_load_resolves_into_the_phase_its_outcome_names resolves a load into managed, held or gone, quarantines a failed one under the class it met without counting an attempt, and refuses an outcome with no load in flight",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveLoadManaged",
                            "ResolveLoadHeld",
                            "ResolveLoadSettled",
                            "ResolveLoadFailed",
                            "ResolveLoadDormant",
                            "ResolveLoadWhileManaged",
                            "ResolveLoadUnloading",
                            "ResolveLoadWhileHeld",
                            "ResolveLoadQuarantined",
                            "ResolveLoadRetrying",
                            "ResolveLoadGone",
                        ])
                        .effects(&[
                            "StoreLoaded",
                            "StoreQuarantined",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_quarantine_holds_a_class",
                        ]),
                ),
                scenario(
                    "mob_store_single_flight_retry",
                    "mob_store_restore_lifecycle_machine.rs::one_re_attempt_is_in_flight_at_a_time admits one re-attempt of a quarantined store, refuses a second request while it runs without waiting, and refuses a request for a store that is not quarantined",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestRetryQuarantined",
                            "RequestRetryRetrying",
                            "RequestRetryDormant",
                            "RequestRetryLoading",
                            "RequestRetryManaged",
                            "RequestRetryUnloading",
                            "RequestRetryHeld",
                            "RequestRetryGone",
                        ])
                        .effects(&[
                            "RetryAdmitted",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_retry_eligibility",
                    "mob_store_restore_lifecycle_machine.rs::an_on_demand_re_attempt_is_admitted_only_for_a_store_that_could_not_serve admits an on-demand re-attempt only for a store quarantined as store_unavailable, refuses it unchanged for store_unreadable and resume_refused, and admits an explicit re-attempt for every class",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestRetryQuarantined",
                            "RequestRetryQuarantinedNotRetryable",
                        ])
                        .effects(&[
                            "RetryAdmitted",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_retry_outcomes",
                    "mob_store_restore_lifecycle_machine.rs::a_re_attempt_releases_the_store_or_keeps_it_quarantined releases the store into managed, held or gone with no class left, keeps it quarantined under the class a failed attempt met, counts every ended attempt, and refuses an outcome with no attempt in flight",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveRetryFailed",
                            "ResolveRetryManaged",
                            "ResolveRetryHeld",
                            "ResolveRetrySettled",
                            "ResolveRetryDormant",
                            "ResolveRetryLoading",
                            "ResolveRetryWhileManaged",
                            "ResolveRetryUnloading",
                            "ResolveRetryWhileHeld",
                            "ResolveRetryQuarantined",
                            "ResolveRetryGone",
                        ])
                        .effects(&[
                            "StoreReleased",
                            "StoreStillQuarantined",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_quarantine_holds_a_class",
                        ]),
                ),
                scenario(
                    "mob_store_unload_admission",
                    "mob_store_restore_lifecycle_machine.rs::an_unload_is_admitted_only_for_a_store_the_set_can_load_again admits the idle question for a managed persisted store before the actor is asked and stops handing the mob out, never admits it for a volatile store or a host's own handle, admits one unload at a time, and refuses every phase that is not managed",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestUnloadManaged",
                            "RequestUnloadManagedNotReloadable",
                            "RequestUnloadUnloading",
                            "RequestUnloadDormant",
                            "RequestUnloadLoading",
                            "RequestUnloadHeld",
                            "RequestUnloadQuarantined",
                            "RequestUnloadRetrying",
                            "RequestUnloadGone",
                        ])
                        .effects(&[
                            "UnloadAdmitted",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_persisted_store_waits_unloaded",
                            "a_mob_is_handed_out_exactly_while_managed",
                        ]),
                ),
                scenario(
                    "mob_store_unload_outcomes",
                    "mob_store_restore_lifecycle_machine.rs::an_admitted_unload_resolves_as_the_actor_answered returns the store to dormant when the actor closed idle, so it loads again, returns the mob to managed and hands it out again when the actor was busy, and refuses an answer with no unload admitted",
                    CoverageClaims::none()
                        .transitions(&[
                            "ResolveUnloadClosed",
                            "ResolveUnloadBusy",
                            "ResolveUnloadDormant",
                            "ResolveUnloadLoading",
                            "ResolveUnloadWhileManaged",
                            "ResolveUnloadHeld",
                            "ResolveUnloadQuarantined",
                            "ResolveUnloadRetrying",
                            "ResolveUnloadGone",
                        ])
                        .effects(&[
                            "StoreUnloaded",
                            "UnloadDeclined",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "a_mob_is_handed_out_exactly_while_managed",
                        ]),
                ),
                scenario(
                    "mob_store_handed_out",
                    "mob_store_restore_lifecycle_machine.rs::a_mob_is_handed_out_only_while_its_record_is_managed hands a mob out in the managed phase alone, whichever way the record got there, and stops at an admitted unload and at a destroy",
                    CoverageClaims::none()
                        .transitions(&[
                            "RegisterDormant",
                            "ResolveLoadManaged",
                            "ResolveRetryManaged",
                            "ReleaseHeldManaged",
                            "RequestUnloadManaged",
                            "ResolveUnloadBusy",
                            "DestroyManaged",
                        ])
                        .effects(&[
                            "StoreRegistered",
                            "StoreLoaded",
                            "StoreReleased",
                            "HoldReleased",
                            "UnloadAdmitted",
                            "UnloadDeclined",
                            "StoreGone",
                        ])
                        .invariants(&[
                            "a_mob_is_handed_out_exactly_while_managed",
                        ]),
                ),
                scenario(
                    "mob_store_held_release",
                    "mob_store_restore_lifecycle_machine.rs::a_held_mob_leaves_its_hold_in_one_step releases a held mob into managed or gone in one step, keeps it held when the release did not resolve the hold, and refuses every phase that is not held",
                    CoverageClaims::none()
                        .transitions(&[
                            "ReleaseHeldManaged",
                            "ReleaseHeldSettled",
                            "ReleaseHeldKept",
                            "ReleaseHeldDormant",
                            "ReleaseHeldLoading",
                            "ReleaseHeldWhileManaged",
                            "ReleaseHeldUnloading",
                            "ReleaseHeldQuarantined",
                            "ReleaseHeldRetrying",
                            "ReleaseHeldGone",
                        ])
                        .effects(&[
                            "HoldReleased",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_destroy",
                    "mob_store_restore_lifecycle_machine.rs::a_destroyed_mob_is_gone_for_good records a destroyed managed mob as gone, answers a destroy that meets an admitted unload with the refusal its caller waits on, and refuses a destroy in every other phase",
                    CoverageClaims::none()
                        .transitions(&[
                            "DestroyManaged",
                            "DestroyDormant",
                            "DestroyLoading",
                            "DestroyUnloading",
                            "DestroyHeld",
                            "DestroyQuarantined",
                            "DestroyRetrying",
                            "DestroyGone",
                        ])
                        .effects(&[
                            "StoreGone",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_declared_launch",
                    "mob_store_restore_lifecycle_machine.rs::a_declared_store_waits_for_its_launch_and_stays_its_launchs declares a store once, refuses a lookup's load and an on-demand re-attempt until the wait for the launch ends, never admits a pass's load, ends the wait once in whatever phase the serve left the record, refuses every create, handle and destroy but the launch's own, and keeps the record of a declared store that holds no mob as dormant and vacant where a store under the root is gone",
                    CoverageClaims::none()
                        .transitions(&[
                            "DeclareDormant",
                            "DeclareDormantDeclared",
                            "DeclareLoading",
                            "DeclareManaged",
                            "DeclareUnloading",
                            "DeclareHeld",
                            "DeclareQuarantined",
                            "DeclareRetrying",
                            "DeclareGone",
                            "EndLaunchWaitDormant",
                            "EndLaunchWaitDormantNotAwaited",
                            "EndLaunchWaitLoading",
                            "EndLaunchWaitLoadingNotAwaited",
                            "EndLaunchWaitManaged",
                            "EndLaunchWaitManagedNotAwaited",
                            "EndLaunchWaitUnloading",
                            "EndLaunchWaitHeld",
                            "EndLaunchWaitHeldNotAwaited",
                            "EndLaunchWaitQuarantined",
                            "EndLaunchWaitQuarantinedNotAwaited",
                            "EndLaunchWaitRetrying",
                            "EndLaunchWaitRetryingNotAwaited",
                            "EndLaunchWaitGone",
                            "RegisterDormantLaunchOwned",
                            "RegisterManagedLaunchOwned",
                            "RequestLoadDormantAwaitsLaunch",
                            "RequestLoadDormantVacant",
                            "RequestLoadDormantLaunchOwned",
                            "RequestRetryQuarantinedAwaitsLaunch",
                            "ResolveLoadSettledDeclared",
                            "ResolveRetrySettledDeclared",
                            "ReleaseHeldSettledDeclared",
                            "DestroyManagedLaunchOwned",
                        ])
                        .effects(&[
                            "LaunchDeclared",
                            "LaunchWaitEnded",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_declared_store_awaits_its_launch",
                            "a_store_that_is_gone_awaits_no_launch",
                            "a_store_whose_unload_is_admitted_awaits_no_launch",
                            "a_declared_store_is_never_gone",
                            "only_a_declared_store_that_is_not_loaded_is_vacant",
                            "only_a_persisted_store_waits_unloaded",
                        ]),
                ),
                scenario(
                    "mob_store_create_takes_the_id",
                    "mob_store_restore_lifecycle_machine.rs::a_create_takes_its_mobs_id_before_the_mob_is_built admits a create on the record the set files for it and on the declared record that holds no mob for the launch's create alone, refuses a create under a record that stands for a store or a mob the set knows and under one whose create is in flight, resolves a created mob into managed under the origin its create gives it, and frees the id of a create that ended without a mob",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestCreateDormant",
                            "RequestCreateDormantNotDeclared",
                            "RequestCreateDormantLaunch",
                            "RequestCreateDormantLaunchHoldsAMob",
                            "RequestCreateDormantLaunchOwned",
                            "RequestCreateLoading",
                            "RequestCreateManaged",
                            "RequestCreateUnloading",
                            "RequestCreateHeld",
                            "RequestCreateQuarantined",
                            "RequestCreateRetrying",
                            "RequestCreateGone",
                            "RequestCreateCreating",
                            "ResolveCreateCreated",
                            "ResolveCreateCreatedInMemory",
                            "ResolveCreateCreatedDeclared",
                            "ResolveCreateFailed",
                            "ResolveCreateFailedDeclared",
                            "ResolveCreateDormant",
                            "ResolveCreateLoading",
                            "ResolveCreateManaged",
                            "ResolveCreateUnloading",
                            "ResolveCreateHeld",
                            "ResolveCreateQuarantined",
                            "ResolveCreateRetrying",
                            "ResolveCreateGone",
                        ])
                        .effects(&[
                            "CreateAdmitted",
                            "CreateReleased",
                            "StoreRegistered",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_declared_store_that_is_not_loaded_is_vacant",
                            "a_mob_is_handed_out_exactly_while_managed",
                            "only_a_persisted_store_waits_unloaded",
                            "a_declared_store_is_never_gone",
                        ]),
                ),
                scenario(
                    "mob_store_create_only_on_a_record_that_stands_for_nothing",
                    "mob_store_restore_lifecycle_machine.rs::a_record_that_stands_for_a_store_refuses_a_create admits a create on the record filed for it, which has admitted nothing before, and refuses it, changing nothing, on a record a census listed, on one whose mob was loaded and unloaded again, and on one whose mob the set created and unloaded",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestCreateDormant",
                            "RequestCreateDormantKnown",
                            "CensusDormant",
                        ])
                        .effects(&[
                            "CreateAdmitted",
                            "StoreListed",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "a_record_that_stands_for_nothing_is_as_it_was_filed",
                        ]),
                ),
                scenario(
                    "mob_store_create_in_flight",
                    "mob_store_restore_lifecycle_machine.rs::nothing_else_moves_a_record_whose_create_is_in_flight refuses a census, a registration (a host's handle included), a declaration, a load, a re-attempt, an unload, a release and a destroy of a record whose create is in flight, each unchanged, and ends the wait for the launch once while the launch's create runs",
                    CoverageClaims::none()
                        .transitions(&[
                            "CensusCreating",
                            "RegisterCreating",
                            "DeclareCreating",
                            "EndLaunchWaitCreating",
                            "EndLaunchWaitCreatingNotAwaited",
                            "RequestLoadCreating",
                            "ResolveLoadCreating",
                            "RequestRetryCreating",
                            "ResolveRetryCreating",
                            "RequestUnloadCreating",
                            "ResolveUnloadCreating",
                            "ReleaseHeldCreating",
                            "DestroyCreating",
                        ])
                        .effects(&[
                            "LaunchWaitEnded",
                            "RequestRefused",
                        ]),
                ),
                scenario(
                    "mob_store_stop_of_a_mob_that_is_not_loaded",
                    "mob_store_restore_lifecycle_machine.rs::a_mob_that_is_not_loaded_keeps_its_stop_and_no_demand_loads_a_stopped_one keeps what the mob answered about its stop when its actor closed at an unload, takes a read of the stored stop only while dormant and unread, refuses a demand's load of a stopped mob and of one whose stop is unread while a lookup, a pass and the launch load it, and clears the stop in every step that leaves dormant and loading",
                    CoverageClaims::none()
                        .transitions(&[
                            "RequestLoadDormantDemand",
                            "RequestLoadDormantStopped",
                            "RequestLoadDormantStopUnread",
                            "ReadStopDormantStopped",
                            "ReadStopDormantNotStopped",
                            "ReadStopDormantKnown",
                            "ReadStopLoading",
                            "ReadStopManaged",
                            "ReadStopUnloading",
                            "ReadStopHeld",
                            "ReadStopQuarantined",
                            "ReadStopRetrying",
                            "ReadStopGone",
                            "ReadStopCreating",
                        ])
                        .effects(&[
                            "StopRead",
                            "LoadAdmitted",
                            "StoreUnloaded",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "only_a_store_that_is_not_loaded_knows_its_mobs_stop",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_mob_hosted_set_lifecycle_machine(),
            &[machine_anchor(
                "mob_hosted_set_lifecycle",
                "MobHostedSetLifecycleMachine",
                "crates/meerkat-mob/src/machines/mob_hosted_set_lifecycle.rs",
                "MobHostedSetLifecycleMachine owns the facts about a host's mob set as a whole, which no store's record can hold: how far the pass over the stores the host has from before came (not begun, begun and not finished, finished), whether a census of such stores is owed, whether the census is complete (a pass finished, or the host declared its own restore done), whether a host registered a handle of its own, and whether every mob of the host is known",
                CoverageClaims::none()
                    .transitions(&[
                        "ExpectCensusOwed",
                        "ExpectCensusOwedComplete",
                        "ExpectCensusNotOwed",
                        "ExpectCensusNotOwedHostInserts",
                        "ExpectCensusAttempted",
                        "ExpectCensusRestored",
                        "BeginPassFirst",
                        "BeginPassNoCensusOwed",
                        "BeginPassAgain",
                        "BeginPassRestored",
                        "FinishPassCompletesCensus",
                        "FinishPassCensusComplete",
                        "FinishPassUnrestored",
                        "FinishPassRestored",
                        "DeclareRestoredUnrestored",
                        "DeclareRestoredUnrestoredComplete",
                        "DeclareRestoredAttempted",
                        "DeclareRestoredAttemptedComplete",
                        "DeclareRestoredRestored",
                        "RegisterHostHandleUnrestored",
                        "RegisterHostHandleUnrestoredComplete",
                        "RegisterHostHandleAttempted",
                        "RegisterHostHandleAttemptedComplete",
                        "RegisterHostHandleRestored",
                    ])
                    .effects(&[
                        "CensusExpected",
                        "PassBegun",
                        "PassFinished",
                        "CensusCompleted",
                        "HostHandleNoted",
                        "RequestRefused",
                    ])
                    .invariants(&[
                        "a_restored_set_has_its_census",
                        "a_pass_is_begun_only_where_a_census_is_owed",
                        "all_mobs_are_known_exactly_when_none_can_still_turn_up",
                    ]),
            )],
            &[
                scenario(
                    "mob_hosted_set_census_owed",
                    "mob_hosted_set_lifecycle_machine.rs::whether_a_census_is_owed_is_said_before_the_first_pass says and unsays that the host has stores from before while no pass was begun, keeps every mob known exactly when none can still turn up, and refuses the word once a pass was begun",
                    CoverageClaims::none()
                        .transitions(&[
                            "ExpectCensusOwed",
                            "ExpectCensusOwedComplete",
                            "ExpectCensusNotOwed",
                            "ExpectCensusNotOwedHostInserts",
                            "ExpectCensusAttempted",
                            "ExpectCensusRestored",
                        ])
                        .effects(&[
                            "CensusExpected",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "all_mobs_are_known_exactly_when_none_can_still_turn_up",
                        ]),
                ),
                scenario(
                    "mob_hosted_set_pass",
                    "mob_hosted_set_lifecycle_machine.rs::a_pass_is_begun_over_stores_from_before_and_finishes_once names the first pass once, begins a pass again after one that did not finish, refuses a pass where no census is owed and after one finished, completes the census when a pass finishes, and refuses a finish with no pass begun",
                    CoverageClaims::none()
                        .transitions(&[
                            "BeginPassFirst",
                            "BeginPassNoCensusOwed",
                            "BeginPassAgain",
                            "BeginPassRestored",
                            "FinishPassCompletesCensus",
                            "FinishPassCensusComplete",
                            "FinishPassUnrestored",
                            "FinishPassRestored",
                        ])
                        .effects(&[
                            "PassBegun",
                            "PassFinished",
                            "CensusCompleted",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "a_restored_set_has_its_census",
                            "a_pass_is_begun_only_where_a_census_is_owed",
                        ]),
                ),
                scenario(
                    "mob_hosted_set_host_restores_itself",
                    "mob_hosted_set_lifecycle_machine.rs::a_host_that_inserts_its_own_handles_completes_the_set_by_its_word notes a host's handle in every phase and never forgets it, keeps the set incomplete from then until the census is complete, completes the census by the host's declaration in every phase, and refuses a second declaration",
                    CoverageClaims::none()
                        .transitions(&[
                            "DeclareRestoredUnrestored",
                            "DeclareRestoredUnrestoredComplete",
                            "DeclareRestoredAttempted",
                            "DeclareRestoredAttemptedComplete",
                            "DeclareRestoredRestored",
                            "RegisterHostHandleUnrestored",
                            "RegisterHostHandleUnrestoredComplete",
                            "RegisterHostHandleAttempted",
                            "RegisterHostHandleAttemptedComplete",
                            "RegisterHostHandleRestored",
                        ])
                        .effects(&[
                            "CensusCompleted",
                            "HostHandleNoted",
                            "RequestRefused",
                        ])
                        .invariants(&[
                            "all_mobs_are_known_exactly_when_none_can_still_turn_up",
                        ]),
                ),
            ],
        ),
        machine_manifest_from_schema(
            &dsl_forked_participant_lifecycle_machine(),
            &[machine_anchor(
                "forked_participant_lifecycle",
                "ForkedParticipantLifecycleMachine",
                "crates/meerkat-mob/src/machines/forked_participant_lifecycle.rs",
                "ForkedParticipantLifecycleMachine owns one source-owned capability record: reservation identity, durable fork activation identity, bounded single-holder attachment admission, revocation, expiry, and cleanup debt",
                CoverageClaims::none()
                    .transitions(&[
                        "ReserveEmpty",
                        "ReserveReservedReplay",
                        "ReserveReservedConflict",
                        "ReserveActivationFailedRetry",
                        "ReserveActivationFailedConflict",
                        "ActivateReserved",
                        "ActivateActiveReplay",
                        "FailActivationReserved",
                        "AttachActiveGrant",
                        "AttachActiveAlreadyReleased",
                        "AttachAttachedReplay",
                        "AttachAttachedAlreadyReleased",
                        "AttachAttachedBusy",
                        "ReleaseAttachedWithBudgetLeft",
                        "ReleaseAttachedExhausts",
                        "RevokeActive",
                        "RevokeAttached",
                        "ReleaseRevocationPending",
                        "ExpireActive",
                        "ExpireAttached",
                        "ReleaseExpiryPending",
                        "CompleteCleanupPendingDebtRevoked",
                        "CompleteCleanupReplayRevoked",
                    ])
                    .effects(&[
                        "CapabilityReserved",
                        "ReservationReplayed",
                        "ReservationRejected",
                        "ForkActivated",
                        "ForkActivationReplayed",
                        "ForkActivationFailed",
                        "AttachmentGranted",
                        "AttachmentGrantReplayed",
                        "AttachDenied",
                        "AttachmentReleased",
                        "CapabilityExhausted",
                        "CapabilityExpired",
                        "CapabilityRevoked",
                        "RevocationPendingRecorded",
                        "ExpiryPendingRecorded",
                        "CleanupCompleted",
                        "CleanupCompletionReplayed",
                    ])
                    .invariants(&[
                        "reserved_capability_has_positive_max_uses",
                        "use_count_within_max_uses",
                        "granted_attachments_match_use_count",
                        "active_holder_is_a_granted_attachment",
                        "attachment_only_while_attached",
                        "attached_phase_holds_one_attachment",
                        "terminal_capability_is_detached",
                        "cleanup_complete_requires_detached_terminal",
                        "deferred_cleanup_requires_attachment",
                        "empty_record_has_no_capability_facts",
                        "pre_activation_record_has_no_grants",
                        "usable_capability_has_fork_activation",
                    ]),
            )],
            &[
                scenario(
                    "forked_participant_reservation_and_activation_identity",
                    "A reservation binds one request fingerprint and a positive reuse budget, exact reserve replay converges, a conflicting fingerprint is a typed reject, and a create-failure keeps the SAME request retryable without letting a different request steal the identity",
                    CoverageClaims::none()
                        .transitions(&[
                            "ReserveEmpty",
                            "ReserveEmptyMalformed",
                            "ReserveReservedReplay",
                            "ReserveReservedConflict",
                            "ReserveActivationFailedRetry",
                            "ReserveActivationFailedConflict",
                            "ActivateReserved",
                            "ActivateReservedMismatch",
                            "ActivateActiveReplay",
                            "ActivateActiveConflict",
                            "ActivateActivationFailedRecovery",
                            "FailActivationReserved",
                            "FailActivationReplay",
                        ])
                        .effects(&[
                            "CapabilityReserved",
                            "ReservationReplayed",
                            "ReservationRejected",
                            "ForkActivated",
                            "ForkActivationReplayed",
                            "ForkActivationFailed",
                            "ForkActivationFailureReplayed",
                            "ActivationRejected",
                        ])
                        .invariants(&[
                            "reserved_capability_has_positive_max_uses",
                            "empty_record_has_no_capability_facts",
                            "pre_activation_record_has_no_grants",
                            "usable_capability_has_fork_activation",
                        ]),
                ),
                scenario(
                    "forked_participant_bounded_single_holder_attachment",
                    "An active capability admits one attachment at a time and increments the use count exactly once, exact attach replay returns the original grant without a second increment, a concurrent attachment is typed busy, an invalid authentication observation changes nothing, and the bounded reuse budget terminalizes to Exhausted on the release that spends it",
                    CoverageClaims::none()
                        .transitions(&[
                            "AttachActiveGrant",
                            "AttachActiveMalformed",
                            "AttachActiveExpired",
                            "AttachActiveAlreadyReleased",
                            "AttachActiveBudgetSpent",
                            "AttachAttachedReplay",
                            "AttachAttachedAlreadyReleased",
                            "AttachAttachedBusy",
                            "AttachAuthenticationInvalidActive",
                            "ReleaseAttachedWithBudgetLeft",
                            "ReleaseAttachedExhausts",
                            "ReleaseAttachmentMismatchAttached",
                            "ReleaseDuplicateWhileAttachedAttached",
                            "ReleaseDuplicateConvergesActive",
                            "ReleaseUnknownAttachmentReserved",
                        ])
                        .effects(&[
                            "AttachmentGranted",
                            "AttachmentGrantReplayed",
                            "AttachDenied",
                            "AttachmentReleased",
                            "ReleaseReplayed",
                            "ReleaseRejected",
                            "CapabilityExhausted",
                        ])
                        .invariants(&[
                            "use_count_within_max_uses",
                            "granted_attachments_match_use_count",
                            "active_holder_is_a_granted_attachment",
                            "attachment_only_while_attached",
                            "attached_phase_holds_one_attachment",
                            "terminal_capability_is_detached",
                        ]),
                ),
                scenario(
                    "forked_participant_revocation_expiry_and_cleanup_debt",
                    "Revocation and expiry terminalize a detached capability with cleanup debt, an attached capability instead records a typed pending-attached state whose debt becomes actionable only after the exact release, both observations converge on replay, and CompleteCleanup is admitted only for a terminal detached record that carries debt",
                    CoverageClaims::none()
                        .transitions(&[
                            "RevokeActive",
                            "RevokeReserved",
                            "RevokeAttached",
                            "RevokeExpiryPendingAttached",
                            "RevokeRevocationPendingReplay",
                            "RevokeRevokedReplay",
                            "RevokeAuthenticationInvalidActive",
                            "ReleaseRevocationPending",
                            "ExpireActive",
                            "ExpireAttached",
                            "ExpiryPendingReplay",
                            "ExpiryNotObservedActive",
                            "ReleaseExpiryPending",
                            "CompleteCleanupPendingDebtRevoked",
                            "CompleteCleanupReplayRevoked",
                            "CompleteCleanupWithoutDebtRevoked",
                            "CompleteCleanupWhileAttachedRevocationPendingAttached",
                            "CompleteCleanupNotTerminalActive",
                        ])
                        .effects(&[
                            "CapabilityRevoked",
                            "RevocationPendingRecorded",
                            "RevocationConverged",
                            "RevocationDenied",
                            "CapabilityExpired",
                            "ExpiryPendingRecorded",
                            "ExpiryObservationIgnored",
                            "CleanupCompleted",
                            "CleanupCompletionReplayed",
                            "CleanupCompletionRejected",
                        ])
                        .invariants(&[
                            "cleanup_complete_requires_detached_terminal",
                            "deferred_cleanup_requires_attachment",
                            "terminal_capability_is_detached",
                        ]),
                ),
            ],
        ),
    ]
}

pub fn canonical_composition_coverage_manifests() -> Vec<CompositionCoverageManifest> {
    vec![
        composition_manifest_from_schema(
            &meerkat_mob_seam_composition(),
            &[
                route_anchor(
                    "mob_meerkat_seam",
                    "binding_request_reaches_meerkat",
                    "crates/meerkat-mob/src/runtime/actor.rs",
                    "MobMachine to MeerkatMachine seam realization for binding requests, work submission, cancellation, lifecycle notices, terminal outcomes, and peer ingress",
                    CoverageClaims::none(),
                ),
                machine_anchor(
                    "meerkat_runtime_entry",
                    "MeerkatMachine",
                    "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
                    "MeerkatMachine command authority consuming runtime binding, admitted work, cancellation, lifecycle, terminal, and peer ingress seam traffic",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "binding_round_trip",
                    "mob runtime binding request becomes a Meerkat binding and feeds readiness back to Mob",
                    CoverageClaims::none(),
                ),
                scenario(
                    "work_round_trip",
                    "mob submits work into Meerkat and observes terminal work outcomes back across the seam",
                    CoverageClaims::none(),
                ),
                scenario(
                    "peer-ingress-and-cancellation",
                    "peer input admission and cancellation requests cross the MobMachine to MeerkatMachine seam with explicit lifecycle notice feedback",
                    CoverageClaims::none(),
                ),
            ],
        ),
        composition_manifest_from_schema(
            &job_runtime_delivery_composition(),
            &[
                route_anchor(
                    "job_outbox_projector",
                    "job_terminal_enters_runtime_inbox",
                    "crates/meerkat/src/job_delivery.rs",
                    "mechanical job outbox projector submits stable delivery identity into runtime-owned durable authority before acknowledging the job",
                    CoverageClaims::none().routes(&["job_terminal_enters_runtime_inbox"]),
                ),
                route_anchor(
                    "job_notification_outbox_projector",
                    "job_notification_enters_runtime_inbox",
                    "crates/meerkat/src/job_delivery.rs",
                    "mechanical notification outbox projection uses a job-scoped stable runtime delivery identity",
                    CoverageClaims::none().routes(&["job_notification_enters_runtime_inbox"]),
                ),
                route_anchor(
                    "runtime_delivery_inbox",
                    "runtime_delivery_commit_acknowledges_job_outbox",
                    "crates/meerkat-runtime/src/delivery_inbox.rs",
                    "generated runtime delivery commit and exact reuse provide the only acknowledgements accepted by the job projector",
                    CoverageClaims::none().routes(&[
                        "runtime_delivery_commit_acknowledges_job_outbox",
                        "runtime_delivery_reuse_acknowledges_job_outbox",
                    ]),
                ),
                route_anchor(
                    "job_runtime_delivery_schema",
                    "runtime_delivery_reuse_acknowledges_job_outbox",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal enqueued two-store job and runtime delivery composition",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "runtime-delivery-first-commit",
                    "terminal job outbox commit enters runtime delivery authority and is acknowledged only after the durable runtime insert",
                    CoverageClaims::none().routes(&[
                        "job_terminal_enters_runtime_inbox",
                        "runtime_delivery_commit_acknowledges_job_outbox",
                    ]),
                ),
                scenario(
                    "runtime-delivery-notification-commit",
                    "nonterminal job notification enters runtime delivery authority and is acknowledged only after the durable runtime insert",
                    CoverageClaims::none().routes(&[
                        "job_notification_enters_runtime_inbox",
                        "runtime_delivery_commit_acknowledges_job_outbox",
                    ]),
                ),
                scenario(
                    "runtime-delivery-crash-retry-reuse",
                    "crash after runtime insert but before job acknowledgement reuses the original runtime sequence and then acknowledges once",
                    CoverageClaims::none().routes(&[
                        "job_terminal_enters_runtime_inbox",
                        "runtime_delivery_reuse_acknowledges_job_outbox",
                    ]),
                ),
            ],
        ),
        composition_manifest_from_schema(
            &schedule_bundle_composition(),
            &[
                route_anchor(
                    "schedule_service",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-schedule/src/service.rs",
                    "schedule service precursor for revision supersession, rolling planning, occurrence materialization, pause resume, and delete lifecycle routing",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "schedule_store",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-schedule/src/store.rs",
                    "schedule store contract precursor for transactional claim, supersede persistence, occurrence progress, and revision-aware planning cursor updates",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "schedule_bundle_schema",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal schedule bundle composition",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "revision-supersede-route",
                    "revision-affecting schedule updates (including deletion) supersede all outstanding nonterminal occurrences of the schedule from older revisions at commit time, including overdue Pending and in-flight Claimed/Dispatching/AwaitingCompletion, through typed occurrence Supersede and reciprocal OccurrencesSuperseded -> ConfirmOccurrencesSuperseded acknowledgement; supersession does not promise cancellation of already-dispatched external work",
                    CoverageClaims::none(),
                ),
                scenario(
                    "pause-resume-without-revision",
                    "pause and resume leave schedule revision unchanged while preserving typed ownership",
                    CoverageClaims::none(),
                ),
                scenario(
                    "rolling-planning-occurrence-materialization",
                    "rolling planning records a planning window and materializes or supersedes pending occurrences through revision-aware schedule routes",
                    CoverageClaims::none(),
                ),
            ],
        ),
        composition_manifest_from_schema(
            &schedule_runtime_bundle_composition(),
            &[
                route_anchor(
                    "schedule_driver",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-schedule/src/driver.rs",
                    "mechanical scheduler driver precursor for runtime-target claim, revision supersede, handoff, lease expiry, delivery failure, and completion feedback",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "runtime_delivery_precursor",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-rpc/src/session_runtime.rs",
                    "runtime-owned prompt/event delivery precursor that scheduling must hand off into for dispatch, completion, failure, and lease recovery",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "schedule_runtime_bundle_schema",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal schedule runtime bundle composition",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "runtime-delivery-feedback",
                    "DispatchToRuntime is realized by runtime-owned delivery and closed by typed completion feedback",
                    CoverageClaims::none(),
                ),
                scenario(
                    "runtime-lease-expiry",
                    "runtime owner fairness still allows lease expiry to return a stuck occurrence to claimable",
                    CoverageClaims::none(),
                ),
                scenario(
                    "runtime-revision-supersede",
                    "schedule revision supersede enters occurrence authority before runtime handoff so stale pending work is cancelled explicitly",
                    CoverageClaims::none()
                        .routes(&["revision_supersede_enters_occurrence_authority"]),
                ),
            ],
        ),
        composition_manifest_from_schema(
            &schedule_mob_bundle_composition(),
            &[
                route_anchor(
                    "schedule_driver",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-schedule/src/driver.rs",
                    "mechanical scheduler driver precursor for mob-target claim, revision supersede, handoff, lease expiry, delivery failure, and completion feedback",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "mob_delivery_precursor",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-mob-mcp/src/lib.rs",
                    "mob-owned action delivery precursor that scheduling must hand off into for dispatch, completion, target materialization failure, and lease recovery",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "schedule_mob_bundle_schema",
                    "revision_supersede_enters_occurrence_authority",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal schedule mob bundle composition",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "mob-delivery-feedback",
                    "DispatchToMob is realized by mob-owned delivery and closed by typed completion feedback",
                    CoverageClaims::none(),
                ),
                scenario(
                    "materialization-failure-classification",
                    "mob-side delivery failure preserves explicit TargetMaterializationFailed classification",
                    CoverageClaims::none(),
                ),
                scenario(
                    "mob-revision-supersede",
                    "schedule revision supersede enters occurrence authority before mob handoff so stale pending work is cancelled explicitly",
                    CoverageClaims::none()
                        .routes(&["revision_supersede_enters_occurrence_authority"]),
                ),
            ],
        ),
        composition_manifest_from_schema(
            &adaptive_mob_bundle_composition(),
            &[
                machine_anchor(
                    "adaptive_mob_bundle_kernel",
                    "MobMachine",
                    "crates/meerkat-mob/src/runtime/handle.rs",
                    "adaptive Mobpack control mob owns the adaptive run kernel while layer mobs publish terminal classifications through the driver seam",
                    CoverageClaims::none(),
                ),
                machine_anchor(
                    "adaptive_mob_bundle_driver",
                    "MobMachine",
                    "crates/meerkat-mob/src/generated/adaptive_mob_bundle.rs",
                    "generated adaptive bundle driver watches layer terminal classification and dispatches typed terminal feedback into the control mob adaptive kernel",
                    CoverageClaims::none(),
                ),
            ],
            &[scenario(
                "layer-terminal-feedback",
                "a terminal child layer mob is observed by the adaptive bundle driver and fed back to the control mob adaptive kernel without a direct static route",
                CoverageClaims::none(),
            )],
        ),
        composition_manifest_from_schema(
            &auth_lease_bundle_composition(),
            &[
                machine_anchor(
                    "auth_lease_handle",
                    "AuthMachine",
                    "crates/meerkat-runtime/src/handles/auth_lease.rs",
                    "runtime auth lease owner consumes canonical AuthMachine lifecycle acquire, refresh, reauth, release, wake, and publication events",
                    CoverageClaims::none(),
                ),
                machine_anchor(
                    "auth_lease_bundle_schema",
                    "AuthMachine",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal AuthMachine lifecycle publication handoff composition",
                    CoverageClaims::none(),
                ),
            ],
            &[scenario(
                "auth-lease-lifecycle-publication",
                "AuthMachine acquire, refresh, reauth, release, wake, and lifecycle transitions publish through the explicit auth lease handoff protocol",
                CoverageClaims::none(),
            )],
        ),
        composition_manifest_from_schema(
            &workgraph_attention_bundle_composition(),
            &[
                route_anchor(
                    "workgraph_attention_service_close",
                    "work_item_close_stops_attention",
                    "crates/meerkat-workgraph/src/service.rs",
                    "WorkGraph service close path realizes the canonical WorkGraph Closed to WorkAttention Stop route with an atomic item-and-attention CAS update",
                    CoverageClaims::none(),
                ),
                route_anchor(
                    "workgraph_attention_bundle_schema",
                    "work_item_close_stops_attention",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal WorkGraph item closure to WorkAttention stop composition",
                    CoverageClaims::none(),
                ),
            ],
            &[scenario(
                "close-stops-attention",
                "terminal WorkGraph item closure routes to WorkAttention Stop so live goal attention bindings cannot survive their target item",
                CoverageClaims::none().routes(&["work_item_close_stops_attention"]),
            )],
        ),
        composition_manifest_from_schema(
            &workgraph_flow_bundle_composition(),
            &[
                machine_anchor(
                    "workgraph_flow_bridge_owner",
                    "WorkExecutionLifecycleMachine",
                    "crates/meerkat-mob/src/workgraph_flow.rs",
                    "mechanical Mob composition facade realizes generated WorkExecution launch, evidence, and closure obligations and returns typed feedback",
                    CoverageClaims::none(),
                ),
                machine_anchor(
                    "workgraph_flow_bundle_schema",
                    "WorkExecutionLifecycleMachine",
                    "crates/meerkat-machine-schema/src/catalog/compositions.rs",
                    "formal WorkExecution lifecycle handoff composition for Mob Flow attempts",
                    CoverageClaims::none(),
                ),
            ],
            &[
                scenario(
                    "flow-launch-feedback",
                    "a durable WorkExecution launch obligation is realized by Mob and closed only by typed started, observed, uncertain, or failed feedback",
                    CoverageClaims::none(),
                ),
                scenario(
                    "flow-terminal-evidence-feedback",
                    "successful, failed, and canceled Flow outcomes project idempotent evidence before their corresponding typed feedback advances WorkExecution",
                    CoverageClaims::none(),
                ),
                scenario(
                    "work-closure-feedback",
                    "successful evidence requests WorkGraph closure and records either typed closure confirmation or policy refusal",
                    CoverageClaims::none(),
                ),
            ],
        ),
    ]
}

fn machine_manifest_from_schema(
    schema: &MachineSchema,
    code_anchors: &[CoverageAnchor],
    scenarios: &[ScenarioCoverage],
) -> MachineCoverageManifest {
    MachineCoverageManifest {
        machine: schema.machine.clone(),
        code_anchors: code_anchors.to_vec(),
        scenarios: scenarios.to_vec(),
        transition_coverage: schema
            .transitions
            .iter()
            .map(|transition| {
                claimed_entry(
                    transition.name.as_str(),
                    code_anchors,
                    scenarios,
                    |claims, name| claims.claims_transition(name),
                )
            })
            .collect(),
        effect_coverage: schema
            .effects
            .variants
            .iter()
            .map(|effect| {
                claimed_entry(
                    effect.name.as_str(),
                    code_anchors,
                    scenarios,
                    |claims, name| claims.claims_effect(name),
                )
            })
            .collect(),
        invariant_coverage: schema
            .invariants
            .iter()
            .map(|invariant| {
                claimed_entry(&invariant.name, code_anchors, scenarios, |claims, name| {
                    claims.claims_invariant(name)
                })
            })
            .collect(),
    }
}

fn composition_manifest_from_schema(
    schema: &CompositionSchema,
    code_anchors: &[CoverageAnchor],
    scenarios: &[ScenarioCoverage],
) -> CompositionCoverageManifest {
    CompositionCoverageManifest {
        composition: schema.name.clone(),
        code_anchors: code_anchors.to_vec(),
        scenarios: scenarios.to_vec(),
        route_coverage: schema
            .routes
            .iter()
            .map(|route| {
                claimed_entry(
                    route.name.as_str(),
                    code_anchors,
                    scenarios,
                    |claims, name| claims.claims_route(name),
                )
            })
            .collect(),
        scheduler_rule_coverage: schema
            .scheduler_rules
            .iter()
            .map(|rule| {
                claimed_entry(
                    &scheduler_rule_coverage_name(rule),
                    code_anchors,
                    scenarios,
                    |claims, name| claims.claims_scheduler_rule(name),
                )
            })
            .collect(),
        invariant_coverage: schema
            .invariants
            .iter()
            .map(|invariant| {
                claimed_entry(&invariant.name, code_anchors, scenarios, |claims, name| {
                    claims.claims_invariant(name)
                })
            })
            .collect(),
    }
}

/// Build one semantic coverage entry from the explicit typed claims: the
/// element is attributed to exactly the anchors/scenarios that claim it.
/// An element nothing claims is honestly UNCLAIMED (empty id lists).
fn claimed_entry(
    name: &str,
    anchors: &[CoverageAnchor],
    scenarios: &[ScenarioCoverage],
    claimed_by: impl Fn(&CoverageClaims, &str) -> bool,
) -> SemanticCoverageEntry {
    SemanticCoverageEntry {
        name: name.to_owned(),
        anchor_ids: anchors
            .iter()
            .filter(|anchor| claimed_by(&anchor.claims, name))
            .map(|anchor| anchor.id.clone())
            .collect(),
        scenario_ids: scenarios
            .iter()
            .filter(|scenario| claimed_by(&scenario.claims, name))
            .map(|scenario| scenario.id.clone())
            .collect(),
    }
}

/// Construct an anchor whose schema target is a canonical machine.
///
/// `machine` must name a machine in the canonical schema set; the `xtask`
/// coverage validator resolves it (and every element claim) and fails closed
/// otherwise.
fn machine_anchor(
    id: &str,
    machine: &str,
    symbol: &str,
    note: &str,
    claims: CoverageClaims,
) -> CoverageAnchor {
    CoverageAnchor {
        id: id.into(),
        symbol: SymbolRef::parse(symbol).expect("portable coverage anchor path"),
        target: CoverageSchemaTarget::Machine(
            MachineId::parse(machine).expect("valid machine slug"),
        ),
        note: note.into(),
        claims,
    }
}

/// Construct an anchor whose schema target is a declared composition route.
///
/// `route` must name a route declared by the owning composition; the `xtask`
/// coverage validator resolves it (and every element claim) and fails closed
/// otherwise.
fn route_anchor(
    id: &str,
    route: &str,
    symbol: &str,
    note: &str,
    claims: CoverageClaims,
) -> CoverageAnchor {
    CoverageAnchor {
        id: id.into(),
        symbol: SymbolRef::parse(symbol).expect("portable coverage anchor path"),
        target: CoverageSchemaTarget::Route(RouteId::parse(route).expect("valid route slug")),
        note: note.into(),
        claims,
    }
}

fn scenario(id: &str, summary: &str, claims: CoverageClaims) -> ScenarioCoverage {
    ScenarioCoverage {
        id: id.into(),
        summary: summary.into(),
        claims,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claimed_entry_attributes_exactly_the_declared_claims() {
        // Attribution is the explicit typed claim binding — never note prose.
        let anchors = vec![
            machine_anchor(
                "claiming_anchor",
                "MeerkatMachine",
                "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
                "prose mentioning register session everywhere",
                CoverageClaims::none().transitions(&["RegisterSession"]),
            ),
            machine_anchor(
                "non_claiming_anchor",
                "MeerkatMachine",
                "crates/meerkat/src/meerkat_machine.rs",
                "prose also mentioning register session",
                CoverageClaims::none(),
            ),
        ];
        let scenarios = vec![scenario(
            "claiming_scenario",
            "summary irrelevant to attribution",
            CoverageClaims::none().transitions(&["RegisterSession"]),
        )];

        let entry = claimed_entry("RegisterSession", &anchors, &scenarios, |claims, name| {
            claims.claims_transition(name)
        });
        assert_eq!(entry.anchor_ids, vec!["claiming_anchor".to_owned()]);
        assert_eq!(entry.scenario_ids, vec!["claiming_scenario".to_owned()]);

        // An element nothing claims is honestly UNCLAIMED — note prose that
        // happens to mention it attributes nothing.
        let unclaimed = claimed_entry(
            "RegisterRealtimeEndpoint",
            &anchors,
            &scenarios,
            |claims, name| claims.claims_transition(name),
        );
        assert!(unclaimed.anchor_ids.is_empty());
        assert!(unclaimed.scenario_ids.is_empty());
    }

    #[test]
    fn canonical_manifests_construct_with_typed_claims() {
        // The canonical manifests must still build; unclaimed entries are
        // permitted, claims of nonexistent elements are rejected by the
        // xtask coverage gate.
        let manifests = canonical_machine_coverage_manifests();
        assert!(!manifests.is_empty());
        let compositions = canonical_composition_coverage_manifests();
        assert!(!compositions.is_empty());
    }
}
