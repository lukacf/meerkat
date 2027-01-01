//! The source row over the write doors of the generated session authority.
//!
//! The quiescence counter is only as good as the list of lines that bump it.
//! This row reads the crate's shipped Rust source and finds every call of a
//! write door of the generated `MeerkatMachine` authority:
//!
//! - `MeerkatMachineMutator::apply(`
//! - `.apply_signal(`, `.apply_signal_with_effects(`, `.apply_signal_and_sample(`
//! - `.restore_snapshot(`
//! - `commit_prepared_authority` (never allowed on shipped code)
//!
//! Each call must be inside the counted helper module
//! (`session_quiescence/doors.rs`), or be listed here with ONE of exactly two
//! reasons:
//!
//! - `StaticVariant(X)`: the door's argument is statically the one variant
//!   `X`, spelled in the call itself, and `X` is none of the 17 triggers that
//!   open or close a run and none of the inputs that write another fact the
//!   quiescence read samples;
//! - `LocalAuthority(why)`: the authority is a local value that is never
//!   shared (a preview, a scratch authority from `new`, `fork` or
//!   `recover_from_state`). The supervisor recovery of
//!   `meerkat_machine/dsl_authority.rs`, which is handed the authority a
//!   cold registration is still building, is not listed: its doors are
//!   counted, on a counter its caller passes.
//!
//! A third list, [`HANDLE_WRAPPER_CALLS`], is not an allowlist reason: it
//! names the lines that match the signal patterns because they call a public
//! method of `HandleDslAuthority` of the same name. Those are calls of a
//! counting wrapper, not of a door; a second row checks that the wrapper's
//! own door lines are counted.
//!
//! The row finds a door by its spelled path. So it also refuses, with file
//! and line, any shipped `use` that brings the generated mutator trait into
//! scope, renamed or not (see [`mutator_trait_scope_failures`]): with the
//! trait in scope a door can be called as a method (`authority.apply(input)`)
//! or under another name, and the spelled pattern matches neither.
//!
//! A new, moved or reshaped door line fails the row until it is classified.
//! Entries are keyed by file, the trimmed text of the line, and its
//! occurrence index among the door lines of that text in the file, never by
//! a line number. Test code is skipped by its attribute spans (`#[cfg(test)]`,
//! `#[cfg(all(test, ..))]`, `#[test]`, a test attribute on an out-of-line
//! module), not by position: test modules sit mid-file in this crate. Code
//! behind `feature = "test-support"` is not test code and is scanned.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The one file of shipped code that may call a door on a shared authority.
const HELPER_MODULE: &str = "session_quiescence/doors.rs";

/// The 17 triggers under which a transition of the session machine assigns
/// `current_run_id` or moves the phase to or from `Running` (the second
/// enumeration of run open and close, from the machine's DSL).
const RUN_TRIGGERS: &[&str] = &[
    // open
    "Prepare",
    "DrainQueuedRun",
    "StartConversationRun",
    "StartImmediateAppend",
    // close
    "UnregisterSession",
    "Reset",
    "StopRuntimeExecutor",
    "RuntimeExecutorExited",
    "Destroy",
    "CloseStandaloneTurn",
    "ServiceTurnCommitted",
    "Commit",
    "Fail",
    "CancelRun",
    "RollbackRun",
    "SuspendRunForStop",
    "Recycle",
];

/// Inputs whose transitions write a fact the quiescence read samples besides
/// the run and the phase: `input_phases`, `input_terminal_kind` (the active
/// inputs), `live_active_channel_by_session` (the open live channel),
/// `live_close_settlement_deferred_channels` (the deferred live-close
/// settlement), and `live_close_replay_running_channels` with
/// `live_close_replay_outcome_by_channel` and
/// `live_close_replay_subject_channel` (the replay a close detaches).
/// Read from the `update` blocks of the session machine's DSL
/// (`crates/meerkat-machine-schema/src/catalog/dsl/meerkat_machine.rs`). A
/// line that applies one of these statically is a counted line, never a
/// listed one.
const SAMPLED_FACT_WRITERS: &[&str] = &[
    "AbandonInput",
    "AbandonQueuedInput",
    "ArchiveTerminalInput",
    "CoalesceInput",
    "ConsumeInput",
    "ConsumeOnAccept",
    "JoinLiveBoundaryDurableAppend",
    "MarkApplied",
    "MarkAppliedPendingConsumption",
    "QueueAccepted",
    "RecoverInputLifecycle",
    "ReplayAppliedRunContributor",
    "ResolveLiveBoundaryDurableAppendJoin",
    "ResolveStagedRollback",
    "ResolveUnstageableQueuedInput",
    "RollbackStaged",
    "StageForRun",
    "SteerAccepted",
    "SupersedeInput",
    "AbandonLiveOpenAdmission",
    "RecordLiveCloseClosed",
    "ResolveLiveOpenAdmission",
    // `live_close_settlement_deferred_channels` (the deferred live-close
    // settlement).
    "DeferLiveCloseSettlement",
    "ResolveLiveCloseSettlement",
    // `live_close_replay_running_channels`,
    // `live_close_replay_outcome_by_channel` and
    // `live_close_replay_subject_channel` (the replay a close detaches).
    // `ResolveLiveOpenAdmission`, above, writes the subject channel.
    "BeginLiveCloseReplay",
    "EndLiveCloseReplay",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// "static variant: X".
    StaticVariant(&'static str),
    /// "local authority value that is never shared", with what the value is.
    LocalAuthority(&'static str),
}

#[derive(Debug, Clone, Copy)]
struct Listed {
    file: &'static str,
    line: &'static str,
    occurrence: usize,
    reason: Reason,
}

const fn listed(
    file: &'static str,
    line: &'static str,
    occurrence: usize,
    reason: Reason,
) -> Listed {
    Listed {
        file,
        line,
        occurrence,
        reason,
    }
}

// The lists. Keyed by file, the trimmed text of the door line, and its
// occurrence index among the door lines of that text in the file (0 is the
// first). No line numbers: a moved line keeps its entry, a new or reshaped one
// fails the row.
const ALLOWLIST: &[Listed] = &[
    // Local authority values: previews and scratch authorities.
    listed(
        "driver/ephemeral.rs",
        "mm_dsl::MeerkatMachineMutator::apply(&mut preview, input)",
        0,
        Reason::LocalAuthority(
            "dsl_preview: a fork of the shared authority, or a copy recovered from its state",
        ),
    ),
    listed(
        "handles/mod.rs",
        "preview.restore_snapshot(expected.clone());",
        0,
        Reason::LocalAuthority(
            "preview_input: a fresh authority restored from a snapshot of the shared one",
        ),
    ),
    listed(
        "handles/mod.rs",
        "mm_dsl::MeerkatMachineMutator::apply(&mut preview, input.clone())",
        0,
        Reason::LocalAuthority(
            "preview_input: a fresh authority restored from a snapshot of the shared one",
        ),
    ),
    listed(
        "handles/turn_state.rs",
        "let Ok(transition) = mm_dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority(
            "classify_turn_terminal: an authority recovered from a copied state",
        ),
    ),
    listed(
        "interrupt_public_result.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority("a fresh authority for one classification"),
    ),
    listed(
        "lib.rs",
        "let transition = meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority("a fresh initialized authority for one classification"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut preview, input.clone())",
        0,
        Reason::LocalAuthority("a preview recovered from a copy of the session authority's state"),
    ),
    listed(
        "meerkat_machine/dispatch_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority("a preview recovered from a copied authority state"),
    ),
    listed(
        "meerkat_machine/dispatch_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::LocalAuthority("a preview recovered from a copied authority state"),
    ),
    listed(
        "meerkat_machine/dispatch_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::LocalAuthority("a preview recovered from a copied authority state"),
    ),
    listed(
        "meerkat_machine/dispatch_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::LocalAuthority("a preview recovered from a copy of the session authority's state"),
    ),
    listed(
        "meerkat_machine/dispatch_ingress.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority(
            "projection_authority: a fresh authority only classifies build release ingress",
        ),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut preview, input)",
        0,
        Reason::LocalAuthority("a preview recovered from a copy of the driver authority's state"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::LocalAuthority(
            "the commit preview: recovered from a copy of the driver authority's state",
        ),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::LocalAuthority(
            "the commit preview: recovered from a copy of the driver authority's state",
        ),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority("a fresh authority for one recovery classification"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::LocalAuthority("a fresh authority for one recovery classification"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::LocalAuthority("a fresh authority for one recovery classification"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::LocalAuthority("a fresh authority for one recovery classification"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        4,
        Reason::LocalAuthority("a fresh authority for one recovery classification"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let effects = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut preview, input)",
        0,
        Reason::LocalAuthority("a preview recovered from a copy of the driver authority's state"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "mm::MeerkatMachineMutator::apply(&mut preview, receipt_commit_input.clone())",
        0,
        Reason::LocalAuthority("a preview recovered from a copy of the driver authority's state"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        4,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        5,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        6,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "let transition = dsl::MeerkatMachineMutator::apply(",
        7,
        Reason::LocalAuthority("projection_authority: a fresh authority for one classification"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "dsl::MeerkatMachineMutator::apply(&mut preview, input)",
        0,
        Reason::LocalAuthority("preview_dsl_input_on_authority: a preview taken by value"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::LocalAuthority(
            "recycle_refused_for_marked_run: a fork of the session authority, applied to and dropped",
        ),
    ),
    listed(
        "mob_operator_authority.rs",
        "dsl::MeerkatMachineMutator::apply(authority, input)",
        0,
        Reason::LocalAuthority(
            "apply: private to its file; every caller there builds its own authority (fresh_authority, authority_from_context), never a session's",
        ),
    ),
    listed(
        "ops_lifecycle.rs",
        "mm_dsl::MeerkatMachineMutator::apply(&mut authority, input).map_err(|err| {",
        0,
        Reason::LocalAuthority("apply_stateless_classifier: a fresh initialized authority"),
    ),
    listed(
        "policy_table.rs",
        "let transition = mm_dsl::MeerkatMachineMutator::apply(authority, question).map_err(|err| {",
        0,
        Reason::LocalAuthority(
            "projection_authority: a scratch authority for one admission projection",
        ),
    ),
    listed(
        "policy_table.rs",
        "mm_dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::LocalAuthority(
            "projection_authority: a scratch authority for one admission projection",
        ),
    ),
    listed(
        "recovery.rs",
        "let transition = mm_dsl::MeerkatMachineMutator::apply(&mut authority, authorization)",
        0,
        Reason::LocalAuthority(
            "a fresh registered authority without a runtime entry, for one durable-tail authorization",
        ),
    ),
    listed(
        "recovery.rs",
        "let transition = mm_dsl::MeerkatMachineMutator::apply(authority, request)",
        0,
        Reason::LocalAuthority(
            "the recovery drive's fresh authority selects an operator route for the exact candidate",
        ),
    ),
    listed(
        "recovery.rs",
        "let transition = mm_dsl::MeerkatMachineMutator::apply(authority, row)",
        0,
        Reason::LocalAuthority(
            "the recovery drive's fresh authority judges each operator input before authorization",
        ),
    ),
    // Static variants: the door's argument is the one variant named, spelled in the
    // call, and it is none of the run triggers and none of the sampled-fact
    // writers.
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("PublishLocalEndpoint"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::StaticVariant("ResolveSupervisorBindAdmission"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::StaticVariant("ResolveSupervisorBindMaterialAdmission"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::StaticVariant("ResolveSupervisorAuthorizeAdmission"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        4,
        Reason::StaticVariant("ResolveSupervisorBridgeCommandAdmission"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "let effects = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("ResolveSupervisorCleanupCommandAdmission"),
    ),
    listed(
        "meerkat_machine/comms_drain.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        5,
        Reason::StaticVariant("PublishLocalEndpoint"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "mm::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("RecoverInputCompletionBoundary"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("ResumeRun"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::StaticVariant("RunCompleted"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        4,
        Reason::StaticVariant("RunFailed"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        5,
        Reason::StaticVariant("RunCancelled"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        6,
        Reason::StaticVariant("RecoverRuntimeCompletionResultCorrelation"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = mm::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("ClassifyTerminalCompletionCorrelation"),
    ),
    listed(
        "meerkat_machine/driver.rs",
        "let transition = mm::MeerkatMachineMutator::apply(",
        1,
        Reason::StaticVariant("ResolveCheckpointCompletionResult"),
    ),
    listed(
        "meerkat_machine/dsl_authority.rs",
        ".apply_signal(mm_dsl::MeerkatMachineSignal::Initialize)",
        0,
        Reason::StaticVariant("Initialize"),
    ),
    listed(
        "meerkat_machine/dsl_authority.rs",
        "mm_dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("RegisterSession"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("HydrateSessionLlmState"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::StaticVariant("SetModelRoutingBaseline"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::StaticVariant("AbortCancelAfterBoundaryDispatch"),
    ),
    listed(
        "meerkat_machine/mod.rs",
        "dsl::MeerkatMachineMutator::apply(",
        4,
        Reason::StaticVariant("ClaimCompositionResidency"),
    ),
    listed(
        "meerkat_machine/session_management.rs",
        "crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("RegisterSession"),
    ),
    listed(
        "meerkat_machine/session_management.rs",
        "dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("HoldRunStarts"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        0,
        Reason::StaticVariant("ReplaceVisibilityState"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        1,
        Reason::StaticVariant("StageVisibilityFilter"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        2,
        Reason::StaticVariant("StageDeferredNames"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        3,
        Reason::StaticVariant("RequestDeferredTools"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        4,
        Reason::StaticVariant("ReplaceDeferredToolAuthorityCatalog"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        5,
        Reason::StaticVariant("ReplaceFilterToolAuthorityCatalog"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        6,
        Reason::StaticVariant("SetTurnToolOverlay"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        7,
        Reason::StaticVariant("ClearTurnToolOverlay"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        8,
        Reason::StaticVariant("ReplaceToolGrantGate"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        9,
        Reason::StaticVariant("ExtendToolGrantGate"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        10,
        Reason::StaticVariant("ApplyToolGrantOpenSet"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        11,
        Reason::StaticVariant("CommitVisibilityFilter"),
    ),
    listed(
        "meerkat_machine/visibility.rs",
        "super::dsl::MeerkatMachineMutator::apply(",
        12,
        Reason::StaticVariant("CommitDeferredNames"),
    ),
];

// Lines that match the signal patterns because they call a public method of
// `HandleDslAuthority` of the same name (`apply_signal`,
// `apply_signal_with_effects`): a counting wrapper, not a door.
const HANDLE_WRAPPER_CALLS: &[(&str, &str, usize)] = &[
    ("handles/comms_drain.rs", "self.dsl.apply_signal(", 0),
    ("handles/external_tool_surface.rs", "dsl.apply_signal(", 0),
    (
        "handles/mod.rs",
        "self.apply_signal_with_effects(signal, context).map(|_| ())",
        0,
    ),
    (
        "handles/peer_comms.rs",
        ".apply_signal_with_effects(external_envelope_signal(&facts)?, context)?;",
        0,
    ),
    (
        "handles/peer_comms.rs",
        "let effects = self.dsl.apply_signal_with_effects(",
        0,
    ),
    (
        "handles/peer_comms.rs",
        "let effects = self.dsl.apply_signal_with_effects(",
        1,
    ),
    (
        "handles/peer_interaction.rs",
        "let effects = self.dsl.apply_signal_with_effects(",
        0,
    ),
    (
        "handles/peer_interaction.rs",
        "let effects = self.dsl.apply_signal_with_effects(",
        1,
    ),
    (
        "handles/peer_interaction.rs",
        "let effects = self.dsl.apply_signal_with_effects(",
        2,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DoorKind {
    Apply,
    Signal,
    Restore,
    PreparedCommit,
}

fn door_kind(line: &str) -> Option<DoorKind> {
    if line.contains("commit_prepared_authority") {
        return Some(DoorKind::PreparedCommit);
    }
    if line.contains("MeerkatMachineMutator::apply(") {
        return Some(DoorKind::Apply);
    }
    if line.contains(".apply_signal(")
        || line.contains(".apply_signal_with_effects(")
        || line.contains(".apply_signal_and_sample(")
    {
        return Some(DoorKind::Signal);
    }
    if line.contains(".restore_snapshot(") {
        return Some(DoorKind::Restore);
    }
    None
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The code part of a line: everything before a `//` that is not inside a
/// string literal. Good enough for delimiter counting on rustfmt output.
fn code_part(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if in_string => index += 1,
            b'"' => in_string = !in_string,
            b'/' if !in_string && bytes.get(index + 1) == Some(&b'/') => return &line[..index],
            _ => {}
        }
        index += 1;
    }
    line
}

fn delimiter_balance(line: &str) -> i64 {
    let mut balance = 0_i64;
    let mut in_string = false;
    let mut previous = '\0';
    let code = code_part(line);
    let chars: Vec<char> = code.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if in_string {
            if c == '\\' {
                index += 1;
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
        } else if c == '\'' {
            // A char literal such as '{' or '\'': skip it. A lifetime has no
            // closing quote two or three characters on.
            if chars.get(index + 1) == Some(&'\\') && chars.get(index + 3) == Some(&'\'') {
                index += 3;
            } else if chars.get(index + 2) == Some(&'\'') {
                index += 2;
            }
        } else if matches!(c, '{' | '(' | '[') {
            balance += 1;
        } else if matches!(c, '}' | ')' | ']') {
            balance -= 1;
        }
        previous = c;
        index += 1;
    }
    let _ = previous;
    balance
}

/// Whether one whole attribute (whitespace removed) marks test-only code.
fn is_test_attribute(attribute: &str) -> bool {
    let text: String = attribute.chars().filter(|c| !c.is_whitespace()).collect();
    if text == "#[test]"
        || text.starts_with("#[tokio::test")
        || text.starts_with("#[crate::tokio::test")
    {
        return true;
    }
    let Some(inner) = text
        .strip_prefix("#[cfg(")
        .and_then(|rest| rest.strip_suffix(")]"))
    else {
        return false;
    };
    if inner == "test" {
        return true;
    }
    let Some(all) = inner
        .strip_prefix("all(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    // `test` as a direct conjunct of the top-level `all(..)`.
    let mut depth = 0_i64;
    let mut start = 0;
    let mut conjuncts = Vec::new();
    for (index, c) in all.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                conjuncts.push(&all[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    conjuncts.push(&all[start..]);
    conjuncts.contains(&"test")
}

/// One attribute group in front of an item: the attributes (each whole, even
/// when it spans lines), the first line of the group and the item's line.
struct AttributeGroup {
    first_line: usize,
    item_line: usize,
    attributes: Vec<String>,
}

fn attribute_group_at(lines: &[String], start: usize) -> Option<AttributeGroup> {
    if !lines[start].trim_start().starts_with("#[") {
        return None;
    }
    let mut attributes = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let trimmed = lines[index].trim_start();
        if trimmed.starts_with("#[") {
            let mut text = String::new();
            let mut balance = 0_i64;
            loop {
                let line = &lines[index];
                text.push_str(line.trim());
                balance += delimiter_balance(line);
                index += 1;
                if balance <= 0 || index >= lines.len() {
                    break;
                }
            }
            // An attribute written in front of its item on one line.
            if let Some(end) = text.find(")]").map(|at| at + 2)
                && end < text.len()
                && !text[end..].trim().is_empty()
            {
                attributes.push(text[..end].to_string());
                return Some(AttributeGroup {
                    first_line: start,
                    item_line: index - 1,
                    attributes,
                });
            }
            attributes.push(text);
        } else if trimmed.starts_with("//") || trimmed.is_empty() {
            index += 1;
        } else {
            return Some(AttributeGroup {
                first_line: start,
                item_line: index,
                attributes,
            });
        }
    }
    None
}

fn is_block_terminator(trimmed: &str) -> bool {
    trimmed.ends_with(';') || trimmed.ends_with(',') || trimmed.ends_with('}')
}

fn starts_with_closer(trimmed: &str) -> bool {
    trimmed.starts_with('}') || trimmed.starts_with(')') || trimmed.starts_with(']')
}

fn continues_at_item_indent(trimmed: &str) -> bool {
    trimmed.starts_with('.')
        || trimmed.starts_with('?')
        || trimmed.starts_with("where")
        || trimmed.starts_with('{')
        || trimmed.starts_with("else")
}

/// The last line of the item that starts at `item_line`, by rustfmt's
/// layout: a multi-line item ends at the first line of its own indentation
/// that starts with a closing delimiter and opens nothing new.
fn item_end(lines: &[String], item_line: usize) -> Result<usize, String> {
    let indent = indent_of(&lines[item_line]);
    let first = code_part(&lines[item_line]).trim();
    if delimiter_balance(&lines[item_line]) == 0 && is_block_terminator(first) {
        return Ok(item_line);
    }
    let mut index = item_line + 1;
    if delimiter_balance(&lines[item_line]) == 0 {
        // A header that opens nothing on its first line: its continuation
        // lines are indented deeper; a block may follow at its own indent.
        while index < lines.len()
            && (lines[index].trim().is_empty() || indent_of(&lines[index]) > indent)
        {
            index += 1;
        }
        let Some(next) = lines.get(index) else {
            return Ok(lines.len() - 1);
        };
        let next_trimmed = code_part(next).trim();
        if indent_of(next) != indent || !continues_at_item_indent(next_trimmed) {
            return Ok(index - 1);
        }
        if delimiter_balance(next) == 0 && is_block_terminator(next_trimmed) {
            return Ok(index);
        }
        index += 1;
    }
    while index < lines.len() {
        let line = &lines[index];
        let trimmed = code_part(line).trim();
        // A line of the item's own indentation that closes a delimiter, or
        // carries on a method chain after one (`)` then `.await;`).
        let own_line = !trimmed.is_empty()
            && indent_of(line) == indent
            && (starts_with_closer(trimmed)
                || trimmed.starts_with('.')
                || trimmed.starts_with('?'));
        if own_line {
            let opens_again = trimmed.ends_with('{')
                || trimmed.ends_with('(')
                || trimmed.ends_with('[')
                || trimmed.starts_with("} else");
            let continues = !is_block_terminator(trimmed)
                && lines.get(index + 1).is_some_and(|next| {
                    indent_of(next) == indent && continues_at_item_indent(next.trim())
                });
            if !opens_again && !continues {
                return Ok(index);
            }
        }
        index += 1;
    }
    Err(format!(
        "no end found for the item at line {}",
        item_line + 1
    ))
}

const ITEM_STARTS: &[&str] = &[
    "#[",
    "fn ",
    "pub ",
    "pub(",
    "impl ",
    "impl<",
    "struct ",
    "enum ",
    "mod ",
    "const ",
    "static ",
    "type ",
    "use ",
    "async fn ",
    "unsafe ",
    "trait ",
];

/// Which lines of one file are test code, by attribute spans.
fn test_lines(lines: &[String]) -> Result<Vec<bool>, String> {
    let mut test = vec![false; lines.len()];
    let mut index = 0;
    while index < lines.len() {
        let Some(group) = attribute_group_at(lines, index) else {
            index += 1;
            continue;
        };
        if !group.attributes.iter().any(|a| is_test_attribute(a)) {
            index = group.item_line.max(index + 1);
            continue;
        }
        let end = item_end(lines, group.item_line)?;
        // Overrun check: a span that swallowed the start of another item of
        // the same indentation did not end where its item ends.
        let indent = indent_of(&lines[group.item_line]);
        for (line_no, line) in lines
            .iter()
            .enumerate()
            .take(end + 1)
            .skip(group.item_line + 1)
        {
            let trimmed = line.trim_start();
            if indent_of(line) == indent && ITEM_STARTS.iter().any(|s| trimmed.starts_with(s)) {
                return Err(format!(
                    "the test span that starts at line {} ran into another item at line {}",
                    group.first_line + 1,
                    line_no + 1
                ));
            }
        }
        for flag in test.iter_mut().take(end + 1).skip(group.first_line) {
            *flag = true;
        }
        index = end + 1;
    }
    Ok(test)
}

struct SourceFile {
    rel: String,
    lines: Vec<String>,
    test: Vec<bool>,
}

/// `mod name;` on this line, if it is an out-of-line module declaration.
fn module_declaration(line: &str) -> Option<&str> {
    let trimmed = code_part(line).trim();
    let rest = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub(super) "))
        .or_else(|| trimmed.strip_prefix("pub "))
        .unwrap_or(trimmed);
    let name = rest.strip_prefix("mod ")?.strip_suffix(';')?;
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        .then_some(name)
}

/// The inline modules (`mod name {`) that enclose the line, outermost first,
/// found by indentation: each adds a directory to the path of an
/// out-of-line module declared inside it.
fn enclosing_inline_modules(lines: &[String], line: usize) -> Vec<String> {
    let mut names = Vec::new();
    let mut indent = indent_of(&lines[line]);
    for candidate in lines[..line].iter().rev() {
        if candidate.trim().is_empty() || indent_of(candidate) >= indent {
            continue;
        }
        indent = indent_of(candidate);
        let trimmed = code_part(candidate).trim();
        let rest = trimmed
            .strip_prefix("pub(crate) ")
            .or_else(|| trimmed.strip_prefix("pub(super) "))
            .or_else(|| trimmed.strip_prefix("pub "))
            .unwrap_or(trimmed);
        if let Some(name) = rest
            .strip_prefix("mod ")
            .and_then(|rest| rest.strip_suffix('{'))
        {
            names.push(name.trim().to_string());
        }
        if indent == 0 {
            break;
        }
    }
    names.reverse();
    names
}

fn path_attribute(attributes: &[String]) -> Option<String> {
    attributes.iter().find_map(|attribute| {
        let text: String = attribute.chars().filter(|c| !c.is_whitespace()).collect();
        text.strip_prefix("#[path=\"")
            .and_then(|rest| rest.strip_suffix("\"]"))
            .map(str::to_string)
    })
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Walk the crate's module tree from `lib.rs`. A file reached only through
/// test-attributed module declarations is test code as a whole.
fn walk_modules(src: &Path) -> Result<Vec<SourceFile>, String> {
    // path -> whether every way to it is a test declaration
    let mut reached: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut queue = vec![(src.join("lib.rs"), false)];
    let mut files: BTreeMap<PathBuf, SourceFile> = BTreeMap::new();
    while let Some((path, test_file)) = queue.pop() {
        match reached.get(&path) {
            Some(false) => continue,
            Some(true) if test_file => continue,
            _ => {}
        }
        reached.insert(path.clone(), test_file);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let rel = path
            .strip_prefix(src)
            .map_err(|_| format!("{} is outside the crate source", path.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        let test = if test_file {
            vec![true; lines.len()]
        } else {
            test_lines(&lines).map_err(|error| format!("{rel}: {error}"))?
        };
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let dir = path.parent().unwrap_or(src);
        let module_dir = if file_name == "mod.rs" || file_name == "lib.rs" {
            dir.to_path_buf()
        } else {
            dir.join(file_name.trim_end_matches(".rs"))
        };
        let mut index = 0;
        while index < lines.len() {
            let (item_line, attributes) = match attribute_group_at(&lines, index) {
                Some(group) => (group.item_line, group.attributes),
                None => (index, Vec::new()),
            };
            if let Some(name) = module_declaration(&lines[item_line]) {
                let child_is_test =
                    test[item_line] || attributes.iter().any(|a| is_test_attribute(a));
                let child = match path_attribute(&attributes) {
                    Some(relative) => normalize(&dir.join(relative)),
                    None => {
                        let mut base = module_dir.clone();
                        for inline in enclosing_inline_modules(&lines, item_line) {
                            base.push(inline);
                        }
                        let flat = base.join(format!("{name}.rs"));
                        if flat.is_file() {
                            flat
                        } else {
                            base.join(name).join("mod.rs")
                        }
                    }
                };
                if !child.is_file() {
                    return Err(format!(
                        "{rel}:{}: module `{name}` resolves to no file ({})",
                        item_line + 1,
                        child.display()
                    ));
                }
                queue.push((child, child_is_test));
            }
            index = item_line.max(index) + 1;
        }
        files.insert(path, SourceFile { rel, lines, test });
    }
    // Every Rust file of the crate source must be reached, or it is not
    // classified at all.
    let mut pending = vec![src.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|error| format!("cannot list {}: {error}", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") && !files.contains_key(&path)
            {
                return Err(format!(
                    "{} is no module the walk from lib.rs reaches: the row cannot classify it",
                    path.display()
                ));
            }
        }
    }
    Ok(files.into_values().collect())
}

#[derive(Debug, Clone)]
struct DoorLine {
    file: String,
    line_no: usize,
    text: String,
    occurrence: usize,
    kind: DoorKind,
    /// The call, from the door line until its delimiters close, with
    /// whitespace removed.
    call: String,
}

fn door_lines(files: &[SourceFile]) -> Vec<DoorLine> {
    let mut doors = Vec::new();
    for file in files {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for (index, line) in file.lines.iter().enumerate() {
            if file.test[index] || line.trim_start().starts_with("//") {
                continue;
            }
            let Some(kind) = door_kind(code_part(line)) else {
                continue;
            };
            let text = line.trim().to_string();
            let occurrence = *seen
                .entry(text.clone())
                .and_modify(|count| *count += 1)
                .or_insert(0);
            let mut call = String::new();
            let mut balance = 0_i64;
            for following in file.lines.iter().skip(index).take(40) {
                call.extend(code_part(following).chars().filter(|c| !c.is_whitespace()));
                balance += delimiter_balance(following);
                if balance <= 0 {
                    break;
                }
            }
            doors.push(DoorLine {
                file: file.rel.clone(),
                line_no: index + 1,
                text,
                occurrence,
                kind,
                call,
            });
        }
    }
    doors
}

/// The first `MeerkatMachineInput::X` or `MeerkatMachineSignal::X` spelled
/// in the call text after the door's name.
fn first_variant_in_call(call: &str) -> Option<&str> {
    let after_door = ["MeerkatMachineMutator::apply(", "apply_signal"]
        .iter()
        .filter_map(|door| call.find(door).map(|at| at + door.len()))
        .min()?;
    let rest = &call[after_door..];
    let at = ["MeerkatMachineInput::", "MeerkatMachineSignal::"]
        .iter()
        .filter_map(|prefix| rest.find(prefix).map(|at| at + prefix.len()))
        .min()?;
    let name = &rest[at..];
    let end = name
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(name.len());
    Some(&name[..end])
}

/// Classify every door line. Returns the failures, each naming file and
/// line, and the number of door lines in the helper module.
fn classify(
    doors: &[DoorLine],
    allowlist: &[Listed],
    wrapper_calls: &[(&str, &str, usize)],
) -> (Vec<String>, usize) {
    let mut failures = Vec::new();
    let mut helper_doors = 0;
    let mut used_listed = BTreeSet::new();
    let mut used_wrappers = BTreeSet::new();
    for door in doors {
        let at = format!("{}:{}", door.file, door.line_no);
        if door.kind == DoorKind::PreparedCommit {
            failures.push(format!(
                "{at}: a prepared-authority commit is a fourth write door: it is not allowed in \
                 shipped code (`{}`)",
                door.text
            ));
            continue;
        }
        if door.file == HELPER_MODULE {
            helper_doors += 1;
            continue;
        }
        if let Some(index) = wrapper_calls.iter().position(|(file, line, occurrence)| {
            *file == door.file && *line == door.text && *occurrence == door.occurrence
        }) {
            used_wrappers.insert(index);
            if door.kind != DoorKind::Signal {
                failures.push(format!(
                    "{at}: listed as a handle wrapper call but is no signal line (`{}`)",
                    door.text
                ));
            }
            continue;
        }
        let Some(index) = allowlist.iter().position(|entry| {
            entry.file == door.file
                && entry.line == door.text
                && entry.occurrence == door.occurrence
        }) else {
            failures.push(format!(
                "{at}: a write door of the generated authority is neither counted (route it \
                 through session_quiescence::doors) nor listed with its reason. To list it: \
                 listed({:?}, {:?}, {}, <reason>)",
                door.file, door.text, door.occurrence
            ));
            continue;
        };
        used_listed.insert(index);
        match allowlist[index].reason {
            Reason::LocalAuthority(what) => {
                if what.trim().is_empty() {
                    failures.push(format!("{at}: a local authority entry must say what it is"));
                }
            }
            Reason::StaticVariant(variant) => {
                if door.kind == DoorKind::Restore {
                    failures.push(format!(
                        "{at}: a restore has no variant: it is counted or a local authority"
                    ));
                }
                if RUN_TRIGGERS.contains(&variant) {
                    failures.push(format!(
                        "{at}: `{variant}` opens or closes a run: the line must be counted"
                    ));
                }
                if SAMPLED_FACT_WRITERS.contains(&variant) {
                    failures.push(format!(
                        "{at}: `{variant}` writes a fact the quiescence read samples: the line \
                         must be counted"
                    ));
                }
                match first_variant_in_call(&door.call) {
                    Some(found) if found == variant => {}
                    found => failures.push(format!(
                        "{at}: listed as static variant `{variant}`, but the call spells \
                         {found:?} as its argument: a line whose input is not statically one \
                         variant must be counted"
                    )),
                }
            }
        }
    }
    for (index, entry) in allowlist.iter().enumerate() {
        if !used_listed.contains(&index) {
            failures.push(format!(
                "stale allowlist entry (no such door line): {} `{}` #{}",
                entry.file, entry.line, entry.occurrence
            ));
        }
    }
    for (index, (file, line, occurrence)) in wrapper_calls.iter().enumerate() {
        if !used_wrappers.contains(&index) {
            failures.push(format!(
                "stale handle wrapper entry (no such line): {file} `{line}` #{occurrence}"
            ));
        }
    }
    (failures, helper_doors)
}

/// The generated mutator trait, whose `apply` is the write door.
const MUTATOR_TRAIT: &str = "MeerkatMachineMutator";

/// The one spelling under which shipped code may name the trait: the door
/// call the row matches.
const SPELLED_DOOR: &str = "MeerkatMachineMutator::apply(";

/// Whether a line of code starts a `use` item, with or without a visibility.
fn starts_use_item(trimmed: &str) -> bool {
    let mut rest = trimmed;
    if let Some(after_pub) = rest.strip_prefix("pub") {
        rest = after_pub.trim_start();
        if rest.starts_with('(') {
            let Some(close) = rest.find(')') else {
                return false;
            };
            rest = rest[close + 1..].trim_start();
        }
    }
    rest.starts_with("use ") || rest.starts_with("use\t")
}

/// Whether a `use` statement (whitespace removed) globs a module named
/// `dsl`: the generated module that exports the mutator trait, under its
/// path (`meerkat_machine::dsl`) or an alias that ends in `dsl` (`mm_dsl`).
fn globs_a_dsl_module(statement: &str) -> bool {
    if statement.contains("dsl::*") {
        return true;
    }
    let mut from = 0;
    while let Some(at) = statement[from..].find("dsl::{") {
        let open = from + at + "dsl::{".len();
        let mut depth = 1_i64;
        let mut item_start = open;
        for (offset, c) in statement[open..].char_indices() {
            let index = open + offset;
            match c {
                '{' => depth += 1,
                '}' | ',' if depth == 1 => {
                    if &statement[item_start..index] == "*" {
                        return true;
                    }
                    item_start = index + 1;
                    if c == '}' {
                        break;
                    }
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        from = open;
    }
    false
}

/// Every shipped line that brings the generated mutator trait into scope, or
/// names it outside the spelled door call. Each finding names file and line.
///
/// The row finds a door by its spelled path `MeerkatMachineMutator::apply(`.
/// With the trait in scope a door can be called as a method
/// (`authority.apply(input)`), which the spelled pattern does not match; with
/// it in scope under another name the spelled pattern does not match either.
/// Without an import a door can only be called by its full spelled path. So
/// the row refuses:
///
/// - a shipped `use` that names the trait: plain, renamed with `as`, or
///   inside a group, on one line or over several;
/// - a shipped `use` that globs a module named `dsl` (the module that
///   exports the trait), which brings it into scope without naming it;
/// - the trait's name on any other shipped line outside the spelled door
///   call: a bound (`A: MeerkatMachineMutator`) and a qualified call
///   (`<A as MeerkatMachineMutator>::apply(..)`) reach a door past the
///   pattern as well.
///
/// Test code is skipped by the row's attribute spans. Not seen: a glob of a
/// module of another name that re-exports the trait.
fn mutator_trait_scope_failures(files: &[SourceFile]) -> Vec<String> {
    let mut failures = Vec::new();
    for file in files {
        let mut index = 0;
        while index < file.lines.len() {
            if file.test[index] {
                index += 1;
                continue;
            }
            let code = code_part(&file.lines[index]);
            if !starts_use_item(code.trim_start()) {
                if code.contains(MUTATOR_TRAIT)
                    && code.replace(SPELLED_DOOR, "").contains(MUTATOR_TRAIT)
                {
                    failures.push(format!(
                        "{}:{}: shipped code names the generated mutator trait outside the \
                         spelled door call `{SPELLED_DOOR}..)`: a bound or a qualified call \
                         reaches a door past the row's pattern (`{}`)",
                        file.rel,
                        index + 1,
                        file.lines[index].trim()
                    ));
                }
                index += 1;
                continue;
            }
            // One `use` statement, to its `;`.
            let start = index;
            let mut statement = String::new();
            loop {
                let part = code_part(&file.lines[index]);
                statement.extend(part.chars().filter(|c| !c.is_whitespace()));
                index += 1;
                if part.contains(';') || index >= file.lines.len() {
                    break;
                }
            }
            for line_no in start..index {
                if code_part(&file.lines[line_no]).contains(MUTATOR_TRAIT) {
                    failures.push(format!(
                        "{}:{}: a shipped `use` brings the generated mutator trait into scope: \
                         with it in scope a door can be called as a method or under another \
                         name, past the row's spelled pattern. Call the door by its full path \
                         through session_quiescence::doors (`{}`)",
                        file.rel,
                        line_no + 1,
                        file.lines[line_no].trim()
                    ));
                }
            }
            if globs_a_dsl_module(&statement) {
                failures.push(format!(
                    "{}:{}: a shipped `use` globs the generated dsl module, which brings the \
                     generated mutator trait into scope without naming it (`{}`)",
                    file.rel,
                    start + 1,
                    file.lines[start].trim()
                ));
            }
        }
    }
    failures
}

/// The crate's `src`, from the manifest directory the test runner names at
/// run time: a path taken at compile time would be the builder's, and an
/// archived test binary runs on another machine.
fn crate_source() -> PathBuf {
    PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src")
}

/// The listed call is local only while it borrows a fresh projection.
/// Changing the argument alone would leave the listed opening line intact.
#[test]
fn build_release_ingress_classifies_on_a_fresh_projection() {
    let path = crate_source().join("meerkat_machine/dispatch_ingress.rs");
    let source = std::fs::read_to_string(path).expect("dispatch_ingress.rs is readable");
    let mut code = source.lines().map(code_part).map(str::trim);
    let opening = "let transition = dsl::MeerkatMachineMutator::apply(";
    assert!(code.any(|line| line == opening));
    assert_eq!(code.next(), Some("&mut projection_authority(),"));
    assert_eq!(
        code.next(),
        Some("dsl::MeerkatMachineInput::ClassifyBuildReleaseIngress {")
    );
}

#[test]
fn every_write_door_of_the_session_authority_is_counted_or_listed() {
    let files = walk_modules(&crate_source()).expect("the crate's module tree is readable");
    let doors = door_lines(&files);
    let (mut failures, helper_doors) = classify(&doors, ALLOWLIST, HANDLE_WRAPPER_CALLS);
    // A door called past the spelled pattern is no door line: the row
    // refuses what would make such a call possible.
    failures.extend(mutator_trait_scope_failures(&files));
    let by_kind = |kind: DoorKind| doors.iter().filter(|door| door.kind == kind).count();
    println!(
        "door lines in shipped code: {} apply, {} signal, {} restore, {} prepared commit, in {} \
         files; {} in the counted helper module, {} listed, {} handle wrapper calls",
        by_kind(DoorKind::Apply),
        by_kind(DoorKind::Signal),
        by_kind(DoorKind::Restore),
        by_kind(DoorKind::PreparedCommit),
        doors
            .iter()
            .map(|door| door.file.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        helper_doors,
        ALLOWLIST.len(),
        HANDLE_WRAPPER_CALLS.len(),
    );
    assert!(
        helper_doors > 0,
        "the counted helper module {HELPER_MODULE} holds no door: the row is reading the wrong \
         tree"
    );
    assert!(
        failures.is_empty(),
        "{} finding(s): a door line that is not classified, or the mutator trait in scope:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The public signal methods of `HandleDslAuthority` share their names with
/// the generated door. The lines of [`HANDLE_WRAPPER_CALLS`] call those
/// methods; this row holds the methods to the counted door.
#[test]
fn the_handle_signal_wrappers_named_by_the_row_use_the_counted_door() {
    let path = crate_source().join("handles/mod.rs");
    let text = std::fs::read_to_string(&path).expect("handles/mod.rs is readable");
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let body = |header: &str| -> String {
        let start = lines
            .iter()
            .position(|line| line.trim_start().starts_with(header))
            .unwrap_or_else(|| panic!("handles/mod.rs has no `{header}`"));
        let end = item_end(&lines, start).expect("the method has an end");
        lines[start..=end].join("\n")
    };
    for header in [
        "pub fn apply_signal_with_effects(",
        "pub fn apply_signal_and_sample<S>(",
    ] {
        let method = body(header);
        assert!(
            method.contains("session_quiescence::doors::counted_apply_signal("),
            "`{header}` must apply its signal through the counted door"
        );
        assert!(
            !method.contains(".apply_signal(") && !method.contains("MeerkatMachineMutator::apply("),
            "`{header}` must not call a door of its own"
        );
    }
    let plain = body("pub fn apply_signal(");
    assert!(
        plain.contains("self.apply_signal_with_effects("),
        "`apply_signal` must go through `apply_signal_with_effects`"
    );
}

/// The count of live opens admitted is bumped at ONE seam, the session apply
/// (`apply_session_dsl_input_with_dispatch_failure`), inside its hold of the
/// authority's lock. This row holds this crate's shipped code to that seam:
/// the admission input is named in one place, that place applies it through
/// `apply_session_dsl_input`, that method only forwards to the seam, and the
/// seam counts after its counted apply and before it lets the lock go.
///
/// The row reads this crate only. An admission built in another crate and
/// applied through another seam of this crate would not be counted and is
/// not seen here.
#[test]
fn the_live_open_admission_is_applied_through_the_one_seam_that_counts_it() {
    const ADMISSION: &str = "MeerkatMachineInput::ResolveLiveOpenAdmission {";
    let files = walk_modules(&crate_source()).expect("the crate's module tree is readable");
    let mut named = Vec::new();
    for file in &files {
        for (index, line) in file.lines.iter().enumerate() {
            if !file.test[index] && code_part(line).contains(ADMISSION) {
                named.push((file.rel.as_str(), index));
            }
        }
    }
    assert_eq!(
        named.len(),
        1,
        "shipped code must build the live open admission in exactly one place, found: {named:?}"
    );
    let (rel, index) = named[0];
    assert_eq!(rel, "meerkat_machine/runtime_control.rs");
    let control = files
        .iter()
        .find(|file| file.rel == rel)
        .expect("the file the admission is built in");
    // The admission is the input argument of the call that opens just above
    // it: `.apply_session_dsl_input(` and the session id.
    let call = control.lines[index.saturating_sub(3)..index].join("\n");
    assert!(
        call.contains(".apply_session_dsl_input("),
        "the admission must be applied through `apply_session_dsl_input`, found:\n{call}"
    );

    let effects = files
        .iter()
        .find(|file| file.rel == "meerkat_machine/dsl_effects.rs")
        .expect("meerkat_machine/dsl_effects.rs is in the module tree");
    let body = |header: &str| -> String {
        let start = effects
            .lines
            .iter()
            .position(|line| line.trim_start().starts_with(header))
            .unwrap_or_else(|| panic!("dsl_effects.rs has no `{header}`"));
        let end = item_end(&effects.lines, start).expect("the method has an end");
        effects.lines[start..=end]
            .iter()
            .map(|line| code_part(line))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let forward = body("pub(super) async fn apply_session_dsl_input(");
    assert!(
        forward.contains("self.apply_session_dsl_input_with_dispatch_failure("),
        "`apply_session_dsl_input` must forward to the seam that counts"
    );
    assert!(
        door_kind_in(&forward).is_none(),
        "`apply_session_dsl_input` must not call a door of its own"
    );

    let seam = body("pub(super) async fn apply_session_dsl_input_with_dispatch_failure(");
    let applied = seam
        .find("session_quiescence::doors::counted_apply(")
        .expect("the seam applies through the counted door");
    let counted = seam
        .find("entry.live_opens_admitted.count_admitted(effects.as_slice());")
        .expect("the seam counts the admitted live opens of the transition's effects");
    let lock_let_go = seam
        .find("(previous_snapshot, effects, state_changed)\n")
        .expect("the seam's block that holds the authority's lock ends with its tuple");
    assert!(
        applied < counted && counted < lock_let_go,
        "the count must follow the apply inside the same hold of the authority's lock"
    );
}

/// Whether any line of `text` calls a write door.
fn door_kind_in(text: &str) -> Option<DoorKind> {
    text.lines().find_map(door_kind)
}

fn lines_of(source: &str) -> Vec<String> {
    source.lines().map(str::to_string).collect()
}

fn synthetic(rel: &str, source: &str) -> SourceFile {
    let lines = lines_of(source);
    let test = test_lines(&lines).expect("synthetic source has findable test spans");
    SourceFile {
        rel: rel.to_string(),
        lines,
        test,
    }
}

#[test]
fn the_row_skips_test_code_by_attribute_span_and_not_by_position() {
    let source = r#"
fn before() {
    MeerkatMachineMutator::apply(&mut a, input);
}

#[cfg(test)]
mod tests {
    fn inside() {
        if true {
            authority.restore_snapshot(snapshot);
        }
    }
}

#[cfg(all(test, feature = "sqlite-store"))]
mod more_tests {
    fn inside() {
        MeerkatMachineMutator::apply(&mut a, input);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_support_code_is_scanned() {
    authority.apply_signal(signal);
}

#[tokio::test]
async fn a_test_function() {
    MeerkatMachineMutator::apply(&mut a, input);
}

fn after(
    a: A,
) -> B {
    #[cfg(test)]
    observer::record(authority.restore_snapshot(s));
    #[cfg(test)]
    if flag
        .swap(false)
    {
        authority.restore_snapshot(s);
    }
    authority.restore_snapshot(snapshot);
}
"#;
    let doors = door_lines(&[synthetic("synthetic.rs", source)]);
    let found: Vec<(usize, DoorKind)> = doors.iter().map(|d| (d.line_no, d.kind)).collect();
    assert_eq!(
        found,
        vec![
            (3, DoorKind::Apply),
            (24, DoorKind::Signal),
            (43, DoorKind::Restore)
        ],
        "shipped door lines before, between and after the test spans, and no test line"
    );
}

#[test]
fn the_row_reports_an_unlisted_a_misdescribed_and_a_stale_line() {
    let source = r"
fn shipped() {
    MeerkatMachineMutator::apply(&mut *guard, input);
    MeerkatMachineMutator::apply(
        &mut *guard,
        mm_dsl::MeerkatMachineInput::Prepare { session_id, run_id },
    );
    MeerkatMachineMutator::apply(&mut *guard, mm_dsl::MeerkatMachineInput::SpawnDrain { mode });
    MeerkatMachineMutator::apply(&mut *guard, mm_dsl::MeerkatMachineInput::StageForRun { id });
    MeerkatMachineMutator::apply(&mut *guard, built_elsewhere);
    guard.commit_prepared_authority(prepared);
}
";
    let doors = door_lines(&[synthetic("synthetic.rs", source)]);
    let allowlist = [
        listed(
            "synthetic.rs",
            "MeerkatMachineMutator::apply(",
            0,
            Reason::StaticVariant("Prepare"),
        ),
        listed(
            "synthetic.rs",
            "MeerkatMachineMutator::apply(&mut *guard, mm_dsl::MeerkatMachineInput::SpawnDrain { mode });",
            0,
            Reason::StaticVariant("SpawnDrain"),
        ),
        listed(
            "synthetic.rs",
            "MeerkatMachineMutator::apply(&mut *guard, mm_dsl::MeerkatMachineInput::StageForRun { id });",
            0,
            Reason::StaticVariant("StageForRun"),
        ),
        listed(
            "synthetic.rs",
            "MeerkatMachineMutator::apply(&mut *guard, built_elsewhere);",
            0,
            Reason::StaticVariant("SpawnDrain"),
        ),
        listed(
            "synthetic.rs",
            "gone.restore_snapshot(snapshot);",
            0,
            Reason::LocalAuthority("a preview"),
        ),
    ];
    let (failures, _) = classify(&doors, &allowlist, &[]);
    let has = |needle: &str| failures.iter().any(|failure| failure.contains(needle));
    assert!(
        has("synthetic.rs:3: a write door of the generated authority is neither counted"),
        "{failures:#?}"
    );
    assert!(
        has("synthetic.rs:4: `Prepare` opens or closes a run"),
        "{failures:#?}"
    );
    assert!(
        has("synthetic.rs:9: `StageForRun` writes a fact the quiescence read samples"),
        "{failures:#?}"
    );
    assert!(
        has("synthetic.rs:10: listed as static variant `SpawnDrain`, but the call spells None"),
        "{failures:#?}"
    );
    assert!(
        has("synthetic.rs:11: a prepared-authority commit is a fourth write door"),
        "{failures:#?}"
    );
    assert!(has("stale allowlist entry"), "{failures:#?}");
    assert_eq!(
        failures.len(),
        6,
        "the listed SpawnDrain line passes: {failures:#?}"
    );
}

#[test]
fn the_test_attribute_reader_tells_test_only_code_from_test_support_code() {
    for attribute in [
        "#[cfg(test)]",
        "#[cfg(all(test, feature = \"live\"))]",
        "#[cfg(all(feature = \"live\", test))]",
        "#[cfg(all(\n    test,\n    not(target_arch = \"wasm32\")\n))]",
        "#[test]",
        "#[tokio::test(flavor = \"multi_thread\")]",
    ] {
        assert!(is_test_attribute(attribute), "{attribute}");
    }
    for attribute in [
        "#[cfg(any(test, feature = \"test-support\"))]",
        "#[cfg(feature = \"test-support\")]",
        "#[cfg(not(test))]",
        "#[cfg(all(feature = \"live\", any(test, feature = \"test-support\")))]",
        "#[cfg_attr(test, allow(dead_code))]",
        "#[allow(clippy::unwrap_used)]",
    ] {
        assert!(!is_test_attribute(attribute), "{attribute}");
    }
}

/// The rule on the mutator trait fires on a plain, a renamed and a grouped
/// import (on one line and over several), on a glob of the dsl module, on a
/// bound and on a qualified call; it does not fire on the spelled door call,
/// on a comment, on another import of the same module, or inside a test
/// span.
#[test]
fn the_row_refuses_the_mutator_trait_in_scope_renamed_or_not_and_skips_test_spans() {
    let source = r"
use crate::meerkat_machine::dsl::MeerkatMachineMutator;
use crate::meerkat_machine::dsl::MeerkatMachineMutator as Door;
use crate::meerkat_machine::dsl::{MeerkatMachineAuthority, MeerkatMachineMutator};
pub(crate) use crate::meerkat_machine::dsl::{
    MeerkatMachineAuthority, MeerkatMachineInput,
    MeerkatMachineMutator as Renamed,
};
use crate::meerkat_machine::dsl::*;
use crate::meerkat_machine::dsl::{MeerkatMachineAuthority, *};
use crate::meerkat_machine::dsl::MeerkatMachineAuthority;
use crate::meerkat_machine::dsl as mm_dsl;

fn shipped<A: mm_dsl::MeerkatMachineMutator>(authority: &mut A) {
    // MeerkatMachineMutator in a comment is no code.
    mm_dsl::MeerkatMachineMutator::apply(authority, input);
    <A as mm_dsl::MeerkatMachineMutator>::apply(authority, input);
}

#[cfg(test)]
mod tests {
    use crate::meerkat_machine::dsl::MeerkatMachineMutator;
}

#[test]
fn a_test_function() {
    use crate::meerkat_machine::dsl::{
        MeerkatMachineInput, MeerkatMachineMutator,
    };
    authority.apply(input);
}
";
    let failures = mutator_trait_scope_failures(&[synthetic("synthetic.rs", source)]);
    let found: Vec<(usize, &str)> = failures
        .iter()
        .map(|failure| {
            let rest = failure
                .strip_prefix("synthetic.rs:")
                .expect("a finding names its file");
            let (line, text) = rest.split_once(':').expect("a finding names its line");
            let kind = if text.contains("globs the generated dsl module") {
                "glob"
            } else if text.contains("a shipped `use` brings") {
                "use"
            } else {
                "named"
            };
            (line.parse().expect("a line number"), kind)
        })
        .collect();
    assert_eq!(
        found,
        vec![
            (2, "use"),
            (3, "use"),
            (4, "use"),
            (7, "use"),
            (9, "glob"),
            (10, "glob"),
            (14, "named"),
            (17, "named"),
        ],
        "the plain, the renamed and the grouped import, the group over several lines, the two \
         globs, the bound and the qualified call; nothing else, and nothing in a test span: \
         {failures:#?}"
    );
}

#[test]
fn the_use_item_reader_knows_a_use_with_and_without_a_visibility() {
    for line in [
        "use a::b;",
        "pub use a::b;",
        "pub(crate) use a::b;",
        "pub(in crate::a) use a::b;",
        "pub(super)  use a::{",
    ] {
        assert!(starts_use_item(line), "{line}");
    }
    for line in [
        "used(a);",
        "pub fn user() {",
        "let use_it = 1;",
        "pub(crate) fn f() {",
    ] {
        assert!(!starts_use_item(line), "{line}");
    }
    for statement in [
        "usecrate::meerkat_machine::dsl::*;",
        "usemm_dsl::*;",
        "usecrate::meerkat_machine::dsl::{A,*};",
        "usecrate::meerkat_machine::dsl::{*,A};",
        "usecrate::meerkat_machine::{dsl::{A,*},other::B};",
    ] {
        assert!(globs_a_dsl_module(statement), "{statement}");
    }
    for statement in [
        "usecrate::meerkat_machine::dsl::{A,B};",
        "usecrate::meerkat_machine::dsl::{a::*,B};",
        "usecrate::meerkat_machine::*;",
        "usecrate::meerkat_machine::dslasmm_dsl;",
    ] {
        assert!(!globs_a_dsl_module(statement), "{statement}");
    }
}
