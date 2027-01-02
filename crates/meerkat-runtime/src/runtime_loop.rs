//! RuntimeLoop — per-session tokio task that processes queued inputs.
//!
//! When `MeerkatMachine::accept_input()` queues an input and sets
//! the wake flag, it sends a signal on the wake channel. The RuntimeLoop
//! picks it up, dequeues the input, converts it to a `RunPrimitive`,
//! and applies it via the `CoreExecutor` (which calls `SessionService::start_turn()`
//! under the hood).

use meerkat_core::interaction::InteractionId;
use meerkat_core::lifecycle::core_executor::{
    CoreApplyFailureCause, CoreApplyTerminal, CoreExecutorError,
};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive, StagedRunInput};
use meerkat_core::lifecycle::{InputId, RunId};
use meerkat_core::turn_execution_authority::ContentShape as TurnContentShape;
use meerkat_core::types::TranscriptMessageIdentity;
use std::sync::Arc;

use crate::input::Input;
#[cfg(test)]
use crate::input::input_prompt_text;
#[cfg(test)]
use crate::input::runtime_input_projection_for_machine_batch;
use crate::tokio;

#[cfg(all(test, feature = "sqlite-store"))]
#[path = "runtime_loop/terminal_completion_tests.rs"]
mod terminal_completion_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "runtime_loop/fence_gap_wait_tests.rs"]
mod fence_gap_wait_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "runtime_loop/teardown_report_tests.rs"]
mod teardown_report_tests;

/// Extract a prompt string from an `Input`.
#[cfg(test)]
pub(crate) fn input_to_prompt(input: &Input) -> String {
    input_prompt_text(input)
}

/// Canonical runtime-side constructor for [`RuntimeTurnMetadata`].
///
/// This is the ONLY construction site for `RuntimeTurnMetadata` inside
/// `crates/meerkat-runtime/src/`. Any other literal/default construction is an
/// RMAT-governed seam leak; the `turn_metadata_single_construction_site`
/// integration test greps for that invariant at build time.
pub(crate) fn for_input(
    input: &Input,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    stamp_input(input, semantics).metadata
}

/// What [`for_input`] stamps for one input, and whether its interaction id is
/// the prompt's own, filled because nothing named one. The marker lives only
/// here: [`merge_batch_turn_metadata`] reads it so that such an id never
/// displaces an interaction another input of the batch names. It never
/// reaches the turn metadata, the wire or persistence.
struct StampedInput {
    metadata: meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
    own_interaction: bool,
}

/// The turn metadata `input` carries of its own, before the admission
/// semantics stamp execution facts onto it: a prompt's or flow step's
/// caller-authored metadata, and the handling mode, render metadata, System
/// prompts and objective an external event or peer input brings. Admission
/// reads it to decide whether a running turn can honour the input
/// ([`crate::input::admission_turn_append_shape`]); [`for_input`] stamps the
/// rest onto the same value, so the two can never disagree.
pub(crate) fn input_own_turn_metadata(
    input: &Input,
) -> meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
    match input {
        Input::Prompt(prompt) => {
            let mut metadata = prompt.turn_metadata.clone().unwrap_or_default();
            // Two entries can sit on a prompt's own metadata that are no
            // part of what the prompt asks of its turn: the host-work mark,
            // which says something about the prompt and is read from the
            // prompt ([`is_callers_prompt`]), and the runtime's own entry
            // that a turn answers an operator prompt, which a door's stamped
            // metadata carries into the prompt it admits and which the batch
            // writes again for itself. Taken off here, the prompt is
            // classified, merged and joined exactly as the same prompt
            // without them.
            take_turn_statements(&mut metadata);
            metadata
        }
        Input::FlowStep(flow_step) => flow_step.turn_metadata.clone().unwrap_or_default(),
        Input::ExternalEvent(event) => RuntimeTurnMetadata {
            handling_mode: Some(event.handling_mode),
            render_metadata: event.render_metadata.clone(),
            transcript_identity: TranscriptMessageIdentity {
                objective_id: event.objective_id,
                ..Default::default()
            },
            ..Default::default()
        },
        Input::Continuation(continuation) => RuntimeTurnMetadata {
            handling_mode: Some(continuation.handling_mode),
            turn_tool_overlay: continuation.turn_tool_overlay.clone(),
            ..Default::default()
        },
        Input::Peer(peer) => RuntimeTurnMetadata {
            handling_mode: peer.handling_mode,
            system_prompts: peer.system_prompts.clone(),
            transcript_identity: TranscriptMessageIdentity {
                objective_id: peer.objective_id,
                ..Default::default()
            },
            ..Default::default()
        },
        _ => RuntimeTurnMetadata::default(),
    }
}

fn stamp_input(
    input: &Input,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> StampedInput {
    let mut metadata = input_own_turn_metadata(input);
    // The turn's requester is runtime-owned: the admitted input's own (the
    // one accessor over its association and its host-supplied requester),
    // never a value written into caller-authored metadata.
    metadata.transcript_identity.requester = input.turn_requester();
    // Directed terminal publication is runtime-minted capability data. Never
    // preserve IDs supplied through caller-authored turn metadata.
    metadata.directed_interaction_ids.clear();
    if let Some(handling_mode) = semantics.execution_handling_mode {
        metadata.handling_mode = Some(handling_mode);
    }
    metadata.execution_kind = Some(semantics.execution_kind);
    metadata.peer_response_terminal_apply_intent = semantics.peer_response_terminal_apply_intent;
    match input {
        Input::FlowStep(flow_step) => {
            if let Some(interaction_id) = flow_step.directed_interaction_id {
                metadata.directed_interaction_ids.push(interaction_id);
            }
        }
        Input::Peer(peer) => {
            if let Some(interaction_id) = peer.directed_interaction_id {
                metadata.directed_interaction_ids.push(interaction_id);
            }
        }
        _ => {}
    }
    let transient_steer_context = crate::input::input_to_transient_turn_context(input, semantics);
    let transient_steer = transient_steer_context.is_some();
    if transient_steer_context.is_none()
        && let Some(correlation_id) = input.header().correlation_id.as_ref()
    {
        metadata.transcript_identity.interaction_id = Some(InteractionId(correlation_id.0));
    }
    if let Some(context) = transient_steer_context {
        metadata.transient_turn_context_appends.push(context);
    }
    if metadata.transient_turn_context.is_some()
        && metadata.transcript_identity.interaction_id.is_none()
    {
        // Caller context accompanies this input's ordinary conversational User
        // append and therefore binds to that exact durable identity. Internal
        // steer contexts carry no transcript identity of their own: they join
        // the active turn's existing anchor at the request boundary.
        metadata.transcript_identity.interaction_id = Some(InteractionId(input.header().id.0));
    }
    let own_interaction = matches!(input, Input::Prompt(_))
        && !transient_steer
        && metadata.transcript_identity.interaction_id.is_none();
    if own_interaction {
        // A prompt's conversational User append is its own interaction when
        // nothing else named one (no correlation, no caller-supplied id, no
        // caller context): its rows, run events and runtime-owned work (a
        // detached callback job) carry its input id. Fill only, never an
        // override; a transient steer still joins the active turn's anchor.
        // In a batch this id never displaces one another input names.
        metadata.transcript_identity.interaction_id = Some(InteractionId(input.header().id.0));
    }
    StampedInput {
        metadata,
        own_interaction,
    }
}

/// Canonical constructor for the member-side bridge turn-directive lane
/// (multi-host §18.11): the directive's handling mode and tool overlay are
/// the only caller-supplied facts; everything else keeps the FlowStep-input
/// defaults exactly as `for_input`'s FlowStep arm would derive them. Lives
/// HERE because this file is the single sanctioned construction site for
/// `RuntimeTurnMetadata` (see `turn_metadata_single_construction_site`).
pub(crate) fn for_bridge_turn_directive(
    handling_mode: meerkat_core::types::HandlingMode,
    turn_tool_overlay: Option<meerkat_core::service::TurnToolOverlay>,
) -> meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
        handling_mode: Some(handling_mode),
        turn_tool_overlay,
        ..Default::default()
    }
}

/// Canonical turn metadata of an original-task continuation input (see
/// `PromptInput::continuation`): its admitted handling mode and nothing else.
/// Lives HERE because this file is the single sanctioned construction site
/// for `RuntimeTurnMetadata` (see `turn_metadata_single_construction_site`).
pub(crate) fn for_continuation(
    handling_mode: meerkat_core::types::HandlingMode,
) -> meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
        handling_mode: Some(handling_mode),
        ..Default::default()
    }
}

/// Canonical turn metadata of a detached job's completion input (see
/// `PromptInput::detached_job_completed`): `Steer` handling and nothing else.
/// Lives HERE because this file is the single sanctioned construction site
/// for `RuntimeTurnMetadata` (see `turn_metadata_single_construction_site`).
pub(crate) fn for_detached_job_completed()
-> meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
        handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
        ..Default::default()
    }
}

/// Merge the per-input turn metadata carried by a staged batch into a single
/// typed carrier. Scalar conflicts (two inputs disagreeing on e.g. `model`)
/// are refused with a typed error so caller policy is not silently replaced by
/// shell defaults.
pub(crate) fn merge_batch_turn_metadata(
    inputs: &[(meerkat_core::lifecycle::InputId, Input)],
    semantics: &[crate::ingress_types::RuntimeInputSemantics],
) -> Result<
    Option<meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata>,
    meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict,
> {
    use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
    if inputs.len() != semantics.len() {
        return Err(
            meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                field: "execution_kind",
                reason: "runtime-stamped execution kind missing for one or more inputs",
            },
        );
    }

    let mut acc: Option<RuntimeTurnMetadata> = None;
    let mut transcript_identity = TranscriptIdentityConsensus::default();
    let mut batch_requester = RequesterConsensus::default();
    let mut request_reasoning = ReasoningPreferenceConsensus::default();
    // A batch executes as one turn, so it cannot honor multiple per-input
    // handling modes. The machine has already admitted and ordered every
    // input before this fold; use that admission order as the deterministic
    // resolution rule (earliest explicit mode wins) instead of rejecting the
    // whole batch after dequeue. Other scalar overrides remain conflict-
    // refusing because they affect the actual LLM/tool configuration.
    let mut batch_handling_mode = None;
    for ((_, input), semantics) in inputs.iter().zip(semantics.iter()) {
        let StampedInput {
            metadata: mut meta,
            own_interaction,
        } = stamp_input(input, *semantics);
        if batch_handling_mode.is_none() {
            batch_handling_mode = meta.handling_mode;
        }
        meta.work_authorization = None; // Rebuilt only from accepted contributor rows at staging.
        meta.handling_mode = None;
        transcript_identity.observe(&meta.transcript_identity, own_interaction);
        batch_requester.observe(meta.transcript_identity.requester.as_ref());
        // The reasoning preference is folded across the whole batch (set
        // semantics, never a pairwise conflict), from each contributor's own
        // preference and its own explicit reasoning settings.
        request_reasoning.observe(&meta);
        meta.request_reasoning = None;
        meta.request_reasoning_disposition = None;
        // Identity consensus needs a sticky conflict state across the whole
        // batch. Feeding the lossy empty result of a pairwise conflict into a
        // later merge would let unrelated causality reseed the accumulator.
        meta.transcript_identity = TranscriptMessageIdentity::default();
        match acc.as_mut() {
            None => acc = Some(meta),
            Some(existing) => {
                existing.merge(meta)?;
            }
        }
    }
    if let Some(metadata) = acc.as_mut() {
        metadata.handling_mode = batch_handling_mode;
        metadata.transcript_identity = transcript_identity.finish();
        metadata.transcript_identity.requester = batch_requester.finish()?;
        metadata.request_reasoning_disposition = request_reasoning.finish();
    }
    // Batch-level peer-reply capability mint: every peer *message* delivery
    // in the admitted batch contributes one typed reply capability, keyed by
    // (sender, delivery id) so two senders that chose the same id each keep
    // their own. Minted AFTER the per-input fold so the scalar overlay merge
    // above never sees a runtime-minted overlay (which would spuriously
    // conflict across inputs).
    let mut deliveries = meerkat_core::comms::PeerReplyDispatchContext::default();
    for capability in inputs
        .iter()
        .filter_map(|(_, input)| crate::input::peer_reply_capability(input))
    {
        deliveries.insert_delivery(capability);
    }
    if !deliveries.deliveries.is_empty() {
        // `for_input` stamps `execution_kind` on every input, so a non-empty
        // batch always folded into `Some`; a missing accumulator here is a
        // logic error and fails closed with a typed error.
        let Some(metadata) = acc.as_mut() else {
            return Err(
                meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                    field: "turn_tool_overlay",
                    reason: "peer reply capability minted for a batch with no metadata accumulator",
                },
            );
        };
        attach_peer_reply_capabilities(metadata, deliveries)?;
    }
    // Batch-level, for the same reason as the reply capabilities above: a
    // turn that starts with a caller's prompt answers whoever sent it. The
    // entry is the batch's, never one input's own overlay, so two prompts of
    // one batch still merge.
    if inputs.iter().any(|(_, input)| is_callers_prompt(input))
        && let Some(metadata) = acc.as_mut()
    {
        mark_turn_answers_operator_prompt(metadata);
    }
    Ok(acc.filter(|m| !m.is_empty()))
}

/// Whether `input` is a caller's prompt: a prompt of the operator origin
/// ([`crate::input::InputOrigin::Operator`]), which a person or an external
/// caller sent, that does not say it is host work
/// ([`prompt_is_host_work`]). A schedule's or a wake's prompt, a job's end
/// and a continuation are prompts of the `System` origin and are not;
/// neither is a peer's message, a flow step, an event or an operation. Both
/// facts are typed (the input's header, and an entry only a trusted host
/// sets in process), never the prompt's text.
pub(crate) fn is_callers_prompt(input: &Input) -> bool {
    matches!(
        input,
        Input::Prompt(prompt)
            if prompt.header.source == crate::input::InputOrigin::Operator
                && !prompt_is_host_work(prompt)
    )
}

/// Whether the host that built `prompt` says it is work the host gives the
/// agent, on which nobody waits for an answer in prose
/// ([`meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY`] on
/// the prompt's own turn metadata).
pub(crate) fn prompt_is_host_work(prompt: &crate::input::PromptInput) -> bool {
    prompt
        .turn_metadata
        .as_ref()
        .and_then(|metadata| metadata.turn_tool_overlay.as_ref())
        .and_then(|overlay| {
            overlay
                .dispatch_context
                .get(meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY)
        })
        == Some(&serde_json::Value::Bool(true))
}

/// Take the host-work mark off a prompt's own turn metadata, and with it an
/// overlay that then says nothing, so that the metadata is what the same
/// prompt carries without the mark.
fn take_host_work_mark(metadata: &mut meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata) {
    let Some(overlay) = metadata.turn_tool_overlay.as_mut() else {
        return;
    };
    let taken = overlay
        .dispatch_context
        .remove(meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY)
        .is_some();
    if taken && *overlay == meerkat_core::service::TurnToolOverlay::default() {
        metadata.turn_tool_overlay = None;
    }
}

/// Whether a prompt's own turn metadata carries one of the two statements
/// that are no part of the prompt: the host-work mark, or the runtime's
/// entry that a turn answers an operator prompt.
pub(crate) fn prompt_carries_turn_statement(prompt: &crate::input::PromptInput) -> bool {
    prompt
        .turn_metadata
        .as_ref()
        .and_then(|metadata| metadata.turn_tool_overlay.as_ref())
        .is_some_and(|overlay| {
            overlay
                .dispatch_context
                .contains_key(meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY)
                || overlay
                    .dispatch_context
                    .contains_key(meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY)
        })
}

/// Take both statements off a prompt's own turn metadata
/// ([`prompt_carries_turn_statement`]), and with them an overlay that then
/// says nothing: what is left is what the prompt asks of its turn.
pub(crate) fn take_turn_statements(
    metadata: &mut meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
) {
    unmark_turn_answers_operator_prompt(metadata);
    take_host_work_mark(metadata);
}

/// Say on a turn's metadata that the turn answers an operator prompt
/// ([`meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY`]):
/// whoever sent the prompt waits for an answer, so a declaration of no
/// action in the turn is refused and the turn goes on. It is one dispatch
/// context entry and nothing else: the tools the turn is offered are the
/// tools every turn is offered, so the list does not change between a
/// caller's turn and a wake's.
///
/// Mutates the accumulator minted by [`for_input`]: this is not a second
/// `RuntimeTurnMetadata` construction site. It writes the entry directly and
/// cannot conflict: the entry is the runtime's own, and written twice it is
/// written once.
pub(crate) fn mark_turn_answers_operator_prompt(
    metadata: &mut meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
) {
    metadata
        .turn_tool_overlay
        .get_or_insert_with(meerkat_core::service::TurnToolOverlay::default)
        .dispatch_context
        .insert(
            meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
            serde_json::Value::Bool(true),
        );
}

/// Take the entry [`mark_turn_answers_operator_prompt`] writes off a turn's
/// metadata again, and with it an overlay that then says nothing: the
/// metadata is left as it was before the entry was written.
pub(crate) fn unmark_turn_answers_operator_prompt(
    metadata: &mut meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
) {
    let Some(overlay) = metadata.turn_tool_overlay.as_mut() else {
        return;
    };
    let written = overlay
        .dispatch_context
        .remove(meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY)
        .is_some();
    // Only an overlay the entry made is taken away with it: an overlay a
    // caller gave stays, even an empty one.
    if written && *overlay == meerkat_core::service::TurnToolOverlay::default() {
        metadata.turn_tool_overlay = None;
    }
}

/// Order-independent fold of a batch's reasoning preferences: which levels
/// were preferred, whether any contributor set reasoning explicitly (its own
/// params, cleared or touching a reasoning knob, or its own turn-level
/// reasoning effort, set or cleared), and whether any
/// contributor went without a preference. A sticky value from an earlier
/// turn is session baseline, not a contributor's explicit setting.
#[derive(Debug, Clone, Default)]
struct ReasoningPreferenceConsensus {
    levels: std::collections::BTreeSet<meerkat_core::model_profile::capabilities::EffortLevel>,
    explicit: bool,
    unpreferred: bool,
}

impl ReasoningPreferenceConsensus {
    fn observe(&mut self, meta: &meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata) {
        let explicit = meta.reasoning_effort.is_some()
            || meta.provider_params.as_ref().is_some_and(
                meerkat_core::lifecycle::run_primitive::TurnMetadataOverride::decides_reasoning,
            );
        let preference = meta.request_reasoning.map(|preference| preference.level());
        self.explicit |= explicit;
        match preference {
            Some(level) => {
                self.levels.insert(level);
            }
            None if !explicit => self.unpreferred = true,
            None => {}
        }
    }

    /// `None` when no contributor preferred a level: the batch takes the
    /// path it always took.
    fn finish(self) -> Option<meerkat_core::lifecycle::run_primitive::ReasoningBatchDisposition> {
        use meerkat_core::lifecycle::run_primitive::ReasoningBatchDisposition;
        let mut levels = self.levels.into_iter();
        let first = levels.next()?;
        Some(if self.explicit {
            ReasoningBatchDisposition::SupersededByExplicit
        } else if levels.next().is_some() {
            ReasoningBatchDisposition::Conflicting
        } else if self.unpreferred {
            ReasoningBatchDisposition::MixedWithUnpreferred
        } else {
            ReasoningBatchDisposition::Apply(first)
        })
    }
}

#[derive(Debug, Clone, Default)]
enum IdentityFieldConsensus<T> {
    #[default]
    Unseen,
    Agreed(T),
    Conflicted,
}

impl<T: Eq> IdentityFieldConsensus<T> {
    fn observe(&mut self, candidate: Option<T>) {
        let Some(candidate) = candidate else {
            return;
        };
        match self {
            Self::Unseen => *self = Self::Agreed(candidate),
            Self::Agreed(current) if *current == candidate => {}
            Self::Agreed(_) => *self = Self::Conflicted,
            Self::Conflicted => {}
        }
    }

    fn finish(self) -> Option<T> {
        match self {
            Self::Agreed(value) => Some(value),
            Self::Unseen | Self::Conflicted => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct TranscriptIdentityConsensus {
    /// The interactions the batch's inputs name: a correlation, a
    /// caller-supplied id or caller context.
    interaction_id: IdentityFieldConsensus<InteractionId>,
    /// Plain prompts' own ids (`StampedInput::own_interaction`), which
    /// stamp the batch only when none of its inputs names an interaction.
    own_interaction_id: IdentityFieldConsensus<InteractionId>,
    run_id: IdentityFieldConsensus<RunId>,
    objective_id: IdentityFieldConsensus<meerkat_core::interaction::ObjectiveId>,
    turn_input: TurnInputConsensus,
}

/// Non-conversational turn-input authorship holds for the batch only when
/// every input carries the same one: a runtime-authored input batched with
/// conversational input makes a conversational turn, so absence is a value
/// here, not an unknown.
#[derive(Debug, Clone, Default)]
enum TurnInputConsensus {
    #[default]
    Unseen,
    Agreed(meerkat_core::types::TranscriptTurnInput),
    Conversational,
}

impl TurnInputConsensus {
    fn observe(&mut self, candidate: Option<meerkat_core::types::TranscriptTurnInput>) {
        *self = match (std::mem::take(self), candidate) {
            (Self::Unseen, Some(input)) => Self::Agreed(input),
            (Self::Agreed(current), Some(input)) if current == input => Self::Agreed(current),
            _ => Self::Conversational,
        };
    }

    fn finish(self) -> Option<meerkat_core::types::TranscriptTurnInput> {
        match self {
            Self::Agreed(input) => Some(input),
            Self::Unseen | Self::Conversational => None,
        }
    }
}

/// The requester a batch's inputs share. Absence is a value here: an input
/// without a requester and one with a requester never share a run, nor do
/// two inputs of different requesters (the machine's batch key keeps them
/// apart), so a disagreement fails the fold closed instead of naming a
/// requester the batch does not have. The same principal that one input
/// carried across a hop and another brought directly is carried for the
/// batch: a run is direct only when every one of its inputs is.
#[derive(Debug, Clone, Default)]
enum RequesterConsensus {
    #[default]
    Unseen,
    Agreed(Option<meerkat_core::types::TurnRequester>),
    Conflicted,
}

impl RequesterConsensus {
    fn observe(&mut self, candidate: Option<&meerkat_core::types::TurnRequester>) {
        use meerkat_core::types::TurnRequester;
        *self = match (std::mem::take(self), candidate) {
            (Self::Unseen, candidate) => Self::Agreed(candidate.cloned()),
            (Self::Agreed(None), None) => Self::Agreed(None),
            (Self::Agreed(Some(current)), Some(candidate))
                if current.principal() == candidate.principal() =>
            {
                Self::Agreed(Some(if current.is_carried() || candidate.is_carried() {
                    TurnRequester::carried(current.principal().clone())
                } else {
                    current
                }))
            }
            _ => Self::Conflicted,
        };
    }

    fn finish(
        self,
    ) -> Result<
        Option<meerkat_core::types::TurnRequester>,
        meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict,
    > {
        match self {
            Self::Unseen => Ok(None),
            Self::Agreed(requester) => Ok(requester),
            Self::Conflicted => Err(
                meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                    field: "transcript_identity.requester",
                    reason: "inputs of different requesters never share a run",
                },
            ),
        }
    }
}

impl TranscriptIdentityConsensus {
    fn observe(&mut self, identity: &TranscriptMessageIdentity, own_interaction: bool) {
        if own_interaction {
            self.own_interaction_id.observe(identity.interaction_id);
        } else {
            self.interaction_id.observe(identity.interaction_id);
        }
        self.run_id.observe(identity.run_id.clone());
        self.objective_id.observe(identity.objective_id);
        self.turn_input.observe(identity.turn_input);
    }

    fn finish(self) -> TranscriptMessageIdentity {
        // A prompt's own id never displaces an interaction another input
        // names: the named ids decide as they always did (agreeing ids give
        // that id, disagreeing ones none). Only a batch that names none takes
        // its prompts' own id, and only when there is exactly one.
        let interaction_id = match self.interaction_id {
            IdentityFieldConsensus::Unseen => self.own_interaction_id.finish(),
            named => named.finish(),
        };
        TranscriptMessageIdentity {
            realtime_origin: None,
            interaction_id,
            run_id: self.run_id.finish(),
            objective_id: self.objective_id.finish(),
            turn_input: self.turn_input.finish(),
            requester: None,
        }
    }
}

/// Attach the batch's typed peer-reply capabilities to the accumulated turn
/// metadata by composing a dispatch-context-only overlay into its turn tool
/// overlay. Mutates the single accumulator minted by [`for_input`] — this is
/// NOT a second `RuntimeTurnMetadata` construction site.
fn attach_peer_reply_capabilities(
    metadata: &mut meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
    context: meerkat_core::comms::PeerReplyDispatchContext,
) -> Result<(), meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    use meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict;

    let value = serde_json::to_value(&context).map_err(|error| {
        tracing::error!(
            error = %error,
            "typed peer reply dispatch context failed to serialize"
        );
        TurnMetadataMergeConflict {
            field: "turn_tool_overlay",
            reason: "peer reply dispatch context failed to serialize",
        }
    })?;
    let mut reply_overlay = meerkat_core::service::TurnToolOverlay::default();
    reply_overlay.dispatch_context.insert(
        meerkat_core::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
        value,
    );
    let composed = meerkat_core::service::TurnToolOverlay::compose(
        metadata.turn_tool_overlay.take(),
        reply_overlay,
    )
    .map_err(|error| {
        tracing::error!(
            error = %error,
            "peer reply overlay composition conflicted with an existing dispatch-context entry"
        );
        TurnMetadataMergeConflict {
            field: "turn_tool_overlay",
            reason: "peer reply dispatch context conflicted with an existing overlay entry",
        }
    })?;
    metadata.turn_tool_overlay = Some(composed);
    Ok(())
}

fn completion_terminal_observation(
    terminal: Option<&CoreApplyTerminal>,
) -> crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation {
    match terminal {
        Some(CoreApplyTerminal::RunResult(_)) => {
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::RunResult
        }
        Some(
            CoreApplyTerminal::CallbackPending { .. }
            | CoreApplyTerminal::CallbackBatchPending { .. },
        ) => crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::CallbackPending,
        Some(CoreApplyTerminal::MachineTerminalFailure { .. }) => {
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal
        }
        Some(CoreApplyTerminal::NoPendingBoundary) | None => {
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::NoResult
        }
    }
}

fn nondirected_completion_input_ids(
    input_ids: &[InputId],
    directed_interaction_ids: &[InteractionId],
) -> Vec<InputId> {
    let directed = directed_interaction_ids
        .iter()
        .map(|interaction_id| interaction_id.0)
        .collect::<std::collections::HashSet<_>>();
    input_ids
        .iter()
        .filter(|input_id| !directed.contains(&input_id.0))
        .cloned()
        .collect()
}

/// Persist one generated-authority receipt in an independently owned task.
///
/// Some stores complete their CAS on a blocking worker after the awaiting
/// runtime-loop future has been dropped. The child owns both the persistence
/// await and the immediate shell hydration, so cancellation cannot leave a
/// committed receipt looking pending in the live driver.
async fn persist_authorized_terminal_completion_owned(
    driver: &crate::meerkat_machine::SharedDriver,
    authorized: crate::completion::AuthorizedInputTerminalCompletion,
) -> Result<(), crate::RuntimeDriverError> {
    let driver = std::sync::Arc::clone(driver);
    let handoff = tokio::spawn(async move {
        driver
            .lock_owned()
            .await
            .finalize_input_terminal_completion_batch(authorized)
            .await
    });
    handoff.await.map_err(|error| {
        crate::RuntimeDriverError::Internal(format!(
            "owned terminal completion receipt task ended before publishing its outcome: {error}"
        ))
    })?
}

async fn persist_and_deliver_authorized_terminal_completion_owned(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: &crate::meerkat_machine::SharedCompletionRegistry,
    input_ids: Vec<InputId>,
    bundle: crate::completion::AuthorizedRuntimeTerminalBundle,
) -> Result<(), crate::RuntimeDriverError> {
    let driver = std::sync::Arc::clone(driver);
    let completions = std::sync::Arc::clone(completions);
    let handoff = tokio::spawn(async move {
        let mut driver = driver.lock_owned().await;
        driver
            .finalize_input_terminal_completion_batch(bundle.terminal_completion())
            .await?;
        drop(driver);
        let mut completions = completions.lock_owned().await;
        completions.resolve_authorized_runtime_terminal_bundle(input_ids, bundle);
        Ok::<(), crate::RuntimeDriverError>(())
    });
    handoff.await.map_err(|error| {
        crate::RuntimeDriverError::Internal(format!(
            "owned terminal completion delivery task ended before publishing its outcome: {error}"
        ))
    })?
}

/// What an EMPTY compaction outbox obliges the checkpoint refresh to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EmptyOutboxCheckpoint {
    /// Per-turn boundary path: the caller holds the exact snapshot bytes the
    /// run just committed and projects them itself when this reconciliation
    /// returns `None` (the `checkpoint_committed_session_snapshot` fallback),
    /// so reloading and recommitting the byte-identical document here was a
    /// second full-document cycle after EVERY successful persisted turn, for
    /// nothing. Two obligations are still preserved on this path:
    /// - the executor reconciliation still runs with the exact empty
    ///   authority set, unless a run's provisional tail stands: the durable
    ///   memory store uses it to abort stages left by a crash before
    ///   `RuntimeStore::atomic_apply`;
    /// - the SessionStore compatibility projection is still refreshed, by
    ///   the caller's own fallback over the in-memory committed bytes, which
    ///   are exactly what a reload would return under the turn's held driver
    ///   authority.
    SkipIdentityRefresh,
    /// Recovery paths (startup projection recovery, teardown): even an empty
    /// outbox reloads, recommits, and re-projects the authoritative
    /// snapshot. A crash between the runtime commit and its SessionStore
    /// projection leaves a stale compatibility row that only this refresh
    /// heals, and these callers discard the returned checkpoint, so no
    /// fallback would project it. While a run's provisional tail stands, the
    /// whole reconciliation, refresh included, waits for the tail to settle
    /// instead (see `reconcile_loaded_compaction_projection_outbox`).
    RefreshFromStore,
}

async fn reconcile_compaction_projection_outbox(
    driver: &crate::meerkat_machine::SharedDriver,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    empty_outbox: EmptyOutboxCheckpoint,
) -> Result<Option<Arc<Vec<u8>>>, crate::RuntimeDriverError> {
    let intents = {
        let driver = driver.lock().await;
        driver.load_pending_compaction_projections().await?
    };
    reconcile_loaded_compaction_projection_outbox(driver, executor, intents, empty_outbox).await
}

pub(crate) async fn reconcile_loaded_compaction_projection_outbox(
    driver: &crate::meerkat_machine::SharedDriver,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    intents: Vec<meerkat_core::CompactionProjectionIntent>,
    empty_outbox: EmptyOutboxCheckpoint,
) -> Result<Option<Arc<Vec<u8>>>, crate::RuntimeDriverError> {
    // A run's provisional tail stands over the committed base: a run resumed
    // from it, a run kept across a requeue stop, or a run whose round
    // commits a crash or an abnormal exit left. The tail can carry the
    // compaction projection intents of a rewrite inside the run: they reach
    // the outbox only when the tail is committed (at the run's boundary, or
    // by a recovery that commits it as interrupted), and leave with it when
    // it is discarded. Until the tail settles, nothing here touches them or
    // their memory stages:
    // - the executor's reconciliation would refuse the live session's
    //   tail-carried intents as missing from the outbox, would finalize
    //   nothing that is committed, and for an empty outbox would abort the
    //   stages the tail still owns;
    // - a WholeBlob refresh is refused by the store under the tail, and its
    //   checkpoint would replace the resumed actor's image with the committed
    //   base, which lacks the run's rounds;
    // - a finalization re-issues the committed authority under the tail, so
    //   the tail's base no longer matches and the run's next round commit and
    //   its promotion are refused.
    // The run's boundary promotes the tail, and the per-run reconciliation
    // after it finalizes the intents once. Stages a crash left without any
    // intent are aborted by the first reconciliation after the tail settles.
    let tail = {
        let driver = driver.lock().await;
        let tail_run = driver.provisional_tail_run().await?;
        tail_run.map(|run_id| {
            let owned = driver.resumable_run_id().as_ref() == Some(&run_id)
                || driver.current_run_id().as_ref() == Some(&run_id);
            (run_id, owned)
        })
    };
    if let Some((run_id, owned)) = tail {
        if owned {
            tracing::debug!(
                %run_id,
                intents = intents.len(),
                "compaction projection reconciliation deferred while the run's provisional tail stands"
            );
        } else {
            // Neither the marked run nor the current one owns this tail: a run
            // that ended without resuming left it, and its settlement did not
            // repair it. The next registration's recovery repairs it; until
            // then nothing reconciles, refreshes or finalizes.
            tracing::warn!(
                %run_id,
                intents = intents.len(),
                "compaction projection reconciliation deferred under a provisional tail no live run owns"
            );
        }
        return Ok(None);
    }
    // With no tail standing, always invoke the executor, including for an
    // empty outbox: the durable memory store uses the exact empty authority
    // set to abort stages left by a crash before RuntimeStore::atomic_apply.
    executor
        .reconcile_committed_compaction_projections(&intents)
        .await
        .map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "compaction projection reconciliation failed: {error}"
            ))
        })?;
    if intents.is_empty() && empty_outbox == EmptyOutboxCheckpoint::SkipIdentityRefresh {
        // Nothing was finalized, so the checkpoint refresh below would load
        // the committed snapshot, copy it unchanged
        // (`compatibility_checkpoint_after_compaction_finalize` is the
        // identity for an empty intent set), recommit the identical bytes,
        // and re-project them. `None` routes the caller onto its own
        // in-memory fallback projection instead; see
        // [`EmptyOutboxCheckpoint::SkipIdentityRefresh`] for the two
        // obligations this path keeps.
        return Ok(None);
    }
    let persistence_profile = {
        let driver = driver.lock().await;
        driver.session_persistence_profile()
    };
    if persistence_profile == Some(crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1)
    {
        // Head-canonical stores own the authoritative metadata-only mutation:
        // one exact transaction verifies the physical head, removes this
        // intent from the small canonical head, advances store authority,
        // and tombstones the outbox. Loading and recommitting a whole Session
        // here would both defeat O(delta) persistence and call an operation
        // that this profile deliberately refuses.
        for intent in &intents {
            let driver = driver.lock().await;
            driver
                .mark_compaction_projection_finalized(&intent.projection)
                .await?;
        }
        // That metadata-only commit is the store's, so the live actor never
        // prepared it: its HeadCanonical metadata baseline still names the
        // head that carried the intents, while its own session already
        // dropped them in the executor reconciliation above. Adopt the
        // committed head once every intent is finalized, or the actor's next
        // boundary preparation names a predecessor the store no longer holds.
        //
        // The adoption is best-effort. The finalization is durable either
        // way, and an actor that did not adopt it cannot commit over it: the
        // store refuses its next preparation and the turn resyncs from
        // durable state. So a refused adoption (an executor or session
        // service that does not implement it, an actor that just exited)
        // fails neither the committed run nor the runtime.
        if !intents.is_empty() {
            let authority = {
                let driver = driver.lock().await;
                driver.committed_head_canonical_authority().await
            };
            let adopted = match authority {
                Ok(authority) => executor
                    .acknowledge_compaction_finalization(&authority)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            if let Err(error) = adopted {
                tracing::warn!(
                    session_id = ?intents.first().map(|intent| intent.projection.session_id()),
                    %error,
                    "the live actor did not adopt the HeadCanonical compaction finalization; its next boundary preparation is refused and resyncs"
                );
            }
        }
        return Ok(None);
    }
    let authoritative_snapshot = {
        let driver = driver.lock().await;
        driver.load_compaction_checkpoint_snapshot().await?
    };
    let compatibility_checkpoint = if let Some(snapshot) = authoritative_snapshot {
        let cleaned = compatibility_checkpoint_after_compaction_finalize(snapshot, &intents)?;
        {
            let driver = driver.lock().await;
            driver
                .commit_compaction_checkpoint_snapshot(Arc::clone(&cleaned))
                .await?;
        }
        executor
            .checkpoint_committed_session_snapshot(Arc::clone(&cleaned))
            .await
            .map_err(|error| {
                crate::RuntimeDriverError::Internal(format!(
                    "failed to checkpoint authoritative runtime snapshot after compaction reconciliation: {error}"
                ))
            })?;
        Some(cleaned)
    } else {
        None
    };

    // The SessionStore row is a compatibility projection of the committed
    // runtime snapshot. The cleaned, freshly stamped runtime document lands
    // first, but keep the durable outbox pending until its SessionStore
    // projection succeeds. A failure therefore leaves one authoritative
    // runtime document plus an idempotent retry witness; cold recovery can
    // project the same content again without resurrecting the finalized
    // compaction intent.
    for intent in &intents {
        let driver = driver.lock().await;
        driver
            .mark_compaction_projection_finalized(&intent.projection)
            .await?;
    }
    Ok(compatibility_checkpoint)
}

async fn publish_committed_session_boundary(
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    authoritative_checkpoint: Option<Arc<Vec<u8>>>,
    committed_authority: Option<&crate::store::PreparedRuntimeSessionCommitResult>,
    prepared_boundary: Option<&meerkat_core::lifecycle::core_executor::BoundSessionCommit>,
) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
    if authoritative_checkpoint.is_some() {
        // WholeBlob compaction reconciliation already projected these exact
        // bytes through the executor.
        return Ok(());
    }
    let Some(prepared_boundary) = prepared_boundary else {
        return Ok(());
    };
    let Some(committed_authority) = committed_authority else {
        // `DriverEntry::Ephemeral` deliberately returns no store-issued
        // authority; its live Session is already the committed boundary.
        // Persistent drivers wrap every successful store result in `Some`, so
        // absence remains impossible for the authority-bearing profiles below.
        if prepared_boundary.provisional_promotion_receipt().is_some()
            || prepared_boundary.head_canonical().is_some()
        {
            return Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                "authority-bearing session boundary committed without store-owned authority"
                    .to_string(),
            ));
        }
        return Ok(());
    };
    if let Some(checkpoint) = prepared_boundary.provisional_promotion_receipt() {
        let committed_authority = committed_authority.authority().ok_or_else(|| {
            meerkat_core::lifecycle::CoreExecutorError::Internal(
                "provisional session promotion committed without store-owned authority".to_string(),
            )
        })?;
        if committed_authority.session_id() != checkpoint.session_id() {
            return Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                "provisional session promotion returned authority for another session".to_string(),
            ));
        }
        let (committed_store_revision, committed_authority_token) =
            match (checkpoint.authority(), committed_authority) {
                (
                    meerkat_core::RunCheckpointAuthority::WholeBlob(checkpoint),
                    crate::store::RuntimeSessionAuthority::WholeBlob(committed),
                ) if checkpoint.candidate_blob_sha256() == committed.blob_sha256()
                    && checkpoint
                        .base_store_revision()
                        .checked_add(1)
                        .is_some_and(|revision| revision == committed.store_revision()) =>
                {
                    (committed.store_revision(), committed.blob_sha256())
                }
                (
                    meerkat_core::RunCheckpointAuthority::HeadCanonical(checkpoint),
                    crate::store::RuntimeSessionAuthority::HeadCanonical(committed),
                ) if checkpoint.physical_head_token() == committed.committed_head_token()
                    && checkpoint
                        .physical_store_revision()
                        .checked_add(1)
                        .is_some_and(|revision| revision == committed.store_revision()) =>
                {
                    (committed.store_revision(), committed.committed_head_token())
                }
                _ => {
                    return Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                    "provisional session promotion returned a different profile or authority token"
                        .to_string(),
                ));
                }
            };
        return executor
            .acknowledge_committed_session_boundary(
                &meerkat_core::CommittedSessionBoundaryAuthority::Provisional {
                    session_id: committed_authority.session_id().clone(),
                    committed_store_revision,
                    committed_authority_token: committed_authority_token.to_string(),
                },
            )
            .await;
    }
    if prepared_boundary.head_canonical().is_some() {
        if committed_authority.profile()
            != crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1
        {
            return Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                "head-canonical prepared boundary returned a whole-blob authority".to_string(),
            ));
        }
        let authority = committed_authority.authority().ok_or_else(|| {
            meerkat_core::lifecycle::CoreExecutorError::Internal(
                "head-canonical session boundary committed without successor authority".to_string(),
            )
        })?;
        let head_authority = authority.head_canonical().ok_or_else(|| {
            meerkat_core::lifecycle::CoreExecutorError::Internal(
                "head-canonical prepared boundary returned a non-head authority".to_string(),
            )
        })?;
        let token = head_authority.committed_head_token();
        prepared_boundary
            .acknowledge_head_canonical_commit(token)
            .map_err(|error| {
                meerkat_core::lifecycle::CoreExecutorError::Internal(format!(
                    "committed head-canonical authority differed from prepared boundary: {error}"
                ))
            })?;
        return executor
            .acknowledge_committed_session_boundary(
                &meerkat_core::CommittedSessionBoundaryAuthority::HeadCanonical {
                    session_id: head_authority.session_id().clone(),
                    committed_head_token: token.to_string(),
                },
            )
            .await;
    }
    let prepared_artifact = prepared_boundary.whole_blob_artifact().map_err(|error| {
        meerkat_core::lifecycle::CoreExecutorError::Internal(format!(
            "failed to materialize committed whole-blob session boundary: {error}"
        ))
    })?;
    let committed_authority = committed_authority
        .authority()
        .and_then(crate::store::RuntimeSessionAuthority::whole_blob)
        .ok_or_else(|| {
            meerkat_core::lifecycle::CoreExecutorError::Internal(
                "whole-blob session boundary committed without store-owned WholeBlob authority"
                    .to_string(),
            )
        })?;
    let prepared_session = prepared_boundary.session().ok_or_else(|| {
        meerkat_core::lifecycle::CoreExecutorError::Internal(
            "ordinary WholeBlob finalization requires a sealed typed Session".to_string(),
        )
    })?;
    if committed_authority.session_id() != prepared_session.id()
        || committed_authority.blob_sha256() != prepared_artifact.row_sha256_token()
    {
        return Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
            "committed WholeBlob authority differed from the exact prepared artifact".to_string(),
        ));
    }
    executor
        .acknowledge_committed_session_boundary(
            &meerkat_core::CommittedSessionBoundaryAuthority::WholeBlob {
                session_id: committed_authority.session_id().clone(),
                committed_store_revision: committed_authority.store_revision(),
                committed_blob_sha256: committed_authority.blob_sha256().to_string(),
            },
        )
        .await
}

/// Abort every live pre-commit projection after a failed runtime boundary
/// commit.
///
/// `RuntimeStore::atomic_apply` is the final fallible persistence operation in
/// `commit_runtime_loop_run`, and its contract guarantees that an error leaves
/// none of the boundary writes visible. Startup also drains every previously
/// committed projection outbox before admitting work. Consequently no durable
/// authority can retain the live transcript, context events, or compaction
/// stages produced by this failed run: they must all be aborted. The one
/// exception is a compaction a run checkpoint already wrote into the run's
/// provisional tail: the agent leaves that rewrite and its stages to the
/// tail's settlement, which may still commit them.
async fn abort_rejected_run_projections_after_commit_failure(
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
) -> Result<(), crate::RuntimeDriverError> {
    executor
        .abort_rejected_run_projections()
        .await
        .map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "rejected runtime run projection abort failed: {error}"
            ))
        })
}

fn compatibility_checkpoint_after_compaction_finalize(
    snapshot: Arc<Vec<u8>>,
    finalized: &[meerkat_core::CompactionProjectionIntent],
) -> Result<Arc<Vec<u8>>, crate::RuntimeDriverError> {
    if finalized.is_empty() {
        return Ok(snapshot);
    }
    let mut session: meerkat_core::Session =
        serde_json::from_slice(snapshot.as_ref()).map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "committed runtime checkpoint is not a Session: {error}"
            ))
        })?;
    for intent in finalized {
        crate::store::complete_compaction_projection_intent(
            &mut session,
            &intent.projection,
        )
        .map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "failed to clear finalized compaction intent {} from compatibility checkpoint: {error}",
                intent.projection.revision()
            ))
        })?;
    }
    serde_json::to_vec(&session).map(Arc::new).map_err(|error| {
        crate::RuntimeDriverError::Internal(format!(
            "failed to serialize committed compatibility checkpoint: {error}"
        ))
    })
}

#[derive(Debug, thiserror::Error)]
enum InteractionTerminalPublicationError {
    #[error("retryable terminal publication failure: {0}")]
    Retryable(String),
    #[error("stale terminal publication authority: {0}")]
    StaleAuthority(String),
    #[error("terminal publication corruption: {0}")]
    Corrupt(String),
    /// A stored-only publication met a batch whose finalization needs a
    /// session checkpoint, which only an executor takes. Nothing of the
    /// batch was finalized.
    #[error("terminal publication needs an executor's session checkpoint: {0}")]
    CheckpointRequired(String),
}

/// What publishes a terminal batch: the runtime loop's executor or, for a
/// session no executor serves, a stored-only publication handle that writes
/// the session's durable event log. Only an executor checkpoints a session:
/// a stored-only publisher refuses a batch that needs a checkpoint, typed,
/// before anything of it is finalized, and never defers it.
pub(crate) enum TerminalPublisher<'a> {
    Executor(&'a mut dyn meerkat_core::lifecycle::CoreExecutor),
    StoredOnly(&'a dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle),
}

impl<'a> TerminalPublisher<'a> {
    async fn publish_interaction_terminals(
        &mut self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        match self {
            Self::Executor(executor) => executor.publish_interaction_terminals(events).await,
            Self::StoredOnly(handle) => handle.publish_interaction_terminals(events).await,
        }
    }

    /// The executor that checkpoints the session for a batch that needs it,
    /// or the typed refusal of a stored-only publisher.
    fn checkpointing_executor<'s>(
        &'s mut self,
        context: &str,
    ) -> Result<
        &'s mut (dyn meerkat_core::lifecycle::CoreExecutor + 'a),
        InteractionTerminalPublicationError,
    > {
        match self {
            Self::Executor(executor) => Ok(&mut **executor),
            Self::StoredOnly(_) => Err(InteractionTerminalPublicationError::CheckpointRequired(
                context.to_string(),
            )),
        }
    }
}

impl InteractionTerminalPublicationError {
    fn from_driver(context: &str, error: crate::RuntimeDriverError) -> Self {
        let detail = format!("{context}: {error}");
        match error {
            crate::RuntimeDriverError::NotReady { .. }
            | crate::RuntimeDriverError::BuildReleasePending { .. }
            | crate::RuntimeDriverError::NotFound { .. }
            | crate::RuntimeDriverError::Destroyed
            | crate::RuntimeDriverError::MaterializationRegistrationNotCurrent { .. }
            | crate::RuntimeDriverError::LiveContextBarrierRevoked { .. }
            | crate::RuntimeDriverError::ServedElsewhere { .. }
            | crate::RuntimeDriverError::HostingUnavailable { .. }
            | crate::RuntimeDriverError::DurableResumeHeld { .. }
            | crate::RuntimeDriverError::StaleAuthority { .. } => Self::StaleAuthority(detail),
            // A receipt-less terminal is a legitimate read verdict, but
            // terminal publication expects the receipt its run staged. A
            // refused reconfiguration is the request's own content, like a
            // failed validation: never retryable here. So is one whose
            // client build provider authentication prevented.
            crate::RuntimeDriverError::ValidationFailed { .. }
            | crate::RuntimeDriverError::ReasoningEffortRefused(_)
            | crate::RuntimeDriverError::ProviderAuthFailed(_)
            | crate::RuntimeDriverError::QueuedInputsRefused(_)
            | crate::RuntimeDriverError::ScopedContextGenerationNotAdvanced { .. }
            | crate::RuntimeDriverError::InputRefused { .. }
            | crate::RuntimeDriverError::RetainedResumeRefused { .. }
            | crate::RuntimeDriverError::InputIdempotencyConflict { .. }
            | crate::RuntimeDriverError::NoExistingAdmission { .. }
            | crate::RuntimeDriverError::RecoveryCorruption { .. }
            | crate::RuntimeDriverError::InputTerminalWithoutReceipt { .. }
            | crate::RuntimeDriverError::ScopedResultWithheld { .. }
            | crate::RuntimeDriverError::HostingClaimInvariantViolated { .. }
            | crate::RuntimeDriverError::ReloadOperationNotKept { .. }
            | crate::RuntimeDriverError::RecoveryRepairBlocked { .. } => Self::Corrupt(detail),
            crate::RuntimeDriverError::ControllerReadinessUnavailable { .. }
            | crate::RuntimeDriverError::ControllerInUse
            | crate::RuntimeDriverError::UnregisterFinalizationOutcomeUnknown { .. }
            | crate::RuntimeDriverError::InputTerminalNotYetReadable { .. }
            | crate::RuntimeDriverError::UnregisterInProgress { .. }
            | crate::RuntimeDriverError::RuntimeStopInProgress { .. }
            | crate::RuntimeDriverError::InterruptDispatchOutcomeUnknown { .. }
            | crate::RuntimeDriverError::RuntimeTerminalPublicationInProgress { .. }
            | crate::RuntimeDriverError::InterruptDispatchPanicked { .. }
            | crate::RuntimeDriverError::RecoveryBackoff { .. }
            | crate::RuntimeDriverError::ConsentOwnerLossUnsettled { .. }
            | crate::RuntimeDriverError::MaterializationRegistrationOwned { .. }
            | crate::RuntimeDriverError::Internal(_) => Self::Retryable(detail),
        }
    }

    fn from_generated_authority(context: &str, error: crate::RuntimeDriverError) -> Self {
        match error {
            crate::RuntimeDriverError::ControllerReadinessUnavailable { .. }
            | crate::RuntimeDriverError::ControllerInUse => {
                Self::Retryable(format!("{context}: {error}"))
            }
            crate::RuntimeDriverError::NotReady { .. }
            | crate::RuntimeDriverError::BuildReleasePending { .. }
            | crate::RuntimeDriverError::NotFound { .. }
            | crate::RuntimeDriverError::Destroyed
            | crate::RuntimeDriverError::StaleAuthority { .. } => {
                Self::StaleAuthority(format!("{context}: {error}"))
            }
            other => Self::Corrupt(format!("{context}: {other}")),
        }
    }

    /// The driver error a caller outside the runtime loop reports for a
    /// failed recovered-terminal drain.
    fn into_driver_error(self) -> crate::RuntimeDriverError {
        match self {
            Self::Retryable(detail) => crate::RuntimeDriverError::Internal(detail),
            Self::StaleAuthority(reason) => crate::RuntimeDriverError::StaleAuthority { reason },
            Self::Corrupt(reason) => crate::RuntimeDriverError::RecoveryCorruption { reason },
            Self::CheckpointRequired(reason) => {
                crate::RuntimeDriverError::ValidationFailed { reason }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn finalize_publish_and_resolve_runtime_terminals(
    driver: &crate::meerkat_machine::SharedDriver,
    post_commit_hooks: &std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    authority_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    teardown_slot: &RuntimeLoopTeardownSlot,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    input_ids: &[InputId],
    interaction_ids: &[InteractionId],
    run_id: &RunId,
    terminal_observation: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    terminal: Option<&CoreApplyTerminal>,
    finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
    finalization_error: Option<meerkat_core::TurnErrorMetadata>,
) -> Result<(), InteractionTerminalPublicationError> {
    let batch_key = crate::input_state::InteractionTerminalBatchKey::Run {
        run_id: run_id.clone(),
    };
    let (persisted_input_ids, persisted_interaction_ids) = if interaction_ids.is_empty() {
        (input_ids.to_vec(), Vec::new())
    } else {
        let candidate_owner_input_id = interaction_ids
            .iter()
            .min_by_key(|interaction_id| interaction_id.0)
            .map(|interaction_id| InputId::from_uuid(interaction_id.0))
            .ok_or_else(|| {
                InteractionTerminalPublicationError::Corrupt(
                    "directed terminal batch lost its candidate owner".to_string(),
                )
            })?;
        driver
            .lock()
            .await
            .interaction_terminal_batch_for_owner(&candidate_owner_input_id)
            .map_err(|error| {
                InteractionTerminalPublicationError::from_driver(
                    "failed to load committed interaction terminal batch",
                    error,
                )
            })?
    };
    let result = publish_authorized_runtime_terminal_batch(
        driver,
        post_commit_hooks,
        completions,
        Some(authority_guard),
        &mut TerminalPublisher::Executor(&mut *executor),
        &persisted_input_ids,
        &persisted_interaction_ids,
        &batch_key,
        terminal_observation,
        terminal,
        None,
        finalization,
        finalization_error,
        None,
    )
    .await;
    if result.is_ok() && interaction_ids.is_empty() {
        teardown_slot.clear_pending_nondirected_run_terminal(run_id);
    }
    result
}

/// How long a runtime loop waits for an owned boundary commit or run
/// terminalization of a persistent session before it stops waiting: the
/// store's declared commit outcome deadline, with the session durability
/// health that a missed deadline degrades. Read once when the loop starts,
/// before any of its commits can hold the session driver lock. An input
/// admission reads the same declaration from the driver it holds before its
/// owned store write.
#[derive(Clone)]
pub(crate) struct RuntimeLoopCommitDeadline {
    deadline: std::time::Duration,
    durability_health: crate::meerkat_machine::DurabilityHealthHandle,
}

impl RuntimeLoopCommitDeadline {
    pub(crate) fn new(
        deadline: std::time::Duration,
        durability_health: crate::meerkat_machine::DurabilityHealthHandle,
    ) -> Self {
        Self {
            deadline,
            durability_health,
        }
    }

    /// The declared deadline.
    pub(crate) fn deadline(&self) -> std::time::Duration {
        self.deadline
    }

    /// The session durability health a missed deadline degrades.
    pub(crate) fn durability_health(&self) -> &crate::meerkat_machine::DurabilityHealthHandle {
        &self.durability_health
    }

    /// The same declaration measured in busy windows of `window` instead of
    /// [`crate::store::COMMIT_BUSY_WINDOW`] (test support). Every declaration
    /// is a sum of busy windows, so this shortens each of them; it does not
    /// replace the store's declaration.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_busy_window(self, window: std::time::Duration) -> Self {
        let scale = window.as_secs_f64() / crate::store::COMMIT_BUSY_WINDOW.as_secs_f64();
        Self {
            deadline: self.deadline.mul_f64(scale),
            ..self
        }
    }
}

/// What the runtime loop learned from an owned commit or terminalization
/// child.
enum OwnedRuntimeLoopChildWait<T> {
    /// The child reported its outcome and handed M back.
    Settled(crate::tokio::sync::OwnedMutexGuard<()>, T),
    /// The store reported no durable outcome within its declared deadline.
    /// The loop stopped waiting and marked the session reload-required; the
    /// child keeps running, keeps M, and settles its carrier when the store
    /// answers.
    PastDeadline,
}

#[derive(Clone, Copy)]
enum OwnedRuntimeLoopChild {
    Commit,
    Terminalization,
}

impl OwnedRuntimeLoopChild {
    fn name(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Terminalization => "terminalization",
        }
    }

    fn deadline_operation(self) -> &'static str {
        match self {
            Self::Commit => "runtime_commit_deadline",
            Self::Terminalization => "runtime_terminalization_deadline",
        }
    }

    fn mark_past_deadline(self, teardown_slot: &RuntimeLoopTeardownSlot, run_id: &RunId) -> bool {
        match self {
            Self::Commit => teardown_slot.mark_owned_commit_past_deadline(run_id),
            Self::Terminalization => teardown_slot.mark_owned_terminalization_past_deadline(run_id),
        }
    }

    fn settled<T, E: std::fmt::Display>(
        self,
        joined: Result<(crate::tokio::sync::OwnedMutexGuard<()>, T), E>,
    ) -> Result<OwnedRuntimeLoopChildWait<T>, crate::RuntimeDriverError> {
        joined
            .map(|(guard, outcome)| OwnedRuntimeLoopChildWait::Settled(guard, outcome))
            .map_err(|error| {
                crate::RuntimeDriverError::Internal(format!(
                    "owned runtime-loop {} task ended before publishing its outcome: {error}",
                    self.name()
                ))
            })
    }
}

/// Wait for an owned commit or terminalization child, within the runtime
/// loop's commit outcome deadline when the session has one.
///
/// The child is never aborted: it owns M and the payload, and a store may
/// commit on a blocking worker that dropping an await cannot stop. Past the
/// deadline this moves the run's carrier to its past-deadline state, marks
/// the session reload-required, and detaches the child, so the session's
/// other work ends typed instead of waiting behind a store that never
/// answers. It takes neither M nor the session driver lock.
async fn wait_for_owned_runtime_loop_child<T>(
    task: tokio::task::JoinHandle<(crate::tokio::sync::OwnedMutexGuard<()>, T)>,
    commit_deadline: Option<&RuntimeLoopCommitDeadline>,
    child: OwnedRuntimeLoopChild,
    teardown_slot: &RuntimeLoopTeardownSlot,
    run_id: &RunId,
) -> Result<OwnedRuntimeLoopChildWait<T>, crate::RuntimeDriverError> {
    let Some(commit_deadline) = commit_deadline else {
        return child.settled(task.await);
    };
    let mut task = std::pin::pin!(task);
    let warn_after = commit_deadline.deadline / 2;
    if let Ok(joined) = tokio::time::timeout(warn_after, task.as_mut()).await {
        return child.settled(joined);
    }
    tracing::warn!(
        %run_id,
        waited = ?warn_after,
        deadline = ?commit_deadline.deadline,
        "runtime {} has not reported its durable outcome yet",
        child.name()
    );
    if let Ok(joined) = tokio::time::timeout(
        commit_deadline.deadline.saturating_sub(warn_after),
        task.as_mut(),
    )
    .await
    {
        return child.settled(joined);
    }
    if !child.mark_past_deadline(teardown_slot, run_id) {
        // The child settled its carrier as the deadline passed: the outcome
        // is known, and the child is about to hand M back.
        return child.settled(task.await);
    }
    commit_deadline.durability_health.mark_reload_required(
        child.deadline_operation(),
        format!(
            "run {run_id}: the store reported no durable outcome within {:?}; the {} may still land",
            commit_deadline.deadline,
            child.name()
        ),
    );
    // Returning drops the join handle, which detaches the child: it keeps M
    // and the payload until the store answers, then settles its carrier.
    Ok(OwnedRuntimeLoopChildWait::PastDeadline)
}

/// The typed, retryable refusal of a reload while a run's commit or
/// terminalization is past its outcome deadline and the store has not
/// answered yet.
fn past_deadline_reload_refusal(child: &str, run_id: &RunId) -> crate::RuntimeDriverError {
    crate::RuntimeDriverError::RecoveryRepairBlocked {
        evidence_digest: None,
        reason: format!(
            "runtime {child} of run {run_id} has not reported its durable outcome; retry the reload after it does"
        ),
    }
}

/// Fail the process-local completion waiters of a run whose commit or
/// terminalization passed its outcome deadline. The inputs stay durably
/// admitted; the reload tells their outcome.
async fn fail_durable_outcome_unknown_waiters(
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    input_ids: &[InputId],
    run_id: &RunId,
) {
    if let Some(completions) = completions {
        completions.lock().await.fail_inputs(
            input_ids.iter().cloned(),
            crate::completion::CompletionWaitError::DurableOutcomeUnknown {
                run_id: run_id.clone(),
            },
        );
    }
}

enum OwnedRuntimeLoopCommitOutcome {
    Committed(Option<crate::store::PreparedRuntimeSessionCommitResult>),
    Rejected(String),
    CleanupCarrierCorrupt(String),
}

/// Own the persistence await and synchronous non-directed recovery-carrier
/// transition independently of the runtime-loop task.
///
/// Some stores execute `atomic_apply` on a blocking worker. Cancelling the
/// outer loop can drop its await while that worker still commits, so staging a
/// carrier only after the await is too late. This child owns M, the full commit
/// payload, and the teardown slot: it installs `PreparingPersistence` before
/// the persistence await, clears it on a typed rejection, and marks it
/// `Persisted` in the same child before releasing M.
#[allow(clippy::too_many_arguments)]
async fn commit_runtime_loop_output_owned(
    authority_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    teardown_slot: std::sync::Arc<RuntimeLoopTeardownSlot>,
    driver: crate::meerkat_machine::SharedDriver,
    run_id: RunId,
    input_ids: Vec<InputId>,
    receipt: meerkat_core::lifecycle::RunBoundaryReceiptDraft,
    // Disjoint sealed carrier: WholeBlob keeps typed/byte authority paired;
    // HeadCanonical carries only the bounded mutation and successor authority.
    committed: Option<meerkat_core::lifecycle::core_executor::BoundSessionCommit>,
    directed_interaction_ids: Vec<InteractionId>,
    terminal: Option<CoreApplyTerminal>,
    machine_terminal_error: Option<meerkat_core::TurnErrorMetadata>,
    retain_nondirected_carrier: bool,
    commit_deadline: Option<&RuntimeLoopCommitDeadline>,
    completion_carry: Option<RuntimeLoopCompletionCarry>,
) -> Result<OwnedRuntimeLoopChildWait<OwnedRuntimeLoopCommitOutcome>, crate::RuntimeDriverError> {
    let waiting_slot = std::sync::Arc::clone(&teardown_slot);
    let waiting_run_id = run_id.clone();
    let task = tokio::spawn(async move {
        if let Err(error) = teardown_slot.stage_owned_commit_in_flight(&run_id) {
            return (
                authority_guard,
                OwnedRuntimeLoopCommitOutcome::Rejected(format!(
                    "failed to stage owned runtime commit cleanup carrier: {error}"
                )),
            );
        }
        if retain_nondirected_carrier {
            let carrier = PendingNondirectedRunTerminal {
                phase: PendingNondirectedRunTerminalPhase::PreparingPersistence,
                input_ids: input_ids.clone(),
                run_id: run_id.clone(),
                terminal: terminal.clone(),
                terminal_observation: completion_terminal_observation(terminal.as_ref()),
                completion_error_metadata: machine_terminal_error.clone(),
            };
            if let Err(error) = teardown_slot.stage_prepared_nondirected_run_terminal(carrier) {
                let cleanup_error = teardown_slot
                    .mark_owned_commit_rejected_abort_pending(&run_id)
                    .err();
                let outcome = match cleanup_error {
                    Some(cleanup_error) => {
                        OwnedRuntimeLoopCommitOutcome::CleanupCarrierCorrupt(format!(
                            "failed to stage non-directed commit recovery carrier: {error}; rejected-commit cleanup carrier also failed: {cleanup_error}"
                        ))
                    }
                    None => OwnedRuntimeLoopCommitOutcome::Rejected(format!(
                        "failed to stage non-directed commit recovery carrier: {error}"
                    )),
                };
                return (authority_guard, outcome);
            }
        }

        let commit_result = if let Some(error) = machine_terminal_error {
            match committed {
                Some(committed) => crate::meerkat_machine::commit_machine_terminal_run(
                    &driver,
                    run_id.clone(),
                    error,
                    crate::meerkat_machine::driver::MachineTerminalAppliedDraft {
                        receipt,
                        session: committed,
                    },
                )
                .await
                .map_err(|error| error.to_string()),
                None => {
                    Err("machine-terminal apply omitted the required session snapshot".to_string())
                }
            }
        } else {
            let committed_run = crate::meerkat_machine::commit_runtime_loop_run(
                &driver,
                run_id.clone(),
                input_ids,
                receipt,
                committed,
                directed_interaction_ids,
                terminal.as_ref(),
            )
            .await
            .map_err(|error| error.to_string());
            // The run committed as completed: the job ends its boundaries
            // placed in a request are taken now, in this child, which still
            // holds the session's mutation gate. The loop reads the feed for
            // a wake and starts the next run only after this child returns,
            // so both see the ends as taken. The machine-terminal commit
            // above is a failed run and takes nothing.
            if committed_run.is_ok()
                && let Some(completion_carry) = completion_carry.as_ref()
            {
                completion_carry.take_for_completed_run(&run_id).await;
            }
            committed_run
        };

        let outcome = match commit_result {
            Ok(committed_authority) => {
                if retain_nondirected_carrier {
                    match teardown_slot.mark_nondirected_run_terminal_persisted(&run_id) {
                        Ok(()) => match teardown_slot.clear_owned_commit_in_flight(&run_id) {
                            Ok(()) => OwnedRuntimeLoopCommitOutcome::Committed(committed_authority),
                            Err(error) => OwnedRuntimeLoopCommitOutcome::CleanupCarrierCorrupt(
                                error.to_string(),
                            ),
                        },
                        Err(error) => {
                            // Keep InFlight intact. The durable commit may
                            // already exist, so teardown must fail closed; it
                            // may not reinterpret this as a rejected boundary.
                            OwnedRuntimeLoopCommitOutcome::CleanupCarrierCorrupt(error.to_string())
                        }
                    }
                } else {
                    match teardown_slot.clear_owned_commit_in_flight(&run_id) {
                        Ok(()) => OwnedRuntimeLoopCommitOutcome::Committed(committed_authority),
                        Err(error) => {
                            OwnedRuntimeLoopCommitOutcome::CleanupCarrierCorrupt(error.to_string())
                        }
                    }
                }
            }
            Err(error) => match teardown_slot.mark_owned_commit_rejected_abort_pending(&run_id) {
                Ok(()) => OwnedRuntimeLoopCommitOutcome::Rejected(error),
                Err(cleanup_error) => {
                    OwnedRuntimeLoopCommitOutcome::CleanupCarrierCorrupt(format!(
                        "runtime commit rejected with {error}; cleanup carrier also failed: {cleanup_error}"
                    ))
                }
            },
        };
        (authority_guard, outcome)
    });

    wait_for_owned_runtime_loop_child(
        task,
        commit_deadline,
        OwnedRuntimeLoopChild::Commit,
        &waiting_slot,
        &waiting_run_id,
    )
    .await
}

enum OwnedRuntimeLoopTerminalization {
    Cancelled,
    Failed {
        failure: CoreApplyFailureCause,
        /// What the machine does with this run's staged contributors. Only the
        /// loop knows whether the executor answered or whether the loop gave up
        /// on it while an `apply` it can no longer observe may still land.
        contributor_disposition: crate::meerkat_machine::FailedRunContributorDisposition,
    },
}

enum OwnedRuntimeLoopTerminalizationOutcome {
    Persisted,
    Rejected(String),
    CleanupCarrierCorrupt(String),
}

/// Own a failed/cancelled run's mutable driver boundary independently of the
/// runtime-loop future. Persistent drivers update their live projection before
/// awaiting the store, so dropping the caller during that await could otherwise
/// expose uncommitted terminal state or strand contributors that became
/// inactive. This child receives M before its first pollable persistence point,
/// stages every in-process recovery carrier, and does not release M until the
/// store result and carrier transition agree.
#[allow(clippy::too_many_arguments)]
async fn realize_runtime_loop_terminal_owned(
    authority_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    teardown_slot: std::sync::Arc<RuntimeLoopTeardownSlot>,
    driver: crate::meerkat_machine::SharedDriver,
    run_id: RunId,
    nondirected_completion_input_ids: Vec<InputId>,
    has_directed_inputs: bool,
    terminalization: OwnedRuntimeLoopTerminalization,
    commit_deadline: Option<&RuntimeLoopCommitDeadline>,
) -> Result<
    OwnedRuntimeLoopChildWait<OwnedRuntimeLoopTerminalizationOutcome>,
    crate::RuntimeDriverError,
> {
    let waiting_slot = std::sync::Arc::clone(&teardown_slot);
    let waiting_run_id = run_id.clone();
    let task = tokio::spawn(async move {
        if let Err(error) = teardown_slot.stage_owned_terminalization_in_flight(&run_id) {
            return (
                authority_guard,
                OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(error.to_string()),
            );
        }
        let retain_nondirected_carrier = !nondirected_completion_input_ids.is_empty();
        if retain_nondirected_carrier {
            let carrier = PendingNondirectedRunTerminal {
                phase: PendingNondirectedRunTerminalPhase::PreparingPersistence,
                input_ids: nondirected_completion_input_ids,
                run_id: run_id.clone(),
                terminal: None,
                terminal_observation: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
                completion_error_metadata: None,
            };
            if let Err(error) = teardown_slot.stage_prepared_nondirected_run_terminal(carrier) {
                let _ = teardown_slot.clear_owned_terminalization_in_flight(&run_id);
                return (
                    authority_guard,
                    OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(
                        error.to_string(),
                    ),
                );
            }
        }

        let (realization, completion_reason) = match terminalization {
            OwnedRuntimeLoopTerminalization::Cancelled => (
                crate::meerkat_machine::cancel_runtime_loop_run(&driver, run_id.clone())
                    .await
                    .map_err(|error| error.to_string()),
                RunFailureCompletionDetail::from("runtime run cancelled".to_string()),
            ),
            OwnedRuntimeLoopTerminalization::Failed {
                failure,
                contributor_disposition,
            } => {
                let completion_reason = RunFailureCompletionDetail::of_apply_failure(&failure);
                (
                    crate::meerkat_machine::fail_runtime_loop_run(
                        &driver,
                        run_id.clone(),
                        failure,
                        contributor_disposition,
                    )
                    .await
                    .map_err(|error| error.to_string()),
                    completion_reason,
                )
            }
        };

        let outcome = match realization {
            Ok(()) => {
                let nondirected_carrier_result = if retain_nondirected_carrier {
                    let completion_error_metadata = {
                        let driver_guard = driver.lock().await;
                        machine_terminal_completion_error(&driver_guard, completion_reason)
                    };
                    completion_error_metadata
                        .and_then(|metadata| {
                            teardown_slot
                                .set_nondirected_run_terminal_completion_error(&run_id, metadata)
                        })
                        .and_then(|()| {
                            teardown_slot.mark_nondirected_run_terminal_persisted(&run_id)
                        })
                } else {
                    Ok(())
                };
                match nondirected_carrier_result.and_then(|()| {
                    if has_directed_inputs {
                        teardown_slot.mark_owned_terminalization_directed_drain_pending(&run_id)
                    } else {
                        teardown_slot.clear_owned_terminalization_in_flight(&run_id)
                    }
                }) {
                    Ok(()) => OwnedRuntimeLoopTerminalizationOutcome::Persisted,
                    Err(error) => {
                        // The store may already contain the terminalized run.
                        // Retain every surviving carrier so teardown fails
                        // closed rather than publishing a runless replacement.
                        OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(
                            error.to_string(),
                        )
                    }
                }
            }
            Err(error) => match teardown_slot.clear_owned_terminalization_in_flight(&run_id) {
                Ok(()) => {
                    teardown_slot.clear_pending_nondirected_run_terminal(&run_id);
                    OwnedRuntimeLoopTerminalizationOutcome::Rejected(error)
                }
                Err(cleanup_error) => {
                    OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(format!(
                        "runtime terminalization rejected with {error}; cleanup carrier also failed: {cleanup_error}"
                    ))
                }
            },
        };
        (authority_guard, outcome)
    });

    wait_for_owned_runtime_loop_child(
        task,
        commit_deadline,
        OwnedRuntimeLoopChild::Terminalization,
        &waiting_slot,
        &waiting_run_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn publish_authorized_runtime_terminal_batch(
    driver: &crate::meerkat_machine::SharedDriver,
    post_commit_hooks: &std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    authority_guard: Option<crate::tokio::sync::OwnedMutexGuard<()>>,
    publisher: &mut TerminalPublisher<'_>,
    input_ids: &[InputId],
    interaction_ids: &[InteractionId],
    batch_key: &crate::input_state::InteractionTerminalBatchKey,
    terminal_observation: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    terminal: Option<&CoreApplyTerminal>,
    runtime_termination_reason: Option<&str>,
    finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
    finalization_error: Option<meerkat_core::TurnErrorMetadata>,
    already_finalized_events: Option<&[meerkat_core::event::AgentEvent]>,
) -> Result<(), InteractionTerminalPublicationError> {
    let terminal_completion_witness = driver
        .lock()
        .await
        .input_terminal_completion_authorization_witness(input_ids)
        .map_err(|error| {
            InteractionTerminalPublicationError::from_driver(
                "exact terminal completion batch authorization failed",
                error,
            )
        })?;
    // A non-directed batch has no durable event/outbox carrier. Acquire the
    // driver and completion guards in canonical order before consuming its
    // one-shot generated authority, then synchronously transfer both guards
    // and the bundle to an independently owned task. Cancelling the outer
    // runtime loop can no longer let unregister overwrite this result with a
    // later RuntimeTerminated delivery.
    if interaction_ids.is_empty() {
        let Some(completions) = completions else {
            let _authority_guard = authority_guard;
            let authority = crate::meerkat_machine::driver::machine_resolve_runtime_completion_result_for_batch(
                &*driver.lock().await,
                &terminal_completion_witness,
                batch_key.run_id(),
                terminal_observation,
                finalization,
            )
            .map_err(|error| {
                InteractionTerminalPublicationError::from_generated_authority(
                    "generated non-directed terminal authority missing",
                    error,
                )
            })?;
            let bundle = crate::completion::authorize_runtime_terminal_bundle(
                interaction_ids,
                terminal,
                authority,
                terminal_completion_witness,
                finalization_error,
                runtime_termination_reason,
            )
            .map_err(|error| {
                InteractionTerminalPublicationError::Corrupt(format!(
                    "non-directed terminal projection failed: {error}"
                ))
            })?;
            persist_authorized_terminal_completion_owned(driver, bundle.terminal_completion())
                .await
                .map_err(|error| {
                    InteractionTerminalPublicationError::from_driver(
                        "non-directed terminal completion receipt persistence failed",
                        error,
                    )
                })?;
            return Ok(());
        };
        let Some(authority_guard) = authority_guard else {
            return Err(InteractionTerminalPublicationError::Corrupt(
                "non-directed terminal handoff lost its exact runtime authority guard".to_string(),
            ));
        };
        let driver = std::sync::Arc::clone(driver);
        let completions = std::sync::Arc::clone(completions);
        let owned_input_ids = input_ids.to_vec();
        let owned_run_id = batch_key.run_id().cloned();
        let owned_terminal = terminal.cloned();
        let owned_runtime_termination_reason = runtime_termination_reason.map(str::to_string);
        let owned_terminal_completion_witness = terminal_completion_witness;
        let handoff = tokio::spawn(async move {
            let _authority_guard = authority_guard;
            let driver_guard = driver.lock_owned().await;
            let completion_guard = completions.lock_owned().await;
            let authority =
                crate::meerkat_machine::driver::machine_resolve_runtime_completion_result_for_batch(
                    &driver_guard,
                    &owned_terminal_completion_witness,
                    owned_run_id.as_ref(),
                    terminal_observation,
                    finalization,
                )
                .map_err(|error| {
                    InteractionTerminalPublicationError::from_generated_authority(
                        "generated non-directed terminal authority missing",
                        error,
                    )
                })?;
            let bundle = crate::completion::authorize_runtime_terminal_bundle(
                &[],
                owned_terminal.as_ref(),
                authority,
                owned_terminal_completion_witness,
                finalization_error,
                owned_runtime_termination_reason.as_deref(),
            )
            .map_err(|error| {
                InteractionTerminalPublicationError::Corrupt(format!(
                    "non-directed terminal projection failed: {error}"
                ))
            })?;
            let mut driver_guard = driver_guard;
            driver_guard
                .finalize_input_terminal_completion_batch(bundle.terminal_completion())
                .await
                .map_err(|error| {
                    InteractionTerminalPublicationError::from_driver(
                        "non-directed terminal completion receipt persistence failed",
                        error,
                    )
                })?;
            let _driver_guard = driver_guard;
            let mut completion_guard = completion_guard;
            completion_guard.resolve_authorized_runtime_terminal_bundle(owned_input_ids, bundle);
            Ok::<(), InteractionTerminalPublicationError>(())
        });
        return handoff.await.map_err(|error| {
            InteractionTerminalPublicationError::Corrupt(format!(
                "owned non-directed completion handoff failed: {error}"
            ))
        })?;
    }

    let authority =
        crate::meerkat_machine::driver::machine_resolve_runtime_completion_result_for_batch(
            &*driver.lock().await,
            &terminal_completion_witness,
            batch_key.run_id(),
            terminal_observation,
            finalization,
        )
        .map_err(|error| {
            InteractionTerminalPublicationError::from_generated_authority(
                "generated interaction terminal authority missing",
                error,
            )
        })?;
    let bundle = crate::completion::authorize_runtime_terminal_bundle(
        interaction_ids,
        terminal,
        authority,
        terminal_completion_witness,
        finalization_error,
        runtime_termination_reason,
    )
    .map_err(|error| {
        InteractionTerminalPublicationError::Corrupt(format!(
            "interaction terminal projection failed: {error}"
        ))
    })?;
    persist_authorized_terminal_completion_owned(driver, bundle.terminal_completion())
        .await
        .map_err(|error| {
            InteractionTerminalPublicationError::from_driver(
                "terminal completion receipt persistence failed",
                error,
            )
        })?;
    // The receipt is final and readable from here, but completion waiters are
    // resolved only after the interaction terminals publish below, which a
    // transient failure can delay. Wake every receipt waiter now, so a
    // receipt wait resolves at finalization instead of parking until
    // publication. A waiter that read the input pending registered its
    // observer under the driver lock before this persist, so it is woken.
    if let Some(completions) = completions {
        completions
            .lock()
            .await
            .wake_receipt_less_terminal_observers(input_ids.iter().cloned());
    }
    let events = bundle.interaction_events();
    let observations = events
        .iter()
        .filter_map(meerkat_core::HookObservation::from_committed_agent_event)
        .collect::<Vec<_>>();

    if !events.is_empty() {
        let candidate_owner_input_id = match batch_key {
            crate::input_state::InteractionTerminalBatchKey::Run { .. } => interaction_ids
                .first()
                .map(|interaction_id| InputId::from_uuid(interaction_id.0))
                .ok_or_else(|| {
                    InteractionTerminalPublicationError::Corrupt(
                        "interaction terminal event batch lost its candidate-owner input"
                            .to_string(),
                    )
                })?,
            crate::input_state::InteractionTerminalBatchKey::RuntimeTermination {
                candidate_owner_input_id,
            } => candidate_owner_input_id.clone(),
        };
        if let Some(finalized) = already_finalized_events {
            let mut expected = std::collections::BTreeMap::new();
            for event in events {
                let interaction_id = crate::input_state::interaction_terminal_event_id(event)
                    .ok_or_else(|| {
                        InteractionTerminalPublicationError::Corrupt(
                            "authorized terminal bundle emitted a non-terminal".to_string(),
                        )
                    })?;
                let digest = crate::input_state::interaction_terminal_payload_digest(event)
                    .map_err(InteractionTerminalPublicationError::Corrupt)?;
                if expected.insert(interaction_id.0, digest).is_some() {
                    return Err(InteractionTerminalPublicationError::Corrupt(
                        "authorized terminal bundle repeated an interaction id".to_string(),
                    ));
                }
            }
            let mut recovered = std::collections::BTreeMap::new();
            for event in finalized {
                let interaction_id = crate::input_state::interaction_terminal_event_id(event)
                    .ok_or_else(|| {
                        InteractionTerminalPublicationError::Corrupt(
                            "recovered outbox carried a non-terminal event".to_string(),
                        )
                    })?;
                let digest = crate::input_state::interaction_terminal_payload_digest(event)
                    .map_err(InteractionTerminalPublicationError::Corrupt)?;
                if recovered.insert(interaction_id.0, digest).is_some() {
                    return Err(InteractionTerminalPublicationError::Corrupt(
                        "recovered outbox repeated an interaction id".to_string(),
                    ));
                }
            }
            if expected != recovered {
                return Err(InteractionTerminalPublicationError::Corrupt(
                    "recovered finalized outbox did not match generated terminal authority"
                        .to_string(),
                ));
            }
        } else {
            let mut driver = driver.lock().await;
            driver
                .finalize_interaction_terminal_outboxes(
                    &candidate_owner_input_id,
                    events,
                    finalization,
                )
                .await
                .map_err(|error| {
                    InteractionTerminalPublicationError::from_driver(
                        "interaction terminal outbox finalization failed",
                        error,
                    )
                })?;
        }
        let receipts = publisher
            .publish_interaction_terminals(events)
            .await
            .map_err(|error| {
                InteractionTerminalPublicationError::Retryable(format!(
                    "interaction terminal durable publication failed: {error}"
                ))
            })?;
        if let Some(completions) = completions {
            // Keep M/driver authority and the waiter registry jointly owned
            // across the receipt CAS and synchronous bundle delivery. The
            // child is spawned only after both guards are acquired, so every
            // pre-spawn cancellation leaves the outbox Finalized/recoverable,
            // while every post-spawn cancellation leaves an independent owner
            // that makes Published + waiter delivery converge.
            let driver_guard = std::sync::Arc::clone(driver).lock_owned().await;
            let completion_guard = std::sync::Arc::clone(completions).lock_owned().await;
            let owned_input_ids = input_ids.to_vec();
            let post_commit_hooks = std::sync::Arc::clone(post_commit_hooks);
            let handoff = tokio::spawn(async move {
                let _authority_guard = authority_guard;
                let mut driver_guard = driver_guard;
                driver_guard
                    .mark_interaction_terminal_outboxes_published(
                        &candidate_owner_input_id,
                        &receipts,
                    )
                    .await
                    .map_err(|error| {
                        InteractionTerminalPublicationError::from_driver(
                            "interaction terminal publication receipt persistence failed",
                            error,
                        )
                    })?;
                let mut completion_guard = completion_guard;
                completion_guard
                    .resolve_authorized_runtime_terminal_bundle(owned_input_ids, bundle);
                for observation in observations {
                    post_commit_hooks.dispatch(observation);
                }
                Ok::<(), InteractionTerminalPublicationError>(())
            });
            return handoff.await.map_err(|error| {
                InteractionTerminalPublicationError::Retryable(format!(
                    "owned interaction terminal receipt handoff failed: {error}"
                ))
            })?;
        }

        let _authority_guard = authority_guard;
        let mut driver = driver.lock().await;
        driver
            .mark_interaction_terminal_outboxes_published(&candidate_owner_input_id, &receipts)
            .await
            .map_err(|error| {
                InteractionTerminalPublicationError::from_driver(
                    "interaction terminal publication receipt persistence failed",
                    error,
                )
            })?;
        for observation in observations {
            post_commit_hooks.dispatch(observation);
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum RuntimeProjectionRecoveryAuthority {
    RuntimeLoop,
    Teardown,
}

async fn drain_recovered_interaction_terminal_outboxes(
    driver: &crate::meerkat_machine::SharedDriver,
    post_commit_hooks: &std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    authority_binding: &RuntimeLoopAuthorityBinding,
    authority_kind: RuntimeProjectionRecoveryAuthority,
) -> Result<(), InteractionTerminalPublicationError> {
    let authority_guard = match authority_kind {
        RuntimeProjectionRecoveryAuthority::RuntimeLoop => {
            authority_binding
                .lock_current_driver_authority(driver, "interaction terminal recovery drain")
                .await
        }
        RuntimeProjectionRecoveryAuthority::Teardown => {
            authority_binding
                .lock_current_teardown_driver_authority(
                    driver,
                    "interaction terminal teardown recovery drain",
                )
                .await
        }
    }
    .map_err(|error| {
        InteractionTerminalPublicationError::from_driver(
            "interaction terminal recovery lost runtime authority",
            error,
        )
    })?;
    drain_recovered_interaction_terminal_outboxes_under_authority(
        driver,
        post_commit_hooks,
        completions,
        executor,
        &authority_guard,
    )
    .await
}

async fn drain_recovered_interaction_terminal_outboxes_under_authority(
    driver: &crate::meerkat_machine::SharedDriver,
    post_commit_hooks: &std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    _authority_guard: &crate::tokio::sync::OwnedMutexGuard<()>,
) -> Result<(), InteractionTerminalPublicationError> {
    drain_recovered_terminals_with(
        driver,
        post_commit_hooks,
        completions,
        &mut TerminalPublisher::Executor(executor),
    )
    .await
}

/// The runtime loop's startup terminal drain, run for a session no executor
/// serves: every pending terminal-completion batch is finalized, and every
/// unpublished interaction terminal is published through `publication`, a
/// stored-only publication handle, under the same generated completion
/// authority as the loop's own startup drain. It holds no runtime gate, takes
/// the driver lock only for each read, finalization and receipt write, and
/// never across a publication. A batch that needs a session checkpoint is
/// refused typed before anything of it is finalized.
pub(crate) async fn drain_recovered_terminals_with_stored_only_publisher(
    driver: &crate::meerkat_machine::SharedDriver,
    post_commit_hooks: &std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    publication: &dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle,
) -> Result<(), crate::RuntimeDriverError> {
    drain_recovered_terminals_with(
        driver,
        post_commit_hooks,
        completions,
        &mut TerminalPublisher::StoredOnly(publication),
    )
    .await
    .map_err(InteractionTerminalPublicationError::into_driver_error)
}

async fn drain_recovered_terminals_with(
    driver: &crate::meerkat_machine::SharedDriver,
    post_commit_hooks: &std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    publisher: &mut TerminalPublisher<'_>,
) -> Result<(), InteractionTerminalPublicationError> {
    // A store-owned durable-tail recovery can end inputs this driver still
    // holds, with their terminal batch, after the registration recovered
    // them (a materialization's own recovery runs between the registration
    // and the attach). Their terminals and carriers are adopted first, so
    // the drain finds every pending owner the store names in the live shell.
    driver
        .lock()
        .await
        .adopt_durable_consumed_inputs(completions)
        .await
        .map_err(|error| {
            InteractionTerminalPublicationError::from_driver(
                "recovered input terminal adoption failed",
                error,
            )
        })?;
    drain_recovered_input_terminal_completions_with(driver, completions, publisher).await?;
    let batches = driver
        .lock()
        .await
        .interaction_terminal_recovery_batches()
        .await
        .map_err(|error| {
            InteractionTerminalPublicationError::from_driver(
                "interaction terminal outbox recovery failed",
                error,
            )
        })?;
    for batch in batches {
        let crate::meerkat_machine::driver::InteractionTerminalRecoveryBatch {
            batch_key,
            input_ids,
            interaction_ids,
            terminal,
            terminal_observation,
            runtime_termination_reason,
            completion_error_metadata,
            terminal_recovery,
            phase,
        } = batch;
        if let Some(run_id) = batch_key.run_id() {
            let driver = driver.lock().await;
            crate::meerkat_machine::driver::machine_recover_runtime_completion_result_correlation(
                &driver,
                run_id,
                terminal_recovery,
            )
            .map_err(|error| {
                InteractionTerminalPublicationError::from_generated_authority(
                    "generated interaction terminal recovery correlation missing",
                    error,
                )
            })?;
        }
        match phase {
            crate::meerkat_machine::driver::InteractionTerminalRecoveryPhase::Candidate => {
                let (requires_session_checkpoint, finalized_receipt) = {
                    let input_id = input_ids.first().ok_or_else(|| {
                        InteractionTerminalPublicationError::Corrupt(
                            "interaction terminal recovery lost every completion recipient"
                                .to_string(),
                        )
                    })?;
                    driver
                        .lock()
                        .await
                        .input_terminal_completion_finalization_state(input_id)
                        .map_err(|error| {
                            InteractionTerminalPublicationError::from_driver(
                                "interaction terminal recovery receipt load failed",
                                error,
                            )
                        })?
                        .ok_or_else(|| {
                            InteractionTerminalPublicationError::Corrupt(
                                "interaction terminal outbox lost its exact completion receipt"
                                    .to_string(),
                            )
                        })?
                };
                let requires_external_session_checkpoint = if requires_session_checkpoint {
                    !matches!(
                        driver.lock().await.session_persistence_profile(),
                        Some(crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1)
                    )
                } else {
                    false
                };
                let committed_snapshot = if finalized_receipt.is_none()
                    && requires_external_session_checkpoint
                {
                    // Refused before anything of the batch is finalized.
                    publisher.checkpointing_executor(
                        "a recovered interaction terminal batch needs a session checkpoint",
                    )?;
                    Some(
                        driver
                            .lock()
                            .await
                            .committed_session_snapshot_for_terminal_recovery()
                            .await
                            .map_err(|error| {
                                InteractionTerminalPublicationError::from_driver(
                                    "interaction terminal recovery snapshot load failed",
                                    error,
                                )
                            })?
                            .ok_or_else(|| {
                                InteractionTerminalPublicationError::Corrupt(
                                    "interaction terminal completion required a committed session snapshot, but none was durable"
                                        .to_string(),
                                )
                            })?,
                    )
                } else {
                    None
                };
                let (finalization, finalization_error) = if let Some((outcome, verdict)) =
                    finalized_receipt.as_ref()
                {
                    // A finalized receipt is the exact result of the original
                    // checkpoint attempt. Do not repeat that external action:
                    // regenerate the machine bundle below and let receipt CAS
                    // verify it is byte-identical before projecting events.
                    let finalization = verdict.runtime_observation();
                    let finalization_error = match finalization {
                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded => {
                            completion_error_metadata.clone()
                        }
                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed => {
                            Some(outcome.error_metadata().cloned().ok_or_else(|| {
                                InteractionTerminalPublicationError::Corrupt(
                                    "failed terminal completion receipt lost its typed finalization error"
                                        .to_string(),
                                )
                            })?)
                        }
                    };
                    (finalization, finalization_error)
                } else if let Some(snapshot) = committed_snapshot {
                    match publisher
                        .checkpointing_executor(
                            "a recovered interaction terminal batch needs a session checkpoint",
                        )?
                        .checkpoint_committed_session_snapshot(snapshot)
                        .await
                    {
                        Ok(()) => (
                            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                            completion_error_metadata.clone(),
                        ),
                        Err(error) => {
                            let metadata =
                                meerkat_core::TurnErrorMetadata::runtime_apply_failure(format!(
                                    "runtime session checkpoint failed during terminal recovery: {error}"
                                ));
                            (
                                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
                                Some(metadata),
                            )
                        }
                    }
                } else {
                    (
                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                        completion_error_metadata.clone(),
                    )
                };
                publish_authorized_runtime_terminal_batch(
                    driver,
                    post_commit_hooks,
                    completions,
                    None,
                    publisher,
                    &input_ids,
                    &interaction_ids,
                    &batch_key,
                    terminal_observation,
                    terminal.as_ref(),
                    runtime_termination_reason.as_deref(),
                    finalization,
                    finalization_error.or(completion_error_metadata),
                    None,
                )
                .await?;
            }
            crate::meerkat_machine::driver::InteractionTerminalRecoveryPhase::Finalized {
                events,
                finalization,
                finalization_error,
            } => {
                publish_authorized_runtime_terminal_batch(
                    driver,
                    post_commit_hooks,
                    completions,
                    None,
                    publisher,
                    &input_ids,
                    &interaction_ids,
                    &batch_key,
                    terminal_observation,
                    terminal.as_ref(),
                    runtime_termination_reason.as_deref(),
                    finalization,
                    finalization_error.or(completion_error_metadata),
                    Some(&events),
                )
                .await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn test_drain_recovered_input_terminal_completions(
    driver: &crate::meerkat_machine::SharedDriver,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
) -> Result<(), String> {
    drain_recovered_input_terminal_completions(driver, None, executor)
        .await
        .map_err(|error| error.to_string())
}

/// Finalize every durable non-directed terminal candidate, with `executor`
/// as the publisher. The startup drain runs this through
/// [`drain_recovered_terminals_with`]; tests drive it alone.
#[cfg(test)]
async fn drain_recovered_input_terminal_completions(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
) -> Result<(), InteractionTerminalPublicationError> {
    drain_recovered_input_terminal_completions_with(
        driver,
        completions,
        &mut TerminalPublisher::Executor(executor),
    )
    .await
}

/// Finalize every durable non-directed terminal candidate before startup can
/// accept work. Directed batches continue through the interaction outbox
/// below, whose shared authorized bundle finalizes this same receipt before
/// event publication and waiter delivery.
async fn drain_recovered_input_terminal_completions_with(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    publisher: &mut TerminalPublisher<'_>,
) -> Result<(), InteractionTerminalPublicationError> {
    let batches = driver
        .lock()
        .await
        .input_terminal_completion_recovery_batches()
        .await
        .map_err(|error| {
            InteractionTerminalPublicationError::from_driver(
                "terminal completion recovery scan failed",
                error,
            )
        })?;
    for batch in batches
        .into_iter()
        .filter(|batch| !batch.has_interaction_terminal_outbox)
    {
        if batch.correlation == crate::meerkat_machine::dsl::TerminalCompletionCorrelation::Run
            && let Some(run_id) = batch.batch_key.run_id()
        {
            let driver_guard = driver.lock().await;
            crate::meerkat_machine::driver::machine_recover_runtime_completion_result_correlation(
                &driver_guard,
                run_id,
                batch.terminal_recovery,
            )
            .map_err(|error| {
                InteractionTerminalPublicationError::from_generated_authority(
                    "generated terminal completion recovery correlation missing",
                    error,
                )
            })?;
        }
        let requires_external_session_checkpoint = if batch.requires_session_checkpoint {
            !matches!(
                driver.lock().await.session_persistence_profile(),
                Some(crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1)
            )
        } else {
            false
        };
        let (finalization, finalization_error) = if requires_external_session_checkpoint {
            // Refused before anything of the batch is finalized.
            publisher.checkpointing_executor(
                "a recovered terminal completion batch needs a session checkpoint",
            )?;
            let snapshot = driver
                .lock()
                .await
                .committed_session_snapshot_for_terminal_recovery()
                .await
                .map_err(|error| {
                    InteractionTerminalPublicationError::from_driver(
                        "terminal completion recovery snapshot load failed",
                        error,
                    )
                })?
                .ok_or_else(|| {
                    InteractionTerminalPublicationError::Corrupt(
                        "terminal completion required a committed session snapshot, but none was durable"
                            .to_string(),
                    )
                })?;
            match publisher
                .checkpointing_executor(
                    "a recovered terminal completion batch needs a session checkpoint",
                )?
                .checkpoint_committed_session_snapshot(snapshot)
                .await
            {
                Ok(()) => (
                    crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                    batch.completion_error_metadata.clone(),
                ),
                Err(error) => (
                    crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
                    Some(meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                        format!(
                            "runtime session checkpoint failed during terminal completion recovery: {error}"
                        ),
                    )),
                ),
            }
        } else {
            (
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                batch.completion_error_metadata.clone(),
            )
        };
        let current_witness = driver
            .lock()
            .await
            .input_terminal_completion_authorization_witness(&batch.input_ids)
            .map_err(|error| {
                InteractionTerminalPublicationError::from_driver(
                    "terminal completion recovery batch authorization failed",
                    error,
                )
            })?;
        if current_witness != batch.witness {
            return Err(InteractionTerminalPublicationError::StaleAuthority(
                "recovered completion batch changed during finalization".to_string(),
            ));
        }
        let terminal_completion_witness = batch.witness;
        let authority =
            crate::meerkat_machine::driver::machine_resolve_runtime_completion_result_for_batch(
                &*driver.lock().await,
                &terminal_completion_witness,
                batch.batch_key.run_id(),
                batch.terminal_observation,
                finalization,
            )
            .map_err(|error| {
                InteractionTerminalPublicationError::from_generated_authority(
                    "generated terminal completion recovery authority missing",
                    error,
                )
            })?;
        let bundle = crate::completion::authorize_runtime_terminal_bundle(
            &[],
            batch.terminal.as_ref(),
            authority,
            terminal_completion_witness,
            finalization_error,
            batch.runtime_termination_reason.as_deref(),
        )
        .map_err(|error| {
            InteractionTerminalPublicationError::Corrupt(format!(
                "terminal completion recovery projection failed: {error}"
            ))
        })?;
        match completions {
            Some(completions) => {
                persist_and_deliver_authorized_terminal_completion_owned(
                    driver,
                    completions,
                    batch.input_ids,
                    bundle,
                )
                .await
            }
            None => {
                persist_authorized_terminal_completion_owned(driver, bundle.terminal_completion())
                    .await
            }
        }
        .map_err(|error| {
            InteractionTerminalPublicationError::from_driver(
                "terminal completion recovery receipt persistence failed",
                error,
            )
        })?;
    }
    Ok(())
}

async fn drain_recovered_interaction_terminal_outboxes_until_clear(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    authority_binding: &RuntimeLoopAuthorityBinding,
    turn_boundary_already_held: bool,
    authority_kind: RuntimeProjectionRecoveryAuthority,
) -> bool {
    let post_commit_hooks = authority_binding.post_commit_hooks().await;
    let _turn_finalization_guard = if turn_boundary_already_held {
        None
    } else {
        match executor.turn_finalization_boundary_handle() {
            Some(boundary) => match boundary.acquire().await {
                Ok(guard) => Some(guard),
                Err(error) => {
                    tracing::error!(
                        %error,
                        "failed to acquire runtime turn-finalization boundary for terminal recovery"
                    );
                    return true;
                }
            },
            None => None,
        }
    };
    let mut delay_ms = 25_u64;
    loop {
        match drain_recovered_interaction_terminal_outboxes(
            driver,
            &post_commit_hooks,
            completions,
            executor,
            authority_binding,
            authority_kind,
        )
        .await
        {
            Ok(()) => return false,
            Err(InteractionTerminalPublicationError::Retryable(error)) => {
                tracing::error!(
                    error = %error,
                    retry_delay_ms = delay_ms,
                    "interaction terminal recovery drain remains pending"
                );
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                delay_ms = delay_ms.saturating_mul(2).min(1_000);
            }
            Err(InteractionTerminalPublicationError::StaleAuthority(error)) => {
                tracing::warn!(
                    error = %error,
                    "interaction terminal recovery stopped after losing runtime authority"
                );
                return true;
            }
            Err(InteractionTerminalPublicationError::Corrupt(error)) => {
                tracing::error!(
                    error = %error,
                    "interaction terminal recovery failed closed on durable corruption"
                );
                return true;
            }
            Err(InteractionTerminalPublicationError::CheckpointRequired(error)) => {
                tracing::error!(
                    error = %error,
                    "interaction terminal recovery failed closed: an executor publisher always \
                     checkpoints, so this refusal is unreachable here"
                );
                return true;
            }
        }
    }
}

/// Repair every durable post-commit projection before an abnormally exited
/// runtime loop is allowed to stop or clean up its exact executor.
///
/// The runtime-loop handoff guard survives task cancellation and retains the
/// executor, but a cancelled loop may have exited after `atomic_apply` and
/// before compaction reconciliation or interaction-terminal publication. The
/// teardown owner must finish those committed boundaries first; otherwise a
/// later runless stop could overwrite waiter delivery while surface cleanup
/// discards the only live session projection.
async fn recover_committed_runtime_projections_before_teardown(
    driver: &crate::meerkat_machine::SharedDriver,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    teardown_slot: &RuntimeLoopTeardownSlot,
    recovery: &RuntimeLoopRecoveryContext,
) -> Result<(), crate::RuntimeDriverError> {
    let _turn_finalization_guard = match executor.turn_finalization_boundary_handle() {
        Some(boundary) => Some(boundary.acquire().await.map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "failed to acquire runtime turn-finalization boundary for teardown recovery: {error}"
            ))
        })?),
        None => None,
    };
    let mut authority_guard = Some(
        recovery
            .authority_binding
            .lock_current_teardown_driver_authority(driver, "runtime teardown projection recovery")
            .await?,
    );
    let rejected_run_projection_abort_completed = match teardown_slot.owned_commit_cleanup_state() {
        Some(OwnedCommitCleanupState::InFlight { run_id }) => {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime teardown observed owned commit {run_id} before its child published an outcome"
                ),
            });
        }
        // Not reached while the session is reload-required: the teardown
        // authority above goes through the durability-ready gate.
        Some(OwnedCommitCleanupState::InFlightPastDeadline { run_id }) => {
            return Err(past_deadline_reload_refusal("commit", &run_id));
        }
        Some(OwnedCommitCleanupState::RejectedAbortPending { run_id }) => {
            executor
                .abort_rejected_run_projections()
                .await
                .map_err(|error| {
                    crate::RuntimeDriverError::Internal(format!(
                        "failed to abort rejected runtime run projections during teardown: {error}"
                    ))
                })?;
            teardown_slot.complete_rejected_commit_abort(&run_id);
            true
        }
        None => false,
    };
    let pending_directed_terminalization_run_id = match teardown_slot.owned_terminalization_state()
    {
        Some(OwnedTerminalizationState::InFlight { run_id }) => {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime teardown observed owned terminalization {run_id} after acquiring its driver authority"
                ),
            });
        }
        Some(OwnedTerminalizationState::InFlightPastDeadline { run_id }) => {
            return Err(past_deadline_reload_refusal("terminalization", &run_id));
        }
        Some(OwnedTerminalizationState::PersistedDirectedDrainPending { run_id }) => Some(run_id),
        None => None,
    };
    let post_commit_hooks = recovery.authority_binding.post_commit_hooks().await;
    // A rejected atomic boundary has no committed current-run compaction
    // outbox, and startup drained every older outbox before admitting work.
    // The whole-run abort above therefore already settled the live compaction
    // before discarding its actor: it deleted the stage of a compaction no
    // run checkpoint had written, and released one the run's provisional
    // tail carries to that tail's settlement (a later reconciliation
    // finalizes it if the tail commits, or aborts it as an orphan). Do not
    // follow it with the generic empty-outbox reconciliation: custom builders
    // may require that actor, and asking again after discard turns successful
    // cleanup into an unrecoverable `NotFound`/unsupported failure.
    if !rejected_run_projection_abort_completed {
        reconcile_compaction_projection_outbox(
            driver,
            executor,
            EmptyOutboxCheckpoint::RefreshFromStore,
        )
        .await?;
    }

    // A mixed failed batch has two disjoint public recipient sets: durable
    // directed Interaction terminals and a local non-directed completion
    // carrier. Match the live path by converging the durable/public side first;
    // exposing the local result while publication can still block would split
    // one run's observable terminal boundary.
    if let Some(run_id) = pending_directed_terminalization_run_id.as_ref() {
        let first_drain = drain_recovered_interaction_terminal_outboxes_under_authority(
            driver,
            &post_commit_hooks,
            recovery.completions.as_ref(),
            executor,
            authority_guard.as_ref().ok_or_else(|| {
                crate::RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "runtime teardown lost exact authority before directed drain for {run_id}"
                    ),
                }
            })?,
        )
        .await;
        if let Err(error) = first_drain {
            tracing::warn!(
                %run_id,
                %error,
                "runtime teardown released authority before retrying directed terminal drain"
            );
            drop(authority_guard.take());
            if drain_recovered_interaction_terminal_outboxes_until_clear(
                driver,
                recovery.completions.as_ref(),
                executor,
                &recovery.authority_binding,
                true,
                RuntimeProjectionRecoveryAuthority::Teardown,
            )
            .await
            {
                return Err(crate::RuntimeDriverError::Internal(
                    "runtime teardown could not drain persisted directed interaction terminals"
                        .to_string(),
                ));
            }
            authority_guard = Some(
                recovery
                    .authority_binding
                    .lock_current_teardown_driver_authority(
                        driver,
                        "runtime teardown non-directed recovery after directed retry",
                    )
                    .await?,
            );
        }
        teardown_slot.clear_owned_terminalization_directed_drain(run_id)?;
    }

    if let Some(pending) = teardown_slot.pending_nondirected_run_terminal() {
        if pending.phase != PendingNondirectedRunTerminalPhase::Persisted {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime teardown observed non-directed run {} before its owner published a durable outcome",
                    pending.run_id
                ),
            });
        }
        let completions = recovery.completions.as_ref();
        let failed_execution_attempt = pending.terminal.is_none()
            && pending.terminal_observation
                == crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal
            && pending.completion_error_metadata.is_some();
        if failed_execution_attempt {
            // This carrier represents durable RunFailed, not a fabricated
            // terminal for every contributor. Reuse the live resolver so a
            // mixed batch splits its durably terminal and requeued recipients
            // identically during abnormal teardown. The carrier keeps the
            // run's whole failure metadata: the failure is rebuilt from its
            // detail and its typed reason both, as the live path built it, or
            // the waiters lose the reason and a batch the realization staged
            // with it fails the candidate digest.
            let staged_error = pending.completion_error_metadata.as_ref();
            let failure = RunFailureCompletionDetail {
                detail: staged_error
                    .and_then(|metadata| metadata.detail.clone())
                    .unwrap_or_else(|| {
                        format!(
                            "runtime run {} failed after admission and was requeued",
                            pending.run_id
                        )
                    }),
                reason: staged_error.and_then(|metadata| metadata.reason.clone()),
            };
            resolve_machine_terminal_completion_waiters_under_authority(
                driver,
                completions,
                authority_guard.take().ok_or_else(|| {
                    crate::RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "runtime teardown lost exact authority before failed-attempt recovery for {}",
                            pending.run_id
                        ),
                    }
                })?,
                teardown_slot,
                &pending.input_ids,
                &pending.run_id,
                failure,
            )
            .await.map_err(|error| crate::RuntimeDriverError::Internal(format!(
                "failed-attempt completion recovery remains pending: {error}"
            )))?;
        } else {
            let batch_key = crate::input_state::InteractionTerminalBatchKey::Run {
                run_id: pending.run_id.clone(),
            };
            publish_authorized_runtime_terminal_batch(
                driver,
                &post_commit_hooks,
                completions,
                Some(authority_guard.take().ok_or_else(|| {
                    crate::RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "runtime teardown lost exact authority before non-directed recovery for {}",
                            pending.run_id
                        ),
                    }
                })?),
                &mut TerminalPublisher::Executor(&mut *executor),
                &pending.input_ids,
                &[],
                &batch_key,
                pending.terminal_observation,
                pending.terminal.as_ref(),
                None,
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                pending.completion_error_metadata,
                None,
            )
            .await
            .map_err(|error| {
                crate::RuntimeDriverError::Internal(format!(
                    "failed to recover persisted non-directed runtime terminal: {error}"
                ))
            })?;
        }
        teardown_slot.clear_pending_nondirected_run_terminal(&pending.run_id);
    } else {
        drop(authority_guard.take());
    }

    if drain_recovered_interaction_terminal_outboxes_until_clear(
        driver,
        recovery.completions.as_ref(),
        executor,
        &recovery.authority_binding,
        true,
        RuntimeProjectionRecoveryAuthority::Teardown,
    )
    .await
    {
        return Err(crate::RuntimeDriverError::Internal(
            "runtime teardown could not drain committed interaction terminal outboxes".to_string(),
        ));
    }
    Ok(())
}

fn resolve_process_local_failed_run_waiters(
    driver: &crate::meerkat_machine::driver::DriverEntry,
    completions: &mut crate::completion::CompletionRegistry,
    input_ids: Vec<InputId>,
    run_id: &RunId,
    failure: RunFailureCompletionDetail,
) -> Result<(), crate::completion::CompletionWaitError> {
    let finalization = machine_failed_completion_finalization(driver);
    let error_metadata = machine_terminal_completion_error(driver, failure).map_err(|error| {
        crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
            "runtime process-local completion metadata missing: {error}"
        ))
    })?;
    let authority = crate::meerkat_machine::driver::machine_resolve_runtime_completion_result(
        driver,
        Some(run_id),
        crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
        finalization,
    )
    .map_err(|error| {
        crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
            "runtime process-local completion authority missing: {error}"
        ))
    })?;
    completions.resolve_process_local_runtime_completion_authorized(
        input_ids,
        None,
        authority,
        error_metadata,
    );
    Ok(())
}

async fn resolve_machine_terminal_completion_waiters_under_authority(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    authority_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    teardown_slot: &RuntimeLoopTeardownSlot,
    input_ids: &[InputId],
    run_id: &RunId,
    failure: impl Into<RunFailureCompletionDetail>,
) -> Result<(), crate::completion::CompletionWaitError> {
    let failure = failure.into();
    let _authority_guard = authority_guard;
    let mut driver_guard = driver.lock().await;
    let durable_batch = driver_guard
        .input_terminal_completion_batch_for_run(run_id, input_ids)
        .map_err(|error| {
            crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "terminal completion receipt recovery failed: {error}"
            ))
        })?;
    let (durable_input_ids, process_local_input_ids, already_finalized) = match durable_batch {
        Some((durable_input_ids, already_finalized)) => {
            let durable = durable_input_ids
                .iter()
                .collect::<std::collections::HashSet<_>>();
            let local = input_ids
                .iter()
                .filter(|id| !durable.contains(id))
                .cloned()
                .collect::<Vec<_>>();
            (Some(durable_input_ids), local, already_finalized)
        }
        None => (None, input_ids.to_vec(), false),
    };
    if already_finalized || durable_input_ids.is_none() {
        // Requeued contributors have no durable input-terminal receipt. Only
        // their process-local attempt observers need the run result.
        if !process_local_input_ids.is_empty()
            && let Some(completions) = completions
        {
            resolve_process_local_failed_run_waiters(
                &driver_guard,
                &mut *completions.lock().await,
                process_local_input_ids,
                run_id,
                failure,
            )?;
        }
        teardown_slot.clear_pending_nondirected_run_terminal(run_id);
        return Ok(());
    }
    let durable_input_ids = durable_input_ids.unwrap_or_default();
    let witness = driver_guard
        .input_terminal_completion_authorization_witness(&durable_input_ids)
        .map_err(|error| {
            crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "terminal completion batch authorization failed: {error}"
            ))
        })?;
    let receipt_error =
        crate::meerkat_machine::driver::machine_abandoned_completion_error_for_batch(
            &driver_guard,
            &witness,
        )
        .map_err(|error| {
            crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "runtime abandoned completion metadata missing: {error}"
            ))
        })?;
    let (finalization, error_metadata) =
        if let Some(receipt_error) = receipt_error {
            if receipt_error.detail.as_deref() != Some(failure.detail.as_str()) {
                return Err(crate::completion::CompletionWaitError::AuthorityUnavailable(
                "runtime retry detail differs from its exact abandoned completion candidate"
                    .to_string(),
            ));
            }
            // The generated input-owned receipt has no session checkpoint. Its
            // canonical failure metadata survives independently of later run facts.
            (
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                Some(receipt_error),
            )
        } else {
            (
                machine_failed_completion_finalization(&driver_guard),
                machine_terminal_completion_error(&driver_guard, failure).map_err(|error| {
                    crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                        "runtime terminal completion metadata missing: {error}"
                    ))
                })?,
            )
        };
    let authority =
        crate::meerkat_machine::driver::machine_resolve_runtime_completion_result_for_batch(
            &driver_guard,
            &witness,
            Some(run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
            finalization,
        )
        .map_err(|error| {
            crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "runtime terminal completion authority missing: {error}"
            ))
        })?;
    let terminal = error_metadata
        .clone()
        .map(|error| CoreApplyTerminal::MachineTerminalFailure { error });
    let bundle = crate::completion::authorize_runtime_terminal_bundle(
        &[],
        terminal.as_ref(),
        authority,
        witness,
        error_metadata,
        None,
    )?;
    driver_guard
        .finalize_input_terminal_completion_batch(bundle.terminal_completion())
        .await
        .map_err(|error| {
            crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "terminal completion receipt persistence failed: {error}"
            ))
        })?;
    // Retain the exact carrier on every error above. A waiter registry is an
    // optional delivery projection, never authority to skip the durable receipt.
    if let Some(completions) = completions {
        completions
            .lock()
            .await
            .resolve_authorized_runtime_terminal_bundle(input_ids.to_vec(), bundle);
    }
    teardown_slot.clear_pending_nondirected_run_terminal(run_id);
    Ok(())
}

async fn resolve_machine_terminal_completion_waiters(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    authority_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    teardown_slot: &std::sync::Arc<RuntimeLoopTeardownSlot>,
    input_ids: &[InputId],
    run_id: &RunId,
    failure: impl Into<RunFailureCompletionDetail>,
) -> Result<(), crate::completion::CompletionWaitError> {
    let failure = failure.into();
    let driver = std::sync::Arc::clone(driver);
    let completions = completions.cloned();
    let teardown_slot = std::sync::Arc::clone(teardown_slot);
    let owned_input_ids = input_ids.to_vec();
    let owned_run_id = run_id.clone();
    tokio::spawn(async move {
        resolve_machine_terminal_completion_waiters_under_authority(
            &driver,
            completions.as_ref(),
            authority_guard,
            &teardown_slot,
            &owned_input_ids,
            &owned_run_id,
            failure,
        )
        .await
    })
    .await
    .map_err(|error| {
        crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
            "owned machine-terminal completion handoff failed: {error}"
        ))
    })?
}

fn fail_closed_completion_waiters(
    registry: &mut crate::completion::CompletionRegistry,
    input_ids: &[InputId],
    reason: impl Into<String>,
) {
    let reason = reason.into();
    registry.fail_inputs(
        input_ids.iter().cloned(),
        crate::completion::CompletionWaitError::AuthorityUnavailable(reason),
    );
}

pub(crate) use crate::meerkat_machine::RuntimeLoopTeardownUnregisterAdmission;
use crate::meerkat_machine::{RuntimeApplyRoute, RuntimeLoopTeardownFinish};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RuntimeLoopTeardownDisposition {
    #[default]
    PreserveRegistration,
    UnregisterRequired,
    /// This exact attachment exited before its serving gate opened.
    ///
    /// No runtime work could have committed through it, so teardown must stop
    /// and clean the failed candidate without replaying the startup projection
    /// recovery that already rejected it. Durable outboxes remain untouched
    /// for a future attachment to reconcile. The exact startup/pending owner,
    /// not this loop's asynchronous watcher, retires the attachment: only that
    /// owner knows whether the service turn-finalization boundary is held.
    UnservedAttachment,
}

impl RuntimeLoopTeardownDisposition {
    pub(crate) fn requires_unregister(self) -> bool {
        matches!(self, Self::UnregisterRequired)
    }

    fn requires_projection_recovery(self) -> bool {
        !matches!(self, Self::UnservedAttachment)
    }
}

/// What the watcher of an exited runtime loop found when the teardown it
/// observed did not finish within the watcher's own wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnfinishedLoopTeardown {
    /// The unregister the watcher joined is still running. The watcher waits
    /// for it under the caller grace, and the end of that grace cancels
    /// nothing: the unregister's coordinator owns it, and the registration
    /// leaves with it when it completes. Nothing waits for a resume. Should
    /// the unregister fail after all, the watcher, which goes on waiting for
    /// its end, reports that as [`Self::Detached`].
    UnregisterInFlight,
    /// The teardown ended in an error, or the registration must reload: the
    /// registration stays, detached, until an explicit resume (a member
    /// reload) completes its unregister.
    Detached,
}

impl UnfinishedLoopTeardown {
    /// Which of the two an error of the watcher's observation is. Only the
    /// typed "still in progress" answer of a joined unregister is an
    /// unregister in flight; every other error leaves the registration to an
    /// explicit resume.
    pub(crate) fn of(error: &crate::RuntimeDriverError) -> Self {
        match error {
            crate::RuntimeDriverError::UnregisterInProgress { .. } => Self::UnregisterInFlight,
            _ => Self::Detached,
        }
    }
}

/// Say what the watcher of an exited runtime loop found unfinished, and
/// answer which case it was.
///
/// Never an implicit retry and never a timer: the outcome is typed. An
/// unregister still running keeps its coordinator
/// (`RuntimeDetachedUnregister::InFlight`) and is no fault: where many
/// sessions are stopped at once on a busy host an unregister can outlast the
/// watcher's grace, and its owner goes on waiting for it. A failed one
/// leaves the registration `Detached` with its failure retained
/// (`RuntimeDetachedUnregister::Failed`), which dispatch refuses typed and an
/// explicit resume (member reload) completes (#1248).
fn report_unfinished_loop_teardown(
    session_id: &meerkat_core::types::SessionId,
    disposition: RuntimeLoopTeardownDisposition,
    error: &crate::RuntimeDriverError,
) -> UnfinishedLoopTeardown {
    let unfinished = UnfinishedLoopTeardown::of(error);
    match unfinished {
        UnfinishedLoopTeardown::UnregisterInFlight => tracing::info!(
            session_id = %session_id,
            ?disposition,
            %error,
            "runtime-loop exit teardown is still in progress; the unregister it joined runs on under its coordinator and needs no resume"
        ),
        UnfinishedLoopTeardown::Detached => tracing::warn!(
            session_id = %session_id,
            ?disposition,
            %error,
            "runtime-loop exit teardown did not complete; the registration is detached until an explicit resume completes its unregister"
        ),
    }
    unfinished
}

struct RuntimeLoopTerminalHandoff {
    stop_completion: crate::effect::StopEffectCompletions,
    executor_stop_retry_reason: Option<String>,
    deferred_executor_stop_error: Option<crate::RuntimeDriverError>,
    disposition: RuntimeLoopTeardownDisposition,
    /// The machine whose runless-terminal hint the loop's canonical stop
    /// tells about the inputs it terminalizes.
    machine: std::sync::Weak<crate::meerkat_machine::MeerkatMachine>,
}

impl RuntimeLoopTerminalHandoff {
    fn runless_terminal_announcement(&self) -> crate::meerkat_machine::RunlessTerminalAnnouncement {
        self.machine
            .upgrade()
            .map(|machine| machine.runless_terminal_announcement())
            .unwrap_or_default()
    }
}

impl Default for RuntimeLoopTerminalHandoff {
    fn default() -> Self {
        Self {
            stop_completion: crate::effect::StopEffectCompletions::default(),
            executor_stop_retry_reason: Some(
                "runtime loop exited without a canonical terminal stop".into(),
            ),
            deferred_executor_stop_error: None,
            disposition: RuntimeLoopTeardownDisposition::PreserveRegistration,
            machine: std::sync::Weak::new(),
        }
    }
}

struct RuntimeLoopExitHandoff {
    executor: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    terminal: RuntimeLoopTerminalHandoff,
}

enum RuntimeLoopTeardownState {
    Pending,
    Ready(RuntimeLoopExitHandoff),
    Cleaning,
    Cleaned(Option<RuntimeLoopCleanupReceipt>),
}

/// Shared mechanical handoff from the runtime-loop body to the machine-owned
/// cleanup coordinator.
///
/// The loop deposits its exact executor here as its final action. The
/// coordinator, not a caller future and not a detached surface task, owns the
/// required cleanup. A failed cleanup restores the executor into `Ready`, so a
/// later explicit stop/unregister retry can discharge the same obligation.
pub(crate) struct RuntimeLoopTeardownSlot {
    state: std::sync::Mutex<RuntimeLoopTeardownState>,
    last_unregister_result: std::sync::Mutex<Option<Result<(), crate::RuntimeDriverError>>>,
    disposition: std::sync::Mutex<RuntimeLoopTeardownDisposition>,
    recovery_context: Option<RuntimeLoopRecoveryContext>,
    owned_commit_cleanup_state: std::sync::Mutex<Option<OwnedCommitCleanupState>>,
    owned_terminalization_state: std::sync::Mutex<Option<OwnedTerminalizationState>>,
    pending_nondirected_run_terminal: std::sync::Mutex<Option<PendingNondirectedRunTerminal>>,
    changed: tokio::sync::Notify,
    /// Watcher kickoffs in flight on this exact slot (see
    /// [`Self::begin_watcher_kickoff`]). Taken under `last_unregister_result`.
    watcher_kickoffs: std::sync::Mutex<usize>,
    watcher_kickoffs_released: tokio::sync::Notify,
    /// A hold on this slot's watcher right after its wake, for the rows of
    /// other crates (see [`Self::support_hold_watcher_wake`]).
    #[cfg(feature = "test-support")]
    watcher_wake_support_hold: std::sync::Mutex<Option<WatcherWakeSupportHold>>,
    #[cfg(test)]
    watcher_test_hooks: std::sync::Mutex<WatcherTestHooks>,
}

/// A parked watcher's two halves: the sender reports the park, the receiver
/// lets the watcher go on.
#[cfg(feature = "test-support")]
type WatcherWakeSupportHold = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

/// Test holds and witnesses on one slot's watcher and its unregister
/// publication. A hold parks at its point, reports the park, and resumes once
/// its release sender is used or dropped.
#[cfg(test)]
#[derive(Default)]
struct WatcherTestHooks {
    wake_hold: Option<WatcherTestHold>,
    kickoff_hold: Option<WatcherTestHold>,
    kickoff_refused: Option<tokio::sync::oneshot::Sender<()>>,
    publication_waits: Option<tokio::sync::oneshot::Sender<()>>,
    unfinished_teardown: Option<tokio::sync::mpsc::UnboundedSender<UnfinishedLoopTeardown>>,
}

#[cfg(test)]
type WatcherTestHold = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

/// One runtime-loop watcher kickoff in flight on its exact teardown slot.
///
/// The watcher takes it before it upgrades the machine and drops it only
/// after every alias the kickoff took (the machine, the session driver it
/// observed) is dropped. Dropping it wakes an unregister publication that
/// waits for the slot's kickoffs.
pub(crate) struct RuntimeLoopWatcherKickoff {
    slot: std::sync::Arc<RuntimeLoopTeardownSlot>,
}

impl Drop for RuntimeLoopWatcherKickoff {
    fn drop(&mut self) {
        let mut in_flight = self
            .slot
            .watcher_kickoffs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *in_flight = in_flight.saturating_sub(1);
        if *in_flight == 0 {
            self.slot.watcher_kickoffs_released.notify_waiters();
        }
    }
}

#[derive(Clone)]
struct RuntimeLoopRecoveryContext {
    authority_binding: RuntimeLoopAuthorityBinding,
    completions: Option<crate::meerkat_machine::SharedCompletionRegistry>,
}

/// Exact in-process recovery carrier for a persisted run outcome that has
/// completion waiters but no directed Interaction event/outbox. The carrier is
/// installed before the owning persistence await and is cleared only after the
/// generated run result reaches those process-local observers. Abnormal
/// teardown can therefore replay a terminal payload or report a durably failed
/// execution attempt without reclassifying either as a runless runtime
/// termination.
#[derive(Clone)]
struct PendingNondirectedRunTerminal {
    phase: PendingNondirectedRunTerminalPhase,
    input_ids: Vec<InputId>,
    run_id: RunId,
    terminal: Option<CoreApplyTerminal>,
    terminal_observation: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    completion_error_metadata: Option<meerkat_core::TurnErrorMetadata>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingNondirectedRunTerminalPhase {
    PreparingPersistence,
    Persisted,
}

#[derive(Clone, PartialEq, Eq)]
enum OwnedCommitCleanupState {
    InFlight {
        run_id: RunId,
    },
    /// The runtime loop stopped waiting for this run's commit at the store's
    /// declared outcome deadline and marked the session reload-required. The
    /// child still holds M and the payload; whether the commit lands is
    /// unknown until the store answers.
    InFlightPastDeadline {
        run_id: RunId,
    },
    RejectedAbortPending {
        run_id: RunId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnedTerminalizationState {
    InFlight {
        run_id: RunId,
    },
    /// As [`OwnedCommitCleanupState::InFlightPastDeadline`], for the run's
    /// terminalization.
    InFlightPastDeadline {
        run_id: RunId,
    },
    PersistedDirectedDrainPending {
        run_id: RunId,
    },
}

impl RuntimeLoopTeardownSlot {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn pending() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            state: std::sync::Mutex::new(RuntimeLoopTeardownState::Pending),
            last_unregister_result: std::sync::Mutex::new(None),
            disposition: std::sync::Mutex::new(
                RuntimeLoopTeardownDisposition::PreserveRegistration,
            ),
            recovery_context: None,
            owned_commit_cleanup_state: std::sync::Mutex::new(None),
            owned_terminalization_state: std::sync::Mutex::new(None),
            pending_nondirected_run_terminal: std::sync::Mutex::new(None),
            changed: tokio::sync::Notify::new(),
            watcher_kickoffs: std::sync::Mutex::new(0),
            watcher_kickoffs_released: tokio::sync::Notify::new(),
            #[cfg(feature = "test-support")]
            watcher_wake_support_hold: std::sync::Mutex::new(None),
            #[cfg(test)]
            watcher_test_hooks: std::sync::Mutex::default(),
        })
    }

    fn pending_with_recovery(
        authority_binding: RuntimeLoopAuthorityBinding,
        completions: Option<crate::meerkat_machine::SharedCompletionRegistry>,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            state: std::sync::Mutex::new(RuntimeLoopTeardownState::Pending),
            last_unregister_result: std::sync::Mutex::new(None),
            disposition: std::sync::Mutex::new(
                RuntimeLoopTeardownDisposition::PreserveRegistration,
            ),
            recovery_context: Some(RuntimeLoopRecoveryContext {
                authority_binding,
                completions,
            }),
            owned_commit_cleanup_state: std::sync::Mutex::new(None),
            owned_terminalization_state: std::sync::Mutex::new(None),
            pending_nondirected_run_terminal: std::sync::Mutex::new(None),
            changed: tokio::sync::Notify::new(),
            watcher_kickoffs: std::sync::Mutex::new(0),
            watcher_kickoffs_released: tokio::sync::Notify::new(),
            #[cfg(feature = "test-support")]
            watcher_wake_support_hold: std::sync::Mutex::new(None),
            #[cfg(test)]
            watcher_test_hooks: std::sync::Mutex::default(),
        })
    }

    fn stage_owned_commit_in_flight(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_commit_cleanup_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(current) = state.as_ref() {
            let current_run_id = match current {
                OwnedCommitCleanupState::InFlight { run_id }
                | OwnedCommitCleanupState::InFlightPastDeadline { run_id }
                | OwnedCommitCleanupState::RejectedAbortPending { run_id } => run_id,
            };
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime run {run_id} attempted to replace owned commit cleanup state for {current_run_id}"
                ),
            });
        }
        *state = Some(OwnedCommitCleanupState::InFlight {
            run_id: run_id.clone(),
        });
        Ok(())
    }

    fn mark_owned_commit_rejected_abort_pending(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_commit_cleanup_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(
            state.as_ref(),
            Some(
                OwnedCommitCleanupState::InFlight { run_id: current }
                    | OwnedCommitCleanupState::InFlightPastDeadline { run_id: current }
            ) if current == run_id
        ) {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "rejected runtime commit {run_id} lost its in-flight cleanup carrier"
                ),
            });
        }
        *state = Some(OwnedCommitCleanupState::RejectedAbortPending {
            run_id: run_id.clone(),
        });
        Ok(())
    }

    fn clear_owned_commit_in_flight(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_commit_cleanup_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match state.as_ref() {
            Some(OwnedCommitCleanupState::InFlight { run_id: current }) if current == run_id => {}
            Some(OwnedCommitCleanupState::InFlightPastDeadline { run_id: current })
                if current == run_id =>
            {
                // The loop gave up on this run at the deadline and failed its
                // waiters as outcome-unknown, and the reload cold-installs
                // durable truth. Clear the run's non-directed carrier in the
                // same step, while this carrier's lock is held: the
                // reload-required discard reads this carrier first and must
                // never find the other one alone.
                self.clear_pending_nondirected_run_terminal(run_id);
            }
            _ => {
                return Err(crate::RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "successful runtime commit {run_id} lost its in-flight cleanup carrier"
                    ),
                });
            }
        }
        *state = None;
        Ok(())
    }

    /// Record that the loop stopped waiting for `run_id`'s commit at the
    /// store's declared outcome deadline. `false` when the child already
    /// settled the carrier, so its outcome is known after all.
    fn mark_owned_commit_past_deadline(&self, run_id: &RunId) -> bool {
        let mut state = self
            .owned_commit_cleanup_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(
            state.as_ref(),
            Some(OwnedCommitCleanupState::InFlight { run_id: current }) if current == run_id
        ) {
            return false;
        }
        *state = Some(OwnedCommitCleanupState::InFlightPastDeadline {
            run_id: run_id.clone(),
        });
        true
    }

    fn complete_rejected_commit_abort(&self, run_id: &RunId) {
        let mut state = self
            .owned_commit_cleanup_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(
            state.as_ref(),
            Some(OwnedCommitCleanupState::RejectedAbortPending { run_id: current }) if current == run_id
        ) {
            *state = None;
        }
        drop(state);
        self.clear_pending_nondirected_run_terminal(run_id);
    }

    fn owned_commit_cleanup_state(&self) -> Option<OwnedCommitCleanupState> {
        self.owned_commit_cleanup_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Whether this slot's owned commit or terminalization is past its
    /// outcome deadline (test support).
    #[cfg(test)]
    pub(crate) fn owned_child_past_deadline_for_test(&self) -> bool {
        matches!(
            self.owned_commit_cleanup_state(),
            Some(OwnedCommitCleanupState::InFlightPastDeadline { .. })
        ) || matches!(
            self.owned_terminalization_state(),
            Some(OwnedTerminalizationState::InFlightPastDeadline { .. })
        )
    }

    fn stage_owned_terminalization_in_flight(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_terminalization_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(current) = state.as_ref() {
            let current_run_id = match current {
                OwnedTerminalizationState::InFlight { run_id }
                | OwnedTerminalizationState::InFlightPastDeadline { run_id }
                | OwnedTerminalizationState::PersistedDirectedDrainPending { run_id } => run_id,
            };
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime run {run_id} attempted to replace owned terminalization for {current_run_id}"
                ),
            });
        }
        *state = Some(OwnedTerminalizationState::InFlight {
            run_id: run_id.clone(),
        });
        Ok(())
    }

    fn clear_owned_terminalization_in_flight(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_terminalization_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match state.as_ref() {
            Some(OwnedTerminalizationState::InFlight { run_id: current }) if current == run_id => {}
            Some(OwnedTerminalizationState::InFlightPastDeadline { run_id: current })
                if current == run_id =>
            {
                // As for a commit past its deadline: the reload reads durable
                // truth, so the run's non-directed carrier goes in the same
                // step.
                self.clear_pending_nondirected_run_terminal(run_id);
            }
            _ => {
                return Err(crate::RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "runtime run {run_id} lost its owned terminalization cleanup carrier"
                    ),
                });
            }
        }
        *state = None;
        Ok(())
    }

    /// Record that the loop stopped waiting for `run_id`'s terminalization at
    /// the store's declared outcome deadline. `false` when the child already
    /// settled the carrier.
    fn mark_owned_terminalization_past_deadline(&self, run_id: &RunId) -> bool {
        let mut state = self
            .owned_terminalization_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(
            state.as_ref(),
            Some(OwnedTerminalizationState::InFlight { run_id: current }) if current == run_id
        ) {
            return false;
        }
        *state = Some(OwnedTerminalizationState::InFlightPastDeadline {
            run_id: run_id.clone(),
        });
        true
    }

    fn mark_owned_terminalization_directed_drain_pending(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_terminalization_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match state.as_ref() {
            Some(OwnedTerminalizationState::InFlight { run_id: current }) if current == run_id => {}
            Some(OwnedTerminalizationState::InFlightPastDeadline { run_id: current })
                if current == run_id =>
            {
                // No loop is left to drain the run's directed terminals: the
                // next runtime loop's startup drains the persisted outboxes,
                // so the run's carriers go now.
                self.clear_pending_nondirected_run_terminal(run_id);
                *state = None;
                return Ok(());
            }
            _ => {
                return Err(crate::RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "runtime run {run_id} lost its in-flight terminalization before directed drain handoff"
                    ),
                });
            }
        }
        *state = Some(OwnedTerminalizationState::PersistedDirectedDrainPending {
            run_id: run_id.clone(),
        });
        Ok(())
    }

    fn clear_owned_terminalization_directed_drain(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut state = self
            .owned_terminalization_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(
            state.as_ref(),
            Some(OwnedTerminalizationState::PersistedDirectedDrainPending { run_id: current }) if current == run_id
        ) {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime run {run_id} lost its persisted directed terminal drain carrier"
                ),
            });
        }
        *state = None;
        Ok(())
    }

    fn owned_terminalization_state(&self) -> Option<OwnedTerminalizationState> {
        self.owned_terminalization_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn stage_prepared_nondirected_run_terminal(
        &self,
        terminal: PendingNondirectedRunTerminal,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut pending = self
            .pending_nondirected_run_terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(current) = pending.as_ref() {
            return Err(crate::RuntimeDriverError::Internal(format!(
                "runtime loop attempted to replace pending non-directed terminal for run {} with {}",
                current.run_id, terminal.run_id
            )));
        }
        *pending = Some(terminal);
        Ok(())
    }

    fn mark_nondirected_run_terminal_persisted(
        &self,
        run_id: &RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut pending = self
            .pending_nondirected_run_terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(terminal) = pending.as_mut() else {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "persisted non-directed run {run_id} lost its in-process terminal carrier"
                ),
            });
        };
        if &terminal.run_id != run_id
            || terminal.phase != PendingNondirectedRunTerminalPhase::PreparingPersistence
        {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "persisted non-directed run {run_id} found mismatched terminal carrier for {}",
                    terminal.run_id
                ),
            });
        }
        terminal.phase = PendingNondirectedRunTerminalPhase::Persisted;
        Ok(())
    }

    fn set_nondirected_run_terminal_completion_error(
        &self,
        run_id: &RunId,
        completion_error_metadata: Option<meerkat_core::TurnErrorMetadata>,
    ) -> Result<(), crate::RuntimeDriverError> {
        let mut pending = self
            .pending_nondirected_run_terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(terminal) = pending.as_mut() else {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "non-directed terminalization for run {run_id} lost its in-process carrier"
                ),
            });
        };
        if &terminal.run_id != run_id
            || terminal.phase != PendingNondirectedRunTerminalPhase::PreparingPersistence
        {
            return Err(crate::RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "non-directed terminalization for run {run_id} found mismatched carrier for {}",
                    terminal.run_id
                ),
            });
        }
        terminal.completion_error_metadata = completion_error_metadata;
        Ok(())
    }

    fn pending_nondirected_run_terminal(&self) -> Option<PendingNondirectedRunTerminal> {
        self.pending_nondirected_run_terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn clear_pending_nondirected_run_terminal(&self, run_id: &RunId) {
        let mut pending = self
            .pending_nondirected_run_terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending
            .as_ref()
            .is_some_and(|terminal| &terminal.run_id == run_id)
        {
            *pending = None;
        }
    }

    pub(crate) fn disposition(&self) -> RuntimeLoopTeardownDisposition {
        *self
            .disposition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn last_unregister_result(&self) -> Option<Result<(), crate::RuntimeDriverError>> {
        self.last_unregister_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn clear_last_unregister_result(&self) {
        *self
            .last_unregister_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Begin one watcher kickoff, which may take the machine and the session
    /// driver it observes.
    ///
    /// `None` once a successful unregister of this exact slot has
    /// acknowledged its result: that publication may already be under way
    /// and the registration is gone, so the watcher has nothing left to
    /// observe and must not take the machine again. The check and the count
    /// share the acknowledgement's lock, so every kickoff either began before
    /// the acknowledgement (and the publication waits for it) or sees it.
    pub(crate) fn begin_watcher_kickoff(
        self: &std::sync::Arc<Self>,
    ) -> Option<RuntimeLoopWatcherKickoff> {
        let last_unregister_result = self
            .last_unregister_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(*last_unregister_result, Some(Ok(()))) {
            return None;
        }
        let mut in_flight = self
            .watcher_kickoffs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *in_flight = in_flight.saturating_add(1);
        Some(RuntimeLoopWatcherKickoff {
            slot: std::sync::Arc::clone(self),
        })
    }

    /// Wait until no watcher kickoff of this slot holds its aliases any more.
    ///
    /// An unregister of this slot calls this after acknowledging its result
    /// and before publishing it. A kickoff never waits for that publication,
    /// so this cannot wait on itself.
    pub(crate) async fn watcher_kickoffs_released(&self) {
        loop {
            let mut released = std::pin::pin!(self.watcher_kickoffs_released.notified());
            released.as_mut().enable();
            if *self
                .watcher_kickoffs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                == 0
            {
                return;
            }
            #[cfg(test)]
            self.report_watcher_test_witness(|hooks| hooks.publication_waits.take());
            released.await;
        }
    }

    /// Park this slot's watcher right after its wake, before its kickoff
    /// (test support): a watcher that the scheduler runs late.
    #[cfg(test)]
    pub(crate) fn test_hold_watcher_wake(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.arm_watcher_test_hold(|hooks, hold| hooks.wake_hold = Some(hold))
    }

    /// Park this slot's next watcher kickoff after its work and before it
    /// releases its aliases (test support).
    #[cfg(test)]
    pub(crate) fn test_hold_next_watcher_kickoff(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.arm_watcher_test_hold(|hooks, hold| hooks.kickoff_hold = Some(hold))
    }

    /// Report the next time this slot's watcher is refused a kickoff (test
    /// support).
    #[cfg(test)]
    pub(crate) fn test_witness_watcher_kickoff_refused(
        &self,
    ) -> tokio::sync::oneshot::Receiver<()> {
        self.arm_watcher_test_witness(|hooks, witness| hooks.kickoff_refused = Some(witness))
    }

    /// Report the next time an unregister publication of this slot waits for
    /// a watcher kickoff still in flight (test support).
    #[cfg(test)]
    pub(crate) fn test_witness_publication_waits_for_kickoff(
        &self,
    ) -> tokio::sync::oneshot::Receiver<()> {
        self.arm_watcher_test_witness(|hooks, witness| hooks.publication_waits = Some(witness))
    }

    /// Report everything this slot's watcher says about a teardown that did
    /// not finish within its wait, in the order it says it (test support).
    #[cfg(test)]
    pub(crate) fn test_witness_watcher_unfinished_teardown(
        &self,
    ) -> tokio::sync::mpsc::UnboundedReceiver<UnfinishedLoopTeardown> {
        let (witness_tx, witness_rx) = tokio::sync::mpsc::unbounded_channel();
        self.watcher_test_hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unfinished_teardown = Some(witness_tx);
        witness_rx
    }

    #[cfg(test)]
    fn report_watcher_unfinished_teardown(&self, unfinished: UnfinishedLoopTeardown) {
        let hooks = self
            .watcher_test_hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(witness) = hooks.unfinished_teardown.as_ref() {
            let _ = witness.send(unfinished);
        }
    }

    /// Park this slot's watcher right after its wake, before its kickoff,
    /// for a row of another crate: the loop has exited and nothing has taken
    /// its teardown up. The receiver resolves when the watcher parks;
    /// sending on (or dropping) the returned sender lets it go on. The same
    /// point as [`Self::test_hold_watcher_wake`], which only this crate's
    /// own tests can reach.
    #[cfg(feature = "test-support")]
    pub(crate) fn support_hold_watcher_wake(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .watcher_wake_support_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((parked_tx, release_rx));
        (parked_rx, release_tx)
    }

    #[cfg(feature = "test-support")]
    async fn run_watcher_wake_support_hold(&self) {
        let hold = self
            .watcher_wake_support_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((parked_tx, release_rx)) = hold {
            let _ = parked_tx.send(());
            let _ = release_rx.await;
        }
    }

    #[cfg(test)]
    fn arm_watcher_test_hold(
        &self,
        arm: impl FnOnce(&mut WatcherTestHooks, WatcherTestHold),
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        arm(
            &mut self
                .watcher_test_hooks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            (parked_tx, release_rx),
        );
        (parked_rx, release_tx)
    }

    #[cfg(test)]
    fn arm_watcher_test_witness(
        &self,
        arm: impl FnOnce(&mut WatcherTestHooks, tokio::sync::oneshot::Sender<()>),
    ) -> tokio::sync::oneshot::Receiver<()> {
        let (witness_tx, witness_rx) = tokio::sync::oneshot::channel();
        arm(
            &mut self
                .watcher_test_hooks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            witness_tx,
        );
        witness_rx
    }

    #[cfg(test)]
    async fn run_watcher_test_hold(
        &self,
        take: impl FnOnce(&mut WatcherTestHooks) -> Option<WatcherTestHold>,
    ) {
        let hold = take(
            &mut self
                .watcher_test_hooks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        if let Some((parked_tx, release_rx)) = hold {
            let _ = parked_tx.send(());
            let _ = release_rx.await;
        }
    }

    #[cfg(test)]
    fn report_watcher_test_witness(
        &self,
        take: impl FnOnce(&mut WatcherTestHooks) -> Option<tokio::sync::oneshot::Sender<()>>,
    ) {
        let witness = take(
            &mut self
                .watcher_test_hooks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        if let Some(witness) = witness {
            let _ = witness.send(());
        }
    }

    fn publish(&self, mut handoff: RuntimeLoopExitHandoff) {
        let mut retained_receipt = None;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(*state, RuntimeLoopTeardownState::Pending) {
            *self
                .disposition
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = handoff.terminal.disposition;
            // The owned unregister worker can fail while the loop is still in
            // CoreExecutor::apply (for example, persisting BeginUnregister may
            // fail before it takes the attachment). Reconcile that retained
            // result while publishing under the same lock order used by
            // acknowledge_unregister_result, otherwise the stop caller can
            // wait forever on a receipt that arrived one instruction late.
            let retained_result = self
                .last_unregister_result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(result) = retained_result {
                let stop_completion = handoff.terminal.stop_completion.take();
                if !stop_completion.is_empty() {
                    retained_receipt =
                        Some((RuntimeLoopCleanupReceipt { stop_completion }, result));
                }
            }
            *state = RuntimeLoopTeardownState::Ready(handoff);
            drop(state);
            self.changed.notify_waiters();
        }
        if let Some((receipt, result)) = retained_receipt {
            // Only the acknowledgement is consumed. The exact executor and
            // its default stop-hook retry obligation remain Ready for an
            // explicit retry of the failed unregister saga.
            receipt.acknowledge(result);
        }
    }

    pub(crate) async fn wait_until_published(&self) {
        loop {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            let pending = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_pending();
            if !pending {
                return;
            }
            changed.await;
        }
    }

    /// True only when the runtime loop has already released its executor, so
    /// the disposal protocol can be entered without parking.
    ///
    /// This exists for callers that must decline rather than wait. Of the four
    /// slot states, exactly two park:  `Pending` means the loop body is still
    /// running and may take arbitrarily long to publish, and `Cleaning` means
    /// another owner holds the handoff mid-claim. Both make
    /// [`Self::wait_until_published`] and
    /// [`Self::discard_after_reload_required`] blocking operations.  `Ready`
    /// and `Cleaned` both answer immediately - the handoff is there to claim,
    /// or it was already discharged - and neither can return to a parking
    /// state without a new attachment, which would install a new slot.
    pub(crate) fn exit_handoff_is_settled(&self) -> bool {
        matches!(
            &*self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            RuntimeLoopTeardownState::Ready(_) | RuntimeLoopTeardownState::Cleaned(_)
        )
    }

    /// Consume the exact executor handoff after its registration loses durable
    /// authority, without publishing an ordinary stop or unregister terminal.
    ///
    /// A rejected boundary may still own an invisible live projection. That
    /// projection is mechanically aborted before the executor is dropped.
    /// Any carrier whose durable outcome is ambiguous remains a hard refusal:
    /// only cold recovery may interpret durable truth after `ReloadRequired`.
    pub(crate) async fn discard_after_reload_required(
        &self,
    ) -> Result<(), crate::RuntimeDriverError> {
        enum DiscardClaim {
            Handoff(RuntimeLoopExitHandoff),
            AlreadyCleaned,
            Wait,
        }

        loop {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            let claim = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match std::mem::replace(&mut *state, RuntimeLoopTeardownState::Cleaning) {
                    RuntimeLoopTeardownState::Ready(handoff) => DiscardClaim::Handoff(handoff),
                    RuntimeLoopTeardownState::Cleaned(receipt) => {
                        *state = RuntimeLoopTeardownState::Cleaned(receipt);
                        DiscardClaim::AlreadyCleaned
                    }
                    RuntimeLoopTeardownState::Pending => {
                        *state = RuntimeLoopTeardownState::Pending;
                        DiscardClaim::Wait
                    }
                    RuntimeLoopTeardownState::Cleaning => {
                        *state = RuntimeLoopTeardownState::Cleaning;
                        DiscardClaim::Wait
                    }
                }
            };
            let handoff = match claim {
                DiscardClaim::Handoff(handoff) => handoff,
                DiscardClaim::AlreadyCleaned => return Ok(()),
                DiscardClaim::Wait => {
                    changed.await;
                    continue;
                }
            };

            let mut cleanup_guard = RuntimeLoopCleanupGuard::new(self, handoff);
            match self.owned_commit_cleanup_state() {
                Some(OwnedCommitCleanupState::RejectedAbortPending { run_id }) => {
                    cleanup_guard
                        .handoff_mut()?
                        .executor
                        .abort_rejected_run_projections()
                        .await
                        .map_err(|error| {
                            crate::RuntimeDriverError::Internal(format!(
                                "failed to abort rejected runtime projections before durability-reload discard: {error}"
                            ))
                        })?;
                    self.complete_rejected_commit_abort(&run_id);
                }
                Some(OwnedCommitCleanupState::InFlight { run_id }) => {
                    return Err(crate::RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "durability-reload discard observed commit {run_id} before its owned outcome"
                        ),
                    });
                }
                Some(OwnedCommitCleanupState::InFlightPastDeadline { run_id }) => {
                    return Err(past_deadline_reload_refusal("commit", &run_id));
                }
                None => {}
            }
            match self.owned_terminalization_state() {
                Some(OwnedTerminalizationState::InFlightPastDeadline { run_id }) => {
                    return Err(past_deadline_reload_refusal("terminalization", &run_id));
                }
                Some(state) => {
                    return Err(crate::RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "durability-reload discard observed ambiguous terminalization carrier: {state:?}"
                        ),
                    });
                }
                None => {}
            }
            if let Some(pending) = self.pending_nondirected_run_terminal() {
                return Err(crate::RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "durability-reload discard observed ambiguous non-directed terminal carrier for run {}",
                        pending.run_id
                    ),
                });
            }

            cleanup_guard.fail_stop_completion(
                crate::RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason:
                        "runtime registration discarded after durability reload became required"
                            .to_string(),
                },
            )?;
            let handoff = cleanup_guard.complete()?;
            // Dropping the exact executor handoff releases any mutation fence
            // retained by machine-managed post-stop decoration. This must
            // happen before publishing Cleaned so a recovery worker awakened
            // by that state can safely acquire M.
            drop(handoff);
            *self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                RuntimeLoopTeardownState::Cleaned(None);
            self.changed.notify_waiters();
            return Ok(());
        }
    }

    /// Run the external executor cleanup once. The exact stop acknowledgement
    /// remains retained in the slot after success until the owned unregister
    /// supervisor publishes the saga's final typed result.
    pub(crate) async fn cleanup_once(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> Result<(), crate::RuntimeDriverError> {
        enum CleanupClaim {
            Handoff(RuntimeLoopExitHandoff),
            AlreadyCleaned,
            Wait,
        }
        loop {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            let claim = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match std::mem::replace(&mut *state, RuntimeLoopTeardownState::Cleaning) {
                    RuntimeLoopTeardownState::Ready(handoff) => CleanupClaim::Handoff(handoff),
                    RuntimeLoopTeardownState::Cleaned(receipt) => {
                        *state = RuntimeLoopTeardownState::Cleaned(receipt);
                        CleanupClaim::AlreadyCleaned
                    }
                    RuntimeLoopTeardownState::Pending => {
                        *state = RuntimeLoopTeardownState::Pending;
                        CleanupClaim::Wait
                    }
                    RuntimeLoopTeardownState::Cleaning => {
                        *state = RuntimeLoopTeardownState::Cleaning;
                        CleanupClaim::Wait
                    }
                }
            };
            let handoff = match claim {
                CleanupClaim::Handoff(handoff) => handoff,
                CleanupClaim::AlreadyCleaned => return Ok(()),
                CleanupClaim::Wait => {
                    changed.await;
                    continue;
                }
            };

            let mut cleanup_guard = RuntimeLoopCleanupGuard::new(self, handoff);
            let (requires_abnormal_exit_recovery, requires_projection_recovery) = {
                let terminal = &cleanup_guard.handoff_mut()?.terminal;
                (
                    terminal.executor_stop_retry_reason.is_some()
                        || terminal.deferred_executor_stop_error.is_some()
                        || self.owned_commit_cleanup_state().is_some()
                        || self.owned_terminalization_state().is_some()
                        || self.pending_nondirected_run_terminal().is_some(),
                    terminal.disposition.requires_projection_recovery(),
                )
            };
            if requires_projection_recovery
                && requires_abnormal_exit_recovery
                && let Some(recovery_context) = self.recovery_context.as_ref()
                && let Err(error) = recover_committed_runtime_projections_before_teardown(
                    driver,
                    cleanup_guard.handoff_mut()?.executor.as_mut(),
                    self,
                    recovery_context,
                )
                .await
            {
                cleanup_guard.fail_stop_completion(error.clone())?;
                return Err(error);
            }
            if let Some(error) = cleanup_guard
                .handoff_mut()?
                .terminal
                .deferred_executor_stop_error
                .take()
            {
                cleanup_guard.fail_stop_completion(error.clone())?;
                return Err(error);
            }
            if let Some(reason) = cleanup_guard
                .handoff_mut()?
                .terminal
                .executor_stop_retry_reason
                .clone()
            {
                if let Err(error) = crate::control_plane::apply_runtime_executor_stop_hook(
                    cleanup_guard.handoff_mut()?.executor.as_mut(),
                    reason,
                )
                .await
                .map_err(|error| {
                    crate::RuntimeDriverError::Internal(format!(
                        "failed to retry stop-runtime-executor effect: {error}"
                    ))
                }) {
                    cleanup_guard.fail_stop_completion(error.clone())?;
                    return Err(error);
                }
                cleanup_guard
                    .handoff_mut()?
                    .terminal
                    .executor_stop_retry_reason = None;
            }
            let publication_handle = cleanup_guard.handoff_mut()?.executor.publication_handle();
            let completions = self
                .recovery_context
                .as_ref()
                .and_then(|recovery| recovery.completions.as_ref());
            let runless_terminal = self
                .recovery_context
                .as_ref()
                .map(|recovery| recovery.authority_binding.runless_terminal_announcement())
                .unwrap_or_default();
            if let Err(error) = crate::control_plane::terminalize_async_stop_announcing(
                driver,
                completions,
                publication_handle,
                None,
                runless_terminal,
            )
            .await
            {
                cleanup_guard.fail_stop_completion(error.clone())?;
                return Err(error);
            }
            let cleanup_result = cleanup_guard
                .handoff_mut()?
                .executor
                .cleanup_after_runtime_stop_terminalized()
                .await
                .map_err(|error| {
                    crate::RuntimeDriverError::Internal(format!(
                        "required executor cleanup failed after durable runtime stop: {error}"
                    ))
                });
            match cleanup_result {
                Ok(()) => {
                    let mut handoff = cleanup_guard.complete()?;
                    let receipt = RuntimeLoopCleanupReceipt {
                        stop_completion: handoff.terminal.stop_completion.take(),
                    };
                    *self
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) =
                        RuntimeLoopTeardownState::Cleaned(Some(receipt));
                    self.changed.notify_waiters();
                    return Ok(());
                }
                Err(error) => {
                    cleanup_guard.fail_stop_completion(error.clone())?;
                    return Err(error);
                }
            }
        }
    }

    /// Publish the exact saga result to the retained stop acknowledgement.
    /// On worker panic before cleanup completes, fail the acknowledgement but
    /// leave the executor in `Ready` for an explicit unregister retry.
    pub(crate) fn acknowledge_unregister_result(
        &self,
        result: Result<(), crate::RuntimeDriverError>,
    ) {
        let receipt = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *self
                .last_unregister_result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result.clone());
            match &mut *state {
                RuntimeLoopTeardownState::Cleaned(receipt) => receipt.take(),
                RuntimeLoopTeardownState::Ready(handoff) => {
                    let stop_completion = handoff.terminal.stop_completion.take();
                    (!stop_completion.is_empty())
                        .then_some(RuntimeLoopCleanupReceipt { stop_completion })
                }
                RuntimeLoopTeardownState::Pending | RuntimeLoopTeardownState::Cleaning => None,
            }
        };
        if let Some(receipt) = receipt {
            receipt.acknowledge(result);
        }
    }

    /// Publish an ordinary-stop coordinator result to the exact stop request
    /// without recording unregister terminal truth. Completed cleanup remains
    /// retryable through the entry-owned stop coordinator.
    pub(crate) fn acknowledge_runtime_stop_result(
        &self,
        result: Result<(), crate::RuntimeDriverError>,
    ) {
        let receipt = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match &mut *state {
                RuntimeLoopTeardownState::Cleaned(receipt) => receipt.take(),
                RuntimeLoopTeardownState::Ready(handoff) => {
                    let stop_completion = handoff.terminal.stop_completion.take();
                    (!stop_completion.is_empty())
                        .then_some(RuntimeLoopCleanupReceipt { stop_completion })
                }
                RuntimeLoopTeardownState::Pending | RuntimeLoopTeardownState::Cleaning => None,
            }
        };
        if let Some(receipt) = receipt {
            receipt.acknowledge(result);
        }
    }
}

impl RuntimeLoopTeardownState {
    fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }
}

/// Exact acknowledgement retained until cleanup and unregister durability have
/// both reached a typed result.
pub(crate) struct RuntimeLoopCleanupReceipt {
    stop_completion: crate::effect::StopEffectCompletions,
}

impl RuntimeLoopCleanupReceipt {
    pub(crate) fn acknowledge(self, result: Result<(), crate::RuntimeDriverError>) {
        self.stop_completion.acknowledge(result);
    }
}

struct RuntimeLoopCleanupGuard<'a> {
    slot: &'a RuntimeLoopTeardownSlot,
    handoff: Option<RuntimeLoopExitHandoff>,
}

impl<'a> RuntimeLoopCleanupGuard<'a> {
    fn new(slot: &'a RuntimeLoopTeardownSlot, handoff: RuntimeLoopExitHandoff) -> Self {
        Self {
            slot,
            handoff: Some(handoff),
        }
    }

    fn handoff_mut(&mut self) -> Result<&mut RuntimeLoopExitHandoff, crate::RuntimeDriverError> {
        self.handoff.as_mut().ok_or_else(|| {
            crate::RuntimeDriverError::Internal(
                "runtime-loop cleanup guard lost its handoff".into(),
            )
        })
    }

    fn fail_stop_completion(
        &mut self,
        error: crate::RuntimeDriverError,
    ) -> Result<(), crate::RuntimeDriverError> {
        self.handoff_mut()?
            .terminal
            .stop_completion
            .take()
            .acknowledge(Err(error));
        Ok(())
    }

    fn complete(mut self) -> Result<RuntimeLoopExitHandoff, crate::RuntimeDriverError> {
        self.handoff.take().ok_or_else(|| {
            crate::RuntimeDriverError::Internal("runtime-loop cleanup guard completed twice".into())
        })
    }
}

impl Drop for RuntimeLoopCleanupGuard<'_> {
    fn drop(&mut self) {
        let Some(handoff) = self.handoff.take() else {
            return;
        };
        *self
            .slot
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            RuntimeLoopTeardownState::Ready(handoff);
        self.slot.changed.notify_waiters();
    }
}

struct RuntimeLoopHandoffGuard {
    slot: std::sync::Arc<RuntimeLoopTeardownSlot>,
    executor: Option<Box<dyn meerkat_core::lifecycle::CoreExecutor>>,
    fallback_disposition: RuntimeLoopTeardownDisposition,
}

impl RuntimeLoopHandoffGuard {
    fn new(
        slot: std::sync::Arc<RuntimeLoopTeardownSlot>,
        executor: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    ) -> Self {
        Self {
            slot,
            executor: Some(executor),
            // The guard is constructed before the loop task is spawned.  An
            // executor therefore remains unserved until the second startup
            // gate is observed inside the task, including when the spawned
            // future is aborted before its first poll.
            fallback_disposition: RuntimeLoopTeardownDisposition::UnservedAttachment,
        }
    }

    fn set_fallback_disposition(&mut self, disposition: RuntimeLoopTeardownDisposition) {
        self.fallback_disposition = disposition;
    }

    fn executor_mut(
        &mut self,
    ) -> Result<&mut (dyn meerkat_core::lifecycle::CoreExecutor + '_), crate::RuntimeDriverError>
    {
        match self.executor.as_mut() {
            Some(executor) => Ok(executor.as_mut()),
            None => Err(crate::RuntimeDriverError::Internal(
                "runtime-loop handoff guard lost its executor".into(),
            )),
        }
    }

    fn publish(
        &mut self,
        terminal: RuntimeLoopTerminalHandoff,
    ) -> Result<(), crate::RuntimeDriverError> {
        let executor = self.executor.take().ok_or_else(|| {
            crate::RuntimeDriverError::Internal(
                "runtime-loop handoff guard published its executor twice".into(),
            )
        })?;
        self.slot
            .publish(RuntimeLoopExitHandoff { executor, terminal });
        Ok(())
    }
}

impl Drop for RuntimeLoopHandoffGuard {
    fn drop(&mut self) {
        if let Some(executor) = self.executor.take() {
            self.slot.publish(RuntimeLoopExitHandoff {
                executor,
                terminal: RuntimeLoopTerminalHandoff {
                    disposition: self.fallback_disposition,
                    ..RuntimeLoopTerminalHandoff::default()
                },
            });
        }
    }
}

pub(crate) struct SpawnedRuntimeLoop {
    pub(crate) loop_handle: tokio::task::JoinHandle<()>,
    pub(crate) teardown_slot: std::sync::Arc<RuntimeLoopTeardownSlot>,
    pub(crate) startup: std::sync::Arc<RuntimeLoopStartupSlot>,
    pub(crate) startup_authority_transfer: Option<RuntimeLoopStartupAuthorityTransfer>,
    pub(crate) serving_release: Option<RuntimeLoopServingRelease>,
}

impl SpawnedRuntimeLoop {
    pub(crate) fn startup_slot(&self) -> std::sync::Arc<RuntimeLoopStartupSlot> {
        std::sync::Arc::clone(&self.startup)
    }

    pub(crate) fn take_startup_authority_transfer(
        &mut self,
    ) -> Result<RuntimeLoopStartupAuthorityTransfer, crate::RuntimeDriverError> {
        self.startup_authority_transfer.take().ok_or_else(|| {
            crate::RuntimeDriverError::Internal(
                "runtime-loop startup authority transfer was already taken".to_string(),
            )
        })
    }

    pub(crate) fn take_serving_release(
        &mut self,
    ) -> Result<RuntimeLoopServingRelease, crate::RuntimeDriverError> {
        self.serving_release.take().ok_or_else(|| {
            crate::RuntimeDriverError::Internal(
                "runtime-loop serving release was already taken".to_string(),
            )
        })
    }
}

/// Exact second phase of runtime-loop startup.
///
/// Startup reconciliation may inspect the executor, but the loop cannot enter
/// its work-select until the attachment owner has committed every mechanical
/// sidecar associated with that exact attachment.
pub(crate) struct RuntimeLoopServingRelease {
    sender: tokio::sync::oneshot::Sender<()>,
}

impl RuntimeLoopServingRelease {
    pub(crate) fn release(self) -> Result<(), crate::RuntimeDriverError> {
        self.sender.send(()).map_err(|()| {
            crate::RuntimeDriverError::Internal(
                "runtime loop exited before its attachment became serving".to_string(),
            )
        })
    }

    #[cfg(test)]
    pub(crate) fn closed_receiver_for_test() -> Self {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        drop(receiver);
        Self { sender }
    }
}

pub(crate) struct RuntimeLoopStartupAuthorityTransfer {
    sender: tokio::sync::oneshot::Sender<Option<crate::tokio::sync::OwnedMutexGuard<()>>>,
}

impl RuntimeLoopStartupAuthorityTransfer {
    pub(crate) fn send(
        self,
        authority_guard: Option<crate::tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<(), crate::RuntimeDriverError> {
        self.sender.send(authority_guard).map_err(|_| {
            crate::RuntimeDriverError::Internal(
                "runtime-loop exited before accepting startup authority".to_string(),
            )
        })
    }
}

/// Publishes exactly one typed startup result for the runtime-loop attachment.
///
/// The guard is constructed before the loop task is spawned, so aborting the
/// task before its first poll still fails the waiter instead of leaving
/// `ensure_session_with_executor` blocked forever.
struct RuntimeLoopStartupGuard {
    slot: std::sync::Arc<RuntimeLoopStartupSlot>,
    published: bool,
}

impl RuntimeLoopStartupGuard {
    fn new(slot: std::sync::Arc<RuntimeLoopStartupSlot>) -> Self {
        Self {
            slot,
            published: false,
        }
    }

    fn publish(&mut self, result: Result<(), String>) {
        self.slot.publish(result);
        self.published = true;
    }
}

impl Drop for RuntimeLoopStartupGuard {
    fn drop(&mut self) {
        if !self.published {
            self.slot.publish(Err(
                "runtime loop exited before startup reconciliation completed".to_string(),
            ));
        }
    }
}

/// Mechanical readiness handoff from the loop to its attachment caller.
///
/// Attachment publication alone is not readiness: the loop first has to
/// reconcile the durable compaction projection outbox through its exact
/// executor. The slot keeps that boundary cancellation-safe and race-free.
pub(crate) struct RuntimeLoopStartupSlot {
    result: std::sync::Mutex<Option<Result<(), String>>>,
    changed: tokio::sync::Notify,
}

impl RuntimeLoopStartupSlot {
    fn pending() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            result: std::sync::Mutex::new(None),
            changed: tokio::sync::Notify::new(),
        })
    }

    fn publish(&self, result: Result<(), String>) {
        let mut current = self
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if current.is_some() {
            return;
        }
        *current = Some(result);
        drop(current);
        self.changed.notify_waiters();
    }

    pub(crate) async fn wait(&self) -> Result<(), crate::RuntimeDriverError> {
        loop {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            if let Some(result) = self
                .result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
            {
                return result.map_err(crate::RuntimeDriverError::Internal);
            }
            changed.await;
        }
    }
}

async fn apply_runtime_loop_effect_and_record_handoff(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    mut effect: crate::effect::RuntimeEffect,
    handoff: &mut RuntimeLoopTerminalHandoff,
    turn_finalization_guard: Option<
        Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
    >,
) -> bool {
    let effect_is_stop = effect.is_stop();
    let stop_completion = effect.take_stop_completion();
    match crate::control_plane::apply_runtime_loop_executor_effect(
        driver,
        completions,
        executor,
        effect,
        turn_finalization_guard,
        handoff.runless_terminal_announcement(),
    )
    .await
    {
        Ok(crate::control_plane::RuntimeLoopEffectOutcome::Continue) => false,
        Ok(
            crate::control_plane::RuntimeLoopEffectOutcome::StopTerminalizedNeedsExternalCleanup,
        ) => {
            handoff.stop_completion.adopt(stop_completion);
            handoff.executor_stop_retry_reason = None;
            handoff.deferred_executor_stop_error = None;
            true
        }
        Err(failure) => {
            tracing::error!(
                error = %failure.error,
                "failed to apply runtime-loop executor effect"
            );
            record_runtime_loop_effect_failure_handoff(
                handoff,
                stop_completion,
                effect_is_stop,
                failure,
            );
            true
        }
    }
}

fn record_runtime_loop_effect_failure_handoff(
    handoff: &mut RuntimeLoopTerminalHandoff,
    stop_completion: Option<crate::effect::StopEffectCompletion>,
    effect_is_stop: bool,
    failure: crate::control_plane::RuntimeLoopEffectFailure,
) {
    handoff.stop_completion.adopt(stop_completion);
    match (failure.executor_stop_retry_reason, effect_is_stop) {
        (Some(reason), _) => {
            // Preserve the existing stop-hook retry contract: the first
            // cleanup attempt reports the original stop error, while the
            // retained exact executor remains available for an explicit retry
            // of that same stop request.
            handoff.executor_stop_retry_reason = Some(reason);
            handoff.deferred_executor_stop_error = Some(failure.error);
        }
        (None, true) => {
            // The stop hook succeeded, but machine terminalization failed.
            // Machine-managed executors now retain the exact mutation fence;
            // invoking the stop hook again would try to reacquire that same
            // non-reentrant fence. Preserve the established cleanup contract:
            // the retained handoff immediately retries terminalization without
            // repeating Stop.
            handoff.executor_stop_retry_reason = None;
            handoff.deferred_executor_stop_error = None;
        }
        (None, false) => {
            // A failed non-stop effect also exits the runtime loop, but it has
            // not yet crossed the canonical executor-stop seam. Retain that
            // obligation so post-loop cleanup first runs the stop hook (and,
            // for machine-managed executors, mints the exact post-stop
            // mutation fence) instead of invoking cleanup against an executor
            // that is still AwaitingStop.
            handoff.executor_stop_retry_reason = Some(format!(
                "runtime executor effect failed before canonical stop: {}",
                failure.error
            ));
            handoff.deferred_executor_stop_error = None;
        }
    }
}

async fn stop_runtime_loop_executor_from_dsl_effect(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    reason: String,
    handoff: &mut RuntimeLoopTerminalHandoff,
    turn_finalization_guard: Option<
        Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
    >,
) -> bool {
    let (authority, quiescence) = {
        let driver = driver.lock().await;
        (driver.shared_dsl_authority(), driver.quiescence_counter())
    };

    let effects = match crate::meerkat_machine::apply_dsl_transition_on_authority(
        &authority,
        &quiescence,
        crate::meerkat_machine::dsl::MeerkatMachineInput::StopRuntimeExecutor {
            reason: reason.clone(),
        },
        "RuntimeLoopStopRuntimeExecutor",
    ) {
        Ok(effects) => effects,
        Err(error) => {
            tracing::error!(
                error = %error,
                "failed to apply DSL stop-runtime-executor transition after runtime loop snapshot failure"
            );
            handoff.executor_stop_retry_reason = Some(reason);
            return true;
        }
    };

    let projected_effect = match crate::effect::runtime_effect_projection_from_dsl_effects(&effects)
    {
        Ok(effect) => effect,
        Err(error) => {
            tracing::error!(
                error = %error,
                "DSL stop-runtime-executor transition did not emit a runtime effect fact"
            );
            handoff.executor_stop_retry_reason = Some(reason);
            return true;
        }
    };

    apply_runtime_loop_effect_and_record_handoff(
        driver,
        completions,
        executor,
        projected_effect.into_effect(),
        handoff,
        turn_finalization_guard,
    )
    .await
}

fn fail_completion_waiters(
    registry: &mut crate::completion::CompletionRegistry,
    input_ids: &[InputId],
    reason: impl Into<String>,
) {
    fail_closed_completion_waiters(registry, input_ids, reason);
}

/// What a failed run's completion error reports of its apply failure: the
/// cause's message as the detail, and the typed reason the cause keeps (a
/// refused scoped tool grant gate). These are the facts the failed-run
/// realization stages on the run's terminal completion candidate, so the
/// error a waiter receives on either completion path stays byte-identical to
/// it.
#[derive(Debug, Clone)]
struct RunFailureCompletionDetail {
    detail: String,
    reason: Option<meerkat_core::event::AgentErrorReason>,
}

impl RunFailureCompletionDetail {
    /// The detail and typed reason of `failure`.
    fn of_apply_failure(failure: &CoreApplyFailureCause) -> Self {
        Self {
            detail: failure.message().to_owned(),
            reason: failure.reason().cloned(),
        }
    }
}

/// A failure known only by its detail, such as a cancellation: it carries no
/// typed reason. A failed run is resolved from its cause
/// ([`RunFailureCompletionDetail::of_apply_failure`]) or, at teardown, from
/// the error its carrier staged, so its reason is never dropped.
impl From<String> for RunFailureCompletionDetail {
    fn from(detail: String) -> Self {
        Self {
            detail,
            reason: None,
        }
    }
}

fn machine_terminal_completion_error(
    driver: &crate::meerkat_machine::driver::DriverEntry,
    failure: impl Into<RunFailureCompletionDetail>,
) -> Result<Option<meerkat_core::TurnErrorMetadata>, crate::RuntimeDriverError> {
    let RunFailureCompletionDetail { detail, reason } = failure.into();
    let authority = driver.shared_dsl_authority();
    let auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let outcome = auth.state().terminal_outcome.ok_or_else(|| {
        crate::RuntimeDriverError::Internal(
            "missing generated terminal_outcome for runtime completion".to_string(),
        )
    })?;
    match outcome {
        crate::meerkat_machine::dsl::TurnTerminalOutcome::Cancelled => {
            // A cancelled terminal carries no failure cause, and
            // `terminal_cause_kind` is not this run's fact to read here.
            //
            // Refusing a specific cause on this arm was the same defect the
            // `Completed` arm below was written to fix, one arm over. The
            // refusal returned `Err`, which
            // [`realize_runtime_loop_terminal_owned`] turns into
            // `OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt`
            // by short-circuiting its `and_then` chain, and that ends the
            // runtime loop task for the remaining life of the process: the
            // session cannot run another turn.
            //
            // IT IS REACHABLE, BY TWO ORDINARY ROUTES.
            //
            // - A cancel inheriting an earlier run's cause. `RunCancelled`
            //   sets `terminal_outcome = Cancelled` and `turn_terminal_run_id`
            //   and does not touch `terminal_cause_kind` at all; neither do
            //   the other cancel-producing transitions
            //   (`BoundaryCompleteCancelled`, `BoundaryContinueToCancelled`,
            //   `PrimitiveAppliedImmediateCancelled`, `CancellationObserved`,
            //   `ForceCancelNoRun`). Only `StartConversationRun*` /
            //   `StartImmediate*` clear the cause at turn start, and the
            //   skipped-turn-start classes documented on
            //   [`completed_terminal_witness_before_failure_realization`] route
            //   through `PrepareIdle` / `PrepareAttached` /
            //   `DrainQueuedRunRetired`, which clear `turn_terminal_run_id` and
            //   leave the cause standing.
            // - A failed run inheriting an earlier run's cancelled outcome. The
            //   generated `RunFailed` update replaces `terminal_outcome` only
            //   when it is unset (`None`, or the `None` variant), so a stale
            //   `Cancelled` survives while the independent cause branch fills
            //   `terminal_cause_kind` with this run's own specific failure
            //   cause. That state lands here too, carrying a cause the machine
            //   itself wrote one transition earlier.
            //
            // THE MACHINE DOES NOT CONSIDER EITHER STATE IMPOSSIBLE.
            // `ResolveRuntimeCompletionResultCancelled` guards on
            // `terminal_outcome == Cancelled` and consults no cause at all, so
            // it accepts exactly the states this arm used to refuse and
            // resolves them as `RuntimeCompletionResultClass::Cancelled`. The
            // shell was refusing a state its own authority classifies.
            //
            // `Ok(None)` is not a new answer: it is what every cancelled run
            // already resolves to, so this only stops the stale-cause case
            // from diverging from the ordinary one. No new metadata shape,
            // staged candidate or payload digest is introduced by it.
            //
            // DO NOT DERIVE A CAUSE FROM `last_runtime_apply_failure_cause`
            // HERE the way the `Completed` arm does. That field is run-scoped
            // only where `RunFailed` assigned it. `RunCancelled` drops it,
            // but the other transitions that leave a `Cancelled` outcome do
            // not write it, so on a cancelled run it can be exactly as stale
            // as `terminal_cause_kind`.
            Ok(None)
        }
        crate::meerkat_machine::dsl::TurnTerminalOutcome::Failed
        | crate::meerkat_machine::dsl::TurnTerminalOutcome::BudgetExhausted
        | crate::meerkat_machine::dsl::TurnTerminalOutcome::TimeBudgetExceeded
        | crate::meerkat_machine::dsl::TurnTerminalOutcome::StructuredOutputValidationFailed => {
            // THIS ARM KEEPS READING `terminal_cause_kind`, ON PURPOSE. It is
            // not left this way for symmetry with the arms above; on a failed
            // outcome this field is the machine's own classifier, and the two
            // properties that made it the wrong field on `Completed` and
            // `Cancelled` do not hold here.
            //
            // IT IS WHAT THE MACHINE CLASSIFIES BY.
            // [`machine_failed_completion_finalization`] answers `Succeeded`
            // for every outcome in this arm, so the generated transitions that
            // can accept the state are
            // `ResolveRuntimeCompletionResult{RuntimeApplyFailed,MachineFailed}`,
            // and they select between the `RuntimeApplyFailed` and `Abandoned`
            // cleanup outcomes on `self.terminal_cause_kind` alone
            // (`machine_runtime_apply_failed` /
            // `machine_not_runtime_apply_failed`). Deriving some other cause
            // here would hand the caller typed metadata that contradicts the
            // cleanup outcome the machine emits for the very same state, which
            // is classifying in the shell.
            //
            // NOTHING DECLARES THIS PAIR INCOHERENT. That is the difference
            // from `Completed`, and it is the whole of the difference. There
            // the machine states outright that a cause next to a completed
            // outcome is not part of a coherent terminal
            // (`completed_terminal_is_coherent` requires `terminal_cause_kind
            // == None`), which is what proved the field wrong on that arm. A
            // cause next to a failure outcome is the normal shape, and the
            // transition that will actually fire here places no constraint
            // between the two at all.
            //
            // THE TWO `Err` RETURNS BELOW ARE NOT THE CARRIER-WEDGE DEFECT.
            // Every caller that can reach this arm runs after `RunFailed` (the
            // caller table is on the `Completed` arm below), and `RunFailed`
            // leaves `terminal_cause_kind` `Some` and specific: it preserves an
            // existing specific cause, and otherwise fills from a table whose
            // every branch is a specific cause. In the states where these would
            // fire the machine refuses too, since both applicable transitions
            // guard `machine_failure_cause_known` (`terminal_cause_kind != None
            // && != Unknown`), so the caller is answered `AuthorityUnavailable`
            // either way. These report machine authority rather than inventing
            // a refusal of a state the machine accepts.
            //
            // WHAT REMAINS, STATED RATHER THAN WAVED AWAY. Two shapes survive
            // on the skipped-turn-start classes. An earlier run's whole
            // terminal can be reported for this run, because `RunFailed`
            // preserves both facts when both are already set. And the pair can
            // be mixed: `AcknowledgeTerminal` clears `terminal_cause_kind`
            // while setting `terminal_outcome` from its input, so a later
            // `RunFailed` can fill this run's cause next to that inherited
            // outcome, which the `ServiceTurnCommitted*` guard
            // `failed_terminal_outcome_matches_cause` would reject at the
            // commit boundary even though nothing rejects it here.
            //
            // Neither is fixable by reading a different field in this shell
            // function. In both shapes the machine's own result class is
            // selected from the same `terminal_cause_kind` this arm reads, so
            // a shell that answered differently would only disagree with the
            // authority; the fix is to stop the terminal from outliving its run
            // at turn start, which is schema work on the generated update
            // blocks.
            let cause_kind = auth.state().terminal_cause_kind.ok_or_else(|| {
                crate::RuntimeDriverError::Internal(
                    "missing generated terminal_cause_kind for failed runtime completion"
                        .to_string(),
                )
            })?;
            if cause_kind == crate::meerkat_machine::dsl::TurnTerminalCauseKind::Unknown {
                return Err(crate::RuntimeDriverError::Internal(
                    "unknown generated terminal_cause_kind for failed runtime completion"
                        .to_string(),
                ));
            }
            let mut metadata = meerkat_core::TurnErrorMetadata::terminal(
                meerkat_core::TurnTerminalCauseKind::from(cause_kind),
                meerkat_core::TurnTerminalOutcome::from(outcome),
                detail,
            );
            metadata.reason = reason;
            Ok(Some(metadata))
        }
        crate::meerkat_machine::dsl::TurnTerminalOutcome::Completed => {
            // A runtime-failed run may legitimately still hold a `Completed`
            // machine terminal. The turn reached `BoundaryCompleteCompleted`
            // and only the run-boundary persistence after it failed, and the
            // generated `RunFailed` transition deliberately preserves a
            // pre-existing terminal outcome instead of overwriting it. Every
            // guard that would forbid the (Failed, Completed) pair is keyed on
            // `machine_terminal_failure_observed`, which the runtime-loop
            // failure path always passes as `false`.
            //
            // Refusing this pair corrupted the recovery carrier, which ended
            // the loop task for the remaining life of the process and left the
            // session unable to run another turn (field regression, production
            // deployment, 0.8.23). Resolve the typed terminal instead of refusing
            // it.
            //
            // DERIVE THE CAUSE, DO NOT ASSERT IT, AND DO NOT READ
            // `terminal_cause_kind` HERE. `terminal_cause_kind` is the wrong
            // field on this arm, and reading it would report a dead cause as
            // this run's:
            //
            // - No generated transition ever sets a specific cause together
            //   with a `Completed` outcome. `BoundaryCompleteCompleted`,
            //   `PrimitiveAppliedImmediateCompleted`, `ExtractionValidationPassed`
            //   and `RunCompleted` all set `terminal_outcome = Completed` while
            //   leaving `terminal_cause_kind` exactly as they found it.
            // - `Prepare*` / `DrainQueuedRunRetired` - the skipped-turn-start
            //   classes documented on
            //   [`completed_terminal_witness_before_failure_realization`] -
            //   clear only `turn_terminal_run_id`, so an earlier run's cause
            //   survives into this one.
            // - The generated `RunFailed` update fills `terminal_cause_kind`
            //   only when it is `None`/`Unknown`, and otherwise preserves it.
            //
            // The machine states the same thing directly in its own coherence
            // rule: the `ServiceTurnCommitted*` guard `completed_terminal_is_coherent`
            // requires a `Completed` terminal to carry `terminal_cause_kind ==
            // None`. A cause sitting next to a `Completed` outcome is therefore
            // not part of a coherent terminal at all, and reporting it would
            // hand the host a confident wrong cause - the same defect class in
            // the opposite direction.
            //
            // `last_runtime_apply_failure_cause` is the run-scoped fact.
            // `RunFailed` assigns it unconditionally from this run's
            // `runtime_apply_failure_cause`, so it is this run's ON THIS ARM.
            //
            // THE REASON IS THE ARM, NOT THE FUNCTION, AND THE DIFFERENCE
            // MATTERS. `RunFailed` is the only terminal-realizing transition
            // that preserves a pre-existing outcome, so it is the only one that
            // can leave a `Completed` outcome standing on a failed runtime
            // completion; every other route overwrites the outcome and lands on
            // a different arm. Do not restate this as a property of the
            // function: callers of this function do NOT all run after
            // `RunFailed`. The caller table:
            //
            // - [`realize_runtime_loop_terminal_owned`] calls it after a
            //   successful realization of either `OwnedRuntimeLoopTerminalization`
            //   variant. `Failed` fires `RunFailed`. `Cancelled` fires
            //   `RunCancelled`, which drops
            //   `last_runtime_apply_failure_cause` (a cancelled run has none)
            //   and sets `terminal_outcome = Cancelled` unconditionally, so
            //   that branch lands on the `Cancelled` arm above and never
            //   here. That arm reads neither field.
            // - [`resolve_process_local_failed_run_waiters`] and
            //   [`resolve_machine_terminal_completion_waiters_under_authority`]
            //   are reached only from failed-run resolution sites that are
            //   themselves past `RunFailed`: the three
            //   [`resolve_machine_terminal_completion_waiters`] call sites in
            //   `process_queue` (primitive rejection, turn-state preparation
            //   failure, and the non-cancelled branch of the apply failure),
            //   and the teardown recovery site, whose `failed_execution_attempt`
            //   gate requires a `completion_error_metadata` that only a failed
            //   realization ever stages.
            //
            // Its presence is also exactly the predicate `RunFailed`'s own cause
            // table uses to select `RuntimeApplyFailure`, so mirroring it is
            // reading machine authority rather than classifying in the shell.
            //
            // On that branch the metadata is byte-identical to the candidate
            // the failed-run realization staged on the input terminal-completion
            // batch - `TurnErrorMetadata::terminal(RuntimeApplyFailure, Failed,
            // detail)` is the definition of `runtime_apply_failure(detail)`
            // over the same apply-failure message, with the cause's typed
            // reason on both - so the completion authority accepts the payload
            // digest rather than answering `AuthorityUnavailable`.
            //
            // Absent that fact the machine holds no cause this run can claim.
            // `Unknown` is the vocabulary's own "not classified", and the
            // operator-facing `detail` still travels; a narrower true statement
            // beats a confident wrong one. Neither delivery path turns it into
            // durable truth, and they do not behave the same way, so do not
            // read one guarantee onto the other. The durable batch fails
            // closed: a payload that is not the staged `runtime_apply_failure`
            // candidate is rejected by the digest check in
            // `authorize_runtime_terminal_bundle` before any receipt is
            // written, and a non-specific cause would also be refused by
            // `InteractionTerminalCandidate::runtime_completion_terminal_recovery`
            // on recovery. The process-local path in
            // `resolve_process_local_failed_run_waiters` has no digest check
            // and does deliver the unclassified-but-true cause to its waiters -
            // it persists nothing either way.
            //
            // The outcome stays `Failed`. It describes the runtime completion
            // being delivered, not the turn terminal the machine holds: this
            // path resolves `AbandonedWithError`, and durable machine-terminal
            // recovery rejects any non-failure outcome outright.
            let cause_kind = match auth.state().last_runtime_apply_failure_cause {
                Some(_) => meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure,
                None => meerkat_core::TurnTerminalCauseKind::Unknown,
            };
            let mut metadata = meerkat_core::TurnErrorMetadata::terminal(
                cause_kind,
                meerkat_core::TurnTerminalOutcome::Failed,
                detail,
            );
            metadata.reason = reason;
            Ok(Some(metadata))
        }
        crate::meerkat_machine::dsl::TurnTerminalOutcome::None => {
            // Unlike `Completed`, `None` is not preserved: the generated
            // `RunFailed` update replaces a `None` outcome with a real failure
            // outcome. Observing it here therefore means no failed-run terminal
            // was realized at all, so keep failing closed rather than minting a
            // terminal the machine does not hold.
            Err(crate::RuntimeDriverError::Internal(format!(
                "generated terminal outcome {outcome:?} cannot resolve failed runtime completion"
            )))
        }
    }
}

/// The generated finalization observation a failed runtime completion must be
/// resolved under.
///
/// The ordinary failed run carries a failed machine terminal, and `Succeeded`
/// selects the generated `RuntimeApplyFailed` / `MachineFailed` result classes
/// for it. A run that already reached its completed terminal carries
/// `Completed` instead, and every `Succeeded` + `MachineTerminal` transition
/// guards on a failed terminal outcome, so `Succeeded` matches nothing there
/// and the caller would be answered `AuthorityUnavailable` rather than a typed
/// terminal. `Failed` is both the matching and the honest observation for that
/// run: the turn produced its result and the runtime finalization after it is
/// exactly what failed. It selects the generated
/// `FinalizationFailureWithoutResult` transition, whose result class is
/// `AbandonedWithError` with a `RuntimeApplyFailed` cleanup outcome.
///
/// DELIBERATELY NOT THE SAME PREDICATE AS
/// [`completed_terminal_witness_before_failure_realization`]. That one adds the
/// exact-run witness (`turn_terminal_run_id`); this one reads the bare
/// `terminal_outcome`. They look interchangeable and are not, so do not unify
/// them - they answer different questions:
///
/// - Here: "which generated transition will accept the authority state as it
///   stands right now". `ResolveRuntimeCompletionResult{RuntimeApplyFailed,
///   MachineFailed}` both guard `finalization == Succeeded` together with a
///   `machine_failed` guard over `terminal_outcome`, so a `Completed` outcome
///   guard-rejects `Succeeded` no matter which run produced it. Provenance is
///   irrelevant because the guard cannot see provenance either.
/// - There: "did THIS run mutate and complete before it failed". Provenance is
///   the whole question, because the answer decides whether to retire a live
///   session.
///
/// The disagreement is observable, not theoretical. Two turn-start classes skip
/// the turn-start transition and so never reset `terminal_outcome`: an
/// appends-empty staged primitive (the transient-turn-context / live-steer
/// class, where `primitive_turn_start_input` yields nothing) and the retired
/// drain (where the phase is `Retired` and the generated turn-start transitions
/// have no `Retired` variant). Both still route through `PrepareIdle` /
/// `PrepareAttached` / `DrainQueuedRunRetired`, which reset
/// `turn_terminal_run_id = None` but leave `terminal_outcome` untouched; only
/// the `StartConversationRun*` / `StartImmediate*` transitions reset both. On
/// those two classes a stale `Completed` from an earlier run is therefore
/// visible while the exact-run witness is correctly false - and each function
/// gives the right answer for its own question precisely because they differ.
fn machine_failed_completion_finalization(
    driver: &crate::meerkat_machine::driver::DriverEntry,
) -> crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation {
    // Deliberately keyed on the bare terminal outcome, not on the exact-run
    // witness below. This answers "which generated transition will accept this
    // state", which is a question about the state the authority is in right
    // now, and `Succeeded` is guard-rejected for a `Completed` outcome however
    // that outcome got there.
    if machine_terminal_outcome_is_completed(driver) {
        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed
    } else {
        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded
    }
}

fn machine_terminal_outcome_is_completed(
    driver: &crate::meerkat_machine::driver::DriverEntry,
) -> bool {
    let authority = driver.shared_dsl_authority();
    let auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    matches!(
        auth.state().terminal_outcome,
        Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Completed)
    )
}

/// Whether the machine recorded a completed turn terminal for THIS run before
/// its runtime-level completion failed, captured while the pre-realization
/// driver guard is still held and releasing that guard by consuming it.
///
/// WHAT THIS READS. `BoundaryCompleteCompleted` is applied only after the model
/// call, the tool calls, the boundary effects and every terminal hook have run,
/// and after `AgentEvent::TurnCompleted` has already been published to the host.
/// A failure observed after that fact is a post-mutation failure: the turn's
/// effects happened, the host was told the turn succeeded, and nothing marks the
/// contributing inputs as applied. Returning such a contributor to its work lane
/// re-appends its content and re-runs the whole turn, with tools free to fire a
/// second time.
///
/// WHY THE EXACT-RUN WITNESS IS REQUIRED, NOT DECORATIVE. The turn-start signal
/// is deliberately skipped for an appends-empty staged primitive (the
/// transient-turn-context / live-steer class) and for the retired drain, and
/// those two classes still run `PrepareIdle` / `PrepareAttached` /
/// `DrainQueuedRunRetired`, which clear `turn_terminal_run_id` but leave
/// `terminal_outcome` describing whatever ran before this run. Reading the
/// outcome alone would classify a transient-context failure as post-mutation and
/// tear the session down for a run that never mutated anything.
///
/// That is exactly why this must not be unified with
/// [`machine_failed_completion_finalization`], which reads the bare outcome on
/// purpose. The two are meant to disagree on those skipped-turn-start classes: a
/// stale `Completed` still decides which generated transition can accept the
/// state (its question), and still does not mean this run mutated anything (the
/// question here). See that function's note for the full statement.
///
/// WHY IT MUST PRECEDE THE REALIZATION. The failed-run realization that follows
/// (`realize_runtime_loop_terminal_owned`) fires the generated `RunFailed`
/// update, which sets `turn_terminal_run_id = Some(run_id)` unconditionally
/// while deliberately preserving a pre-existing `Completed` outcome. The two
/// halves of the conjunction below are independent only before that update.
/// After it the run-id half is true by construction for the run being failed, so
/// the conjunction degenerates to "is the outcome `Completed`" - and on the
/// skipped-turn-start classes above that outcome can be a stale `Completed` left
/// by an earlier run.
///
/// WHAT BREAKS IF IT MOVES. Every failed run carrying a preserved or stale
/// `Completed` outcome would be classified post-mutation and torn down, so an
/// ordinary transient failure would retire a live session instead of retrying
/// it. The correctness of the whole arming rests on this ordering.
///
/// HOW THE ORDERING IS HELD: by ownership, not by convention. This function
/// consumes the driver guard, so the fact can only be captured while that guard
/// is alive. There is deliberately no borrowing form of this predicate for a
/// later statement to call: reading it again downstream requires acquiring a
/// fresh driver lock, which is a deliberate act rather than a moved line.
/// Relocating the capture past the realization does not silently work either -
/// the realization takes the same driver mutex itself, so it cannot run while
/// this guard is held.
fn completed_terminal_witness_before_failure_realization(
    driver_guard: crate::tokio::sync::MutexGuard<'_, crate::meerkat_machine::driver::DriverEntry>,
    cancelled: bool,
    run_id: &RunId,
) -> bool {
    // A cancellation is a caller-requested stop, not a post-mutation failure,
    // and it has its own terminalization below. The guard is consumed on this
    // path too, so the ownership argument above holds for both.
    if cancelled {
        return false;
    }
    let authority = driver_guard.shared_dsl_authority();
    let auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = auth.state();
    matches!(
        state.terminal_outcome,
        Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Completed)
    ) && state.turn_terminal_run_id.as_ref()
        == Some(&crate::meerkat_machine::dsl::RunId::from_domain(run_id))
}

fn primitive_admitted_content_shape(primitive: &RunPrimitive) -> TurnContentShape {
    match primitive {
        RunPrimitive::StagedInput(staged) if staged.appends.is_empty() => TurnContentShape::Empty,
        RunPrimitive::StagedInput(_) => TurnContentShape::Conversation,
        RunPrimitive::ImmediateAppend(_) => TurnContentShape::ImmediateAppend,
        _ => TurnContentShape::Conversation,
    }
}

/// Whether a staged primitive was admitted as a `ResumePending` continuation,
/// from the runtime-stamped execution kind it carries.
fn staged_primitive_resumes_pending(staged: &StagedRunInput) -> bool {
    staged
        .turn_metadata
        .as_ref()
        .and_then(|metadata| metadata.execution_kind)
        == Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending)
}

fn primitive_turn_start_input(
    run_id: &RunId,
    primitive: &RunPrimitive,
) -> Option<crate::meerkat_machine::dsl::MeerkatMachineInput> {
    match primitive {
        RunPrimitive::ImmediateAppend(_) => Some(
            crate::meerkat_machine::dsl::MeerkatMachineInput::StartImmediateAppend {
                run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
            },
        ),
        // An appends-empty staged primitive (the transient-turn-context /
        // live-steer class) applies no conversation content and starts no
        // turn of its own. A `ResumePending` continuation is also appends-empty
        // but runs a real turn from the session's pending boundary (for
        // example staged callback results), so it starts this exact run like
        // any other turn. Without that start the agent finds the previous
        // run's terminal turn state, starts a run under an identity of its
        // own, and the runtime's `RunCompleted` for this run no longer matches
        // the machine's `current_run_id` (#1772).
        RunPrimitive::StagedInput(staged)
            if staged.appends.is_empty() && !staged_primitive_resumes_pending(staged) =>
        {
            None
        }
        RunPrimitive::StagedInput(_) => {
            let admitted_content_shape = crate::meerkat_machine::dsl::ContentShape::from(
                primitive_admitted_content_shape(primitive),
            );
            Some(
                crate::meerkat_machine::dsl::MeerkatMachineInput::StartConversationRun {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                    primitive_kind:
                        crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn,
                    admitted_content_shape,
                    vision_enabled: false,
                    image_tool_results_enabled: false,
                    max_extraction_retries: 0,
                },
            )
        }
        _ => {
            let admitted_content_shape = crate::meerkat_machine::dsl::ContentShape::from(
                primitive_admitted_content_shape(primitive),
            );
            Some(
                crate::meerkat_machine::dsl::MeerkatMachineInput::StartConversationRun {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                    primitive_kind:
                        crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn,
                    admitted_content_shape,
                    vision_enabled: false,
                    image_tool_results_enabled: false,
                    max_extraction_retries: 0,
                },
            )
        }
    }
}

/// Signal the machine's turn start for this run, and report whether it was
/// actually signalled.
///
/// The two `NotSignalled` returns are deliberate skips, not failures, but they
/// leave `TurnPhase` describing whatever ran before this run. The caller must
/// therefore not read the shared phase as a fact about this run: see
/// [`crate::run_progress::TurnStartSignal`].
async fn prepare_turn_state_for_primitive(
    driver: &crate::meerkat_machine::SharedDriver,
    run_id: &RunId,
    primitive: &RunPrimitive,
) -> Result<crate::run_progress::TurnStartSignal, crate::RuntimeDriverError> {
    if let Some(reason) = primitive.peer_response_terminal_apply_intent_violation() {
        return Err(crate::RuntimeDriverError::Internal(reason.to_string()));
    }
    let Some(input) = primitive_turn_start_input(run_id, primitive) else {
        // An appends-empty staged primitive (the transient-turn-context /
        // live-steer class) has no turn-start transition to apply.
        return Ok(crate::run_progress::TurnStartSignal::NotSignalled);
    };
    let (authority, quiescence) = {
        let driver = driver.lock().await;
        (driver.shared_dsl_authority(), driver.quiescence_counter())
    };
    let mut auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Retired drain path: `machine_begin_run` treats Retired as
    // `is_retired_drain` and skips the `Prepare` DSL input, leaving
    // phase at Retired. The turn-start transitions
    // (`StartConversationRun{Initializing,Attached}` /
    // `StartImmediate{Append,Context}{Initializing,Attached}`) only
    // guard on Initializing/Attached — no Retired variant. Skip the
    // signal during drain; shell-side `set_control_projection` has
    // already advanced control so `executor.apply` proceeds next.
    if auth.state().lifecycle_phase == crate::meerkat_machine::dsl::MeerkatPhase::Retired {
        return Ok(crate::run_progress::TurnStartSignal::NotSignalled);
    }
    crate::session_quiescence::doors::counted_apply(&mut auth, &quiescence, input)
        .map(|_| crate::run_progress::TurnStartSignal::Signalled)
        .map_err(|err| {
            crate::RuntimeDriverError::Internal(format!(
                "failed to start runtime turn state for run {run_id}: {err}"
            ))
        })
}

/// Decide what becomes of a failed run's staged contributors, from the typed
/// apply failure alone.
///
/// Exactly one failure class refuses the release here: a run whose consumer
/// never began executing. There the loop dropped an `apply` whose in-flight
/// fate it cannot observe, so returning a contributor to its work lane could
/// have the instruction carried out twice. Every other failure - including
/// every other teardown reason - is an answer the executor gave, with nothing
/// in flight, so a replay repeats nothing of the failed apply itself. What
/// the run committed before it failed is judged after this, by the loop: a
/// run whose provisional tail holds committed work is settled in the process
/// and not replayed (`failed_run_tail_holds_committed_work`).
///
/// A request the executor refused with nothing applied is not decided here:
/// the loop hands it over as replayable like every answered failure, and the
/// failed-run realization ends its contributors when the cause the machine
/// recorded with `RunFailed` is `RequestRefused`.
///
/// `CoreExecutorTeardownReason` is `#[non_exhaustive]`, so this stays a
/// `matches!` on the one reason rather than a `match` that would silently
/// re-classify a reason added later.
fn failed_run_contributor_disposition(
    error: &CoreExecutorError,
) -> crate::meerkat_machine::FailedRunContributorDisposition {
    if matches!(
        error,
        CoreExecutorError::TeardownRequired {
            reason: meerkat_core::lifecycle::core_executor::
                CoreExecutorTeardownReason::ExecutorNotProgressing,
            ..
        }
    ) {
        crate::meerkat_machine::FailedRunContributorDisposition::Terminalized
    } else {
        crate::meerkat_machine::FailedRunContributorDisposition::Replayed
    }
}

/// Whether the executor's failure is a teardown with the reason that the
/// session is unavailable: the one teardown answer after which a resumed run
/// is kept for the next start (see the failed apply's branch in the loop).
///
/// The reason has two sources. An executor that holds no live session for
/// the dispatch gives it before anything of the run runs in this
/// registration. Core's conversion of a session error gives it too, for an
/// agent error raised in the middle of a run
/// (`AgentError::StickyModelFallbackAuthorityUnknown`: a model fallback made
/// sticky whose durable commit's authority is unknown): part of the run then
/// ran here. Either way the run is kept as a crash at that point would leave
/// it: the rounds the store holds stand, and a later registration that holds
/// the session resumes the run from them.
///
/// `CoreExecutorTeardownReason` is `#[non_exhaustive]`, so this stays a
/// `matches!` on the one reason: an archived session never runs again, and a
/// reason added later keeps today's end until it is judged.
fn session_unavailable_teardown(error: &CoreExecutorError) -> bool {
    matches!(
        error,
        CoreExecutorError::TeardownRequired {
            reason: meerkat_core::lifecycle::core_executor::
                CoreExecutorTeardownReason::SessionUnavailable,
            ..
        }
    )
}

impl RuntimeApplyRoute {
    /// A restart from inputs keeps its original execution kind. Its process
    /// evidence requires the same native dispatch and terminal handling as
    /// the provisional cursor of a run continuing from its tail.
    pub(crate) fn for_dispatch(primitive: &RunPrimitive, has_input_resume: bool) -> Self {
        if has_input_resume || primitive_dispatched_as_resumed_run(primitive) {
            Self::NativeResume
        } else {
            Self::LiveEligible
        }
    }
}

/// Whether the loop dispatches `primitive` as a resumed run: it carries the
/// `ResumeRun` kind [`resumed_run_primitive`] stamps on a run that continues
/// from its provisional tail. A call of such a run's committed rounds may
/// already have run. So where the session keeps serving after a failure of
/// the run and the loop would hand that failure to the failed-run
/// realization as replayable, the loop settles the run in the process
/// instead. The realization ends the run's inputs with the run, in the
/// commit of the run's terminal
/// (`FailedRunContributorDisposition::EndedWithResumedRun`), so none of them
/// is queued for another attempt; [`close_failed_resumed_run_tail`] then
/// closes the run's tail as an interrupted run, with everything the run
/// committed kept; and the loop goes on with the work queued beside the
/// run. That covers a failure for which an ordinary run's inputs are queued
/// again, and a request refused with nothing applied, for which that
/// realization ends an ordinary run's inputs.
///
/// Not covered, each on its own route: an executor that answers `Stopped`
/// (the session service answers so for a re-based run whose failure requires
/// a reload or whose re-base the store could not settle), which stops the
/// executor; a cancellation and a
/// suspension; a failure that requires the runtime's teardown, a lost store
/// fence included, whose failed-run realization still hands the run's
/// inputs back before the teardown ends them or the store keeps them as
/// last committed (but a teardown answered because the session is
/// unavailable keeps the run for the next start, realizing nothing of it);
/// and a registration that must reload. A run without a
/// tail keeps its batch's own kind and is not such a dispatch.
fn primitive_dispatched_as_resumed_run(primitive: &RunPrimitive) -> bool {
    primitive
        .turn_metadata()
        .and_then(|metadata| metadata.execution_kind)
        == Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun)
}

/// Whether the provisional tail the store holds for `run_id` holds committed
/// work of that run
/// ([`crate::meerkat_machine::MeerkatMachine::run_tail_holds_committed_work`],
/// the one answer to that question, read under this loop's driver lock).
///
/// The loop asks it of an ordinary run whose failed apply it would hand to
/// the failed-run realization as replayable. Such a run takes the
/// settlement a failed resumed run takes
/// ([`primitive_dispatched_as_resumed_run`]), for the same reason: a call
/// of its committed rounds may already have run, and a replay would ask the
/// model afresh from the committed body, without those rounds. Its inputs
/// end with it in the commit of its terminal, its tail is closed as an
/// interrupted run with everything it committed kept, and the loop goes on
/// with the work queued beside it. The session layer asks the same question
/// before it would discard such a tail, and keeps it.
///
/// A run of which nothing is committed (a failure at its first model call
/// leaves no tail, and a tail that holds no call is discarded by the session
/// layer before the loop asks) is replayed as before.
async fn failed_run_tail_holds_committed_work(
    driver: &crate::meerkat_machine::SharedDriver,
    session_id: &meerkat_core::types::SessionId,
    run_id: &RunId,
) -> Result<bool, crate::store::RuntimeStoreError> {
    driver
        .lock()
        .await
        .run_tail_holds_committed_work(session_id, run_id)
        .await
}

/// Mark the registration this loop serves for a reload, through its own
/// driver's durability health. That health belongs to the registration that
/// holds this driver, so the mark reaches exactly that registration and
/// never a successor registered under the same session id. The caller
/// still holds the loop's authority when it calls this.
fn mark_own_registration_for_reload(
    driver: &crate::meerkat_machine::driver::DriverEntry,
    operation: &'static str,
    reason: String,
) {
    match driver.durability_health_handle() {
        Some(health) => {
            health.mark_reload_required(operation, reason);
        }
        None => tracing::warn!(
            operation,
            %reason,
            "no persistent runtime registration to mark for a reload"
        ),
    }
}

/// Close the provisional tail of `run_id`, a run whose failure the loop has
/// just committed with the run's inputs ended (a resumed run,
/// [`primitive_dispatched_as_resumed_run`], or an ordinary run whose tail
/// holds committed work, [`failed_run_tail_holds_committed_work`]), as an
/// interrupted run: every
/// row the run committed is kept, the calls of a staged response are
/// answered as outcome-unknown, and the interrupted notice is appended, as
/// a registration's recovery closes such a tail. A crash between that
/// commit and this close leaves the same state for the next registration's
/// recovery, which closes the tail once.
///
/// `ended_inputs` are the inputs that ended with a run this loop ran (its
/// batch, and the steers applied to its image that the join resolution put
/// back in their lane), and `None` for a resumed run whose turn state failed
/// before the executor was called. A run's exit writes its closing save
/// without a run cursor, so its tail may no longer name its inputs; the
/// recovery is told them, and an input queued beside the run then stays
/// queued instead of holding the tail. A tail that still carries an agreeing
/// cursor is judged by that cursor.
///
/// Returns whether the loop must exit for a reload. It must when a tail is
/// left standing: the recovery holds it (as beside an input that names
/// another run), refuses it or fails, or another run's tail stands. That
/// tail would refuse the next run's first round commit, and it is the next
/// registration's to judge. It must too when the terminals the close wrote
/// cannot be adopted: an input the tail's cursor lists that this driver
/// still holds queued could otherwise run again. Either way the
/// registration is marked for a reload before this returns, under
/// `reload_operation`, through this loop's own driver and under the
/// authority the caller still holds, so this runtime serves and writes
/// nothing more, and the session's queued work stays as the store holds it
/// for the next start.
async fn close_failed_resumed_run_tail(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    authority_binding: &RuntimeLoopAuthorityBinding,
    run_id: &RunId,
    ended_inputs: Option<&[InputId]>,
    reload_operation: &'static str,
) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    authority_binding
        .run_before_failed_resumed_run_tail_close_test_hook()
        .await;
    let left = {
        let mut driver = driver.lock().await;
        let left_standing = match ended_inputs {
            Some(ended_inputs) => {
                driver
                    .repair_ended_run_tail(&authority_binding.session_id, run_id, ended_inputs)
                    .await
            }
            None => {
                driver
                    .repair_settled_run_tail(&authority_binding.session_id, run_id)
                    .await
            }
        };
        if left_standing {
            Some(format!(
                "failed run {run_id}'s provisional tail still stands"
            ))
        } else {
            // A committed close consumed the inputs the tail's cursor
            // lists. One this driver still holds queued (a steer a round
            // commit of the run took into the tail) is adopted with that
            // terminal, so the loop never runs its content again.
            driver
                .adopt_settled_cancelled_run_inputs(run_id, completions)
                .await
                .err()
                .map(|error| {
                    format!(
                        "the terminals the close of failed run {run_id}'s tail wrote were not \
                         adopted: {error}"
                    )
                })
        }
    };
    let Some(reason) = left else {
        return false;
    };
    tracing::error!(
        session_id = %authority_binding.session_id,
        %run_id,
        %reason,
        "a failed run was not closed in the process; the session reloads before it serves again"
    );
    mark_own_registration_for_reload(&*driver.lock().await, reload_operation, reason);
    true
}

/// Answer the waiters of `input_ids` with the failure of `run_id` through
/// the machine's process-local completion authority, which writes nothing:
/// for a run whose terminal is committed while its session must reload.
async fn answer_failed_run_waiters_process_locally(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    input_ids: &[InputId],
    run_id: &RunId,
    detail: RunFailureCompletionDetail,
) {
    let Some(completions) = completions else {
        return;
    };
    let driver_guard = driver.lock().await;
    let mut registry = completions.lock().await;
    if let Err(wait_error) = resolve_process_local_failed_run_waiters(
        &driver_guard,
        &mut registry,
        input_ids.to_vec(),
        run_id,
        detail,
    ) {
        fail_completion_waiters(&mut registry, input_ids, wait_error.to_string());
    }
}

#[cfg(test)]
pub(crate) fn try_inputs_to_primitive_with_boundary(
    inputs: &[(InputId, Input)],
    boundary: RunApplyBoundary,
    semantics: &[crate::ingress_types::RuntimeInputSemantics],
) -> Result<RunPrimitive, meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    let projections = inputs
        .iter()
        .map(|(_, input)| runtime_input_projection_for_machine_batch(input))
        .collect::<Vec<_>>();
    try_projected_inputs_to_primitive_with_boundary(inputs, &projections, boundary, semantics)
}

pub(crate) fn try_projected_inputs_to_primitive_with_boundary(
    inputs: &[(InputId, Input)],
    projections: &[crate::ingress_types::RuntimeInputProjection],
    boundary: RunApplyBoundary,
    semantics: &[crate::ingress_types::RuntimeInputSemantics],
) -> Result<RunPrimitive, meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    // Injected-context appends chain BEFORE the input's own append: the
    // delivery invariant is that host-attached injected context lands in the
    // transcript immediately before the turn's user/peer message, in order.
    let appends = inputs
        .iter()
        .zip(projections)
        .zip(semantics.iter().copied())
        .flat_map(|(((input_id, input), projection), semantics)| {
            // Admission withheld this starter continuation's turn (its chain
            // bound): it runs as an ordinary resume, which is appends-empty,
            // so the record it carries for a turn of its own stays out. The
            // job's notice still reaches the agent at its next model call.
            let withheld_starter_turn = input.is_starter_job_end()
                && semantics.execution_kind
                    == meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending;
            let appends = if withheld_starter_turn {
                Vec::new()
            } else {
                crate::input::projection_conversation_appends(projection, semantics)
            };
            appends
                .into_iter()
                .enumerate()
                .map(move |(append_ordinal, mut append)| {
                    // Assign before flattening loses the per-input boundary.
                    // Count all roles, and replace any caller-carried seed.
                    append.runtime_source = (append.role
                        == meerkat_core::lifecycle::ConversationAppendRole::SystemNotice)
                        .then(
                            || meerkat_core::lifecycle::run_primitive::RuntimeAppendSource {
                                input_id: input_id.clone(),
                                append_ordinal: append_ordinal as u64,
                            },
                        );
                    append
                })
        })
        .collect::<Vec<_>>();
    let contributing_input_ids = inputs
        .iter()
        .map(|(input_id, _)| input_id.clone())
        .collect::<Vec<_>>();
    // Merge turn metadata from ALL inputs in the batch, not just the first.
    // Scalar conflicts are typed errors; collection fields accumulate.
    let turn_metadata = merge_batch_turn_metadata(inputs, semantics)?;

    Ok(RunPrimitive::StagedInput(StagedRunInput {
        boundary,
        appends,
        contributing_input_ids,
        turn_metadata,
    }))
}

#[cfg(test)]
pub(crate) fn inputs_to_primitive_with_boundary(
    inputs: &[(InputId, Input)],
    boundary: RunApplyBoundary,
) -> Result<RunPrimitive, meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    let semantics = fallback_batch_semantics(inputs);
    try_inputs_to_primitive_with_boundary(inputs, boundary, &semantics)
}

#[cfg(test)]
pub(crate) fn inputs_to_primitive(
    inputs: &[(InputId, Input)],
) -> Result<RunPrimitive, meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    let boundary = inputs
        .first()
        .map(|(_, input)| fallback_unadmitted_semantics(input).boundary)
        .unwrap_or(RunApplyBoundary::RunStart);
    inputs_to_primitive_with_boundary(inputs, boundary)
}

#[cfg(test)]
fn fallback_unadmitted_semantics(input: &Input) -> crate::ingress_types::RuntimeInputSemantics {
    crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(input, true)
        .expect("generated admission semantics")
}

#[cfg(test)]
fn fallback_batch_semantics(
    inputs: &[(InputId, Input)],
) -> Vec<crate::ingress_types::RuntimeInputSemantics> {
    inputs
        .iter()
        .map(|(_, input)| fallback_unadmitted_semantics(input))
        .collect()
}

/// Convert an `Input` + its ID to a `RunPrimitive` for `CoreExecutor::apply()`.
#[cfg(test)]
pub(crate) fn input_to_primitive(
    input: &Input,
    input_id: InputId,
) -> Result<RunPrimitive, meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    inputs_to_primitive(&[(input_id, input.clone())])
}

#[cfg(test)]
pub(crate) fn admitted_input_to_primitive(
    input: &Input,
    input_id: InputId,
    projection: crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> Result<RunPrimitive, meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict> {
    try_projected_inputs_to_primitive_with_boundary(
        &[(input_id, input.clone())],
        &[projection],
        semantics.boundary,
        &[semantics],
    )
}

/// The session's operation registry and its cursor projection, as the loop
/// was started with them: the registry whose machine holds which run's
/// requests carry job ends no completed run has taken.
#[derive(Clone)]
struct RuntimeLoopCompletionCarry {
    registry: std::sync::Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    epoch_cursor_state: Option<std::sync::Arc<meerkat_core::EpochCursorState>>,
}

impl RuntimeLoopCompletionCarry {
    /// The run `run_id` committed as completed: the registry's machine takes
    /// the job ends that run carried (`CommitAgentCarriedCompletions`). Only
    /// the completed-run commit calls this. A failed, a cancelled and a
    /// rolled-back run call nothing, so the ends their requests held are
    /// told to the next run. A refusal here takes nothing either: the ends
    /// are then told again, never lost. The ends that took are recorded at
    /// the registry's ledger of job end delivery, when one is installed, so
    /// a registration of the session built later tells them to no run.
    async fn take_for_completed_run(&self, run_id: &RunId) {
        if let Err(error) = meerkat_core::ops_lifecycle::take_carried_completions(
            self.registry.as_ref(),
            run_id,
            self.epoch_cursor_state.as_deref(),
        )
        .await
        {
            tracing::warn!(
                %run_id,
                %error,
                "the job ends a completed run carried were not taken; the next run is told them again"
            );
        }
    }
}

#[derive(Clone)]
struct RuntimeLoopAuthorityBinding {
    machine: std::sync::Weak<crate::meerkat_machine::MeerkatMachine>,
    session_id: meerkat_core::types::SessionId,
    /// The session's commit outcome deadline, read when the loop started.
    commit_deadline: Option<RuntimeLoopCommitDeadline>,
    /// What a completed run's commit takes its carried job ends through;
    /// none for a loop started without an operation registry.
    completion_carry: Option<RuntimeLoopCompletionCarry>,
    #[cfg(test)]
    detached_test_gate: Option<std::sync::Arc<crate::tokio::sync::Mutex<()>>>,
}

/// Signals [`crate::meerkat_machine::MeerkatMachine::wait_run_settled`]
/// waiters when dropped: the loop scope it spans may have recorded a run's
/// end, so waiters re-check machine truth.
struct RunSettlementPublication {
    machine: std::sync::Weak<crate::meerkat_machine::MeerkatMachine>,
}

impl Drop for RunSettlementPublication {
    fn drop(&mut self) {
        if let Some(machine) = self.machine.upgrade() {
            machine.publish_run_settlement();
        }
    }
}

impl RuntimeLoopAuthorityBinding {
    /// Start the boundary work of a durable steer that waits beside the run
    /// `run_id` this loop has just resumed. `queue_authority` is the loop's
    /// queue authority, which is the session mutation gate.
    async fn start_waiting_steer_boundary_work(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
        run_id: &RunId,
        queue_authority: &crate::tokio::sync::OwnedMutexGuard<()>,
    ) {
        #[cfg(test)]
        if self.detached_test_gate.is_some() {
            return;
        }
        if let Some(machine) = self.machine.upgrade() {
            machine
                .start_waiting_steer_boundary_work(
                    &self.session_id,
                    driver,
                    run_id,
                    queue_authority,
                )
                .await;
        }
    }

    /// Require a cold reload of this loop's session runtime: nothing the live
    /// runtime realizes is committed until registration reloads it from
    /// durable state.
    async fn require_session_durability_reload(&self, operation: &'static str, reason: String) {
        let Some(machine) = self.machine.upgrade() else {
            return;
        };
        if !machine
            .require_session_durability_reload(&self.session_id, operation, reason)
            .await
        {
            tracing::warn!(
                session_id = %self.session_id,
                operation,
                "no persistent runtime registration to degrade"
            );
        }
    }

    /// The self-fence of the session's store, when its writes hold a host
    /// store fence.
    fn store_self_fence(&self) -> Option<std::sync::Arc<dyn meerkat_core::host_store::SelfFence>> {
        self.machine
            .upgrade()
            .and_then(|machine| machine.store_self_fence())
    }

    /// Whether another writer is proven to hold the session store's fence:
    /// this process's writer never resumes, and the store refuses its writes.
    fn store_fence_lost(&self) -> bool {
        self.store_self_fence().is_some_and(|fence| fence.lost())
    }

    /// Whether the session's store refuses every later call that needs the
    /// session's runtime until its realm is reopened (a batch of it left
    /// unsettled poisoned its scope, or the realm lost its fence): nothing
    /// this process writes for the session lands, and the store keeps its
    /// inputs as it last committed them.
    fn store_refuses_session_until_reopen(&self) -> bool {
        self.machine
            .upgrade()
            .is_some_and(|machine| machine.store_refuses_session_until_reopen(&self.session_id))
    }

    /// Whether the session store's fence reads closed with no other writer
    /// proven (a store fence gap, or the start of one): its writes wait for
    /// the writer's re-acquire.
    fn store_fence_gap(&self) -> bool {
        self.store_self_fence()
            .is_some_and(|fence| !fence.lost() && !fence.window().is_open())
    }

    /// Whether the session's store holds a provisional tail of `run_id` (a
    /// round commit of the run), as
    /// [`crate::meerkat_machine::MeerkatMachine::run_holds_provisional_tail`]
    /// reads it; held when the machine is gone.
    async fn run_holds_provisional_tail(&self, run_id: &RunId) -> bool {
        match self.machine.upgrade() {
            Some(machine) => {
                machine
                    .run_holds_provisional_tail(&self.session_id, run_id)
                    .await
            }
            None => true,
        }
    }

    /// A run restarting from inputs can carry process evidence even when
    /// it has no cursor. The executor's actual session service must see
    /// this same dispatch before we let it run.
    async fn input_resume_dispatch(
        &self,
        run_id: &RunId,
        executor: &dyn meerkat_core::lifecycle::CoreExecutor,
    ) -> Result<
        Option<std::sync::Arc<crate::meerkat_machine::InputResumeDispatch>>,
        crate::RuntimeDriverError,
    > {
        let machine = self.machine.upgrade().ok_or_else(|| {
            crate::RuntimeDriverError::Internal(
                "lost runtime while reading resumed process evidence".to_string(),
            )
        })?;
        let dispatch = machine
            .bind_input_resume_evidence(&self.session_id, run_id)
            .await?;
        if dispatch.is_some() {
            executor
                .require_input_resume(run_id)
                .await
                .map_err(|error| {
                    crate::RuntimeDriverError::Internal(format!(
                        "executor cannot account for interrupted processes of run {run_id}: {error}"
                    ))
                })?;
        }
        Ok(dispatch)
    }

    /// A guard that signals run-settlement waiters when the scope it spans
    /// ends, however it ends.
    fn run_settlement_publication(&self) -> RunSettlementPublication {
        RunSettlementPublication {
            machine: self.machine.clone(),
        }
    }

    /// An announcement of the runless input terminals a step of this loop
    /// commits, told through the machine's installed hint.
    fn runless_terminal_announcement(&self) -> crate::meerkat_machine::RunlessTerminalAnnouncement {
        self.machine
            .upgrade()
            .map(|machine| machine.runless_terminal_announcement())
            .unwrap_or_default()
    }

    fn new(
        machine: std::sync::Weak<crate::meerkat_machine::MeerkatMachine>,
        session_id: meerkat_core::types::SessionId,
    ) -> Self {
        Self {
            machine,
            session_id,
            commit_deadline: None,
            completion_carry: None,
            #[cfg(test)]
            detached_test_gate: None,
        }
    }

    fn with_commit_deadline(mut self, commit_deadline: Option<RuntimeLoopCommitDeadline>) -> Self {
        self.commit_deadline = commit_deadline;
        self
    }

    fn with_completion_carry(
        mut self,
        completion_carry: Option<RuntimeLoopCompletionCarry>,
    ) -> Self {
        self.completion_carry = completion_carry;
        self
    }

    fn completion_carry(&self) -> Option<RuntimeLoopCompletionCarry> {
        self.completion_carry.clone()
    }

    fn commit_deadline(&self) -> Option<&RuntimeLoopCommitDeadline> {
        self.commit_deadline.as_ref()
    }

    #[cfg(test)]
    fn detached_for_test() -> Self {
        Self {
            machine: std::sync::Weak::<crate::meerkat_machine::MeerkatMachine>::new(),
            session_id: meerkat_core::types::SessionId::new(),
            commit_deadline: None,
            completion_carry: None,
            detached_test_gate: Some(std::sync::Arc::new(crate::tokio::sync::Mutex::new(()))),
        }
    }

    async fn post_commit_hooks(&self) -> std::sync::Arc<meerkat_core::PostCommitHookDispatcher> {
        if let Some(machine) = self.machine.upgrade()
            && let Some(dispatcher) = machine
                .post_commit_hooks_for_session(&self.session_id)
                .await
        {
            return dispatcher;
        }
        std::sync::Arc::new(meerkat_core::PostCommitHookDispatcher::new(
            self.session_id.clone(),
        ))
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn run_before_terminal_commit_test_hook(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .run_runtime_loop_before_terminal_commit_test_hook(&self.session_id)
                .await;
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn run_before_failed_resumed_run_tail_close_test_hook(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .run_runtime_loop_before_failed_resumed_run_tail_close_test_hook(&self.session_id)
                .await;
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn run_before_boundary_acknowledgement_test_hook(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .run_runtime_loop_before_boundary_acknowledgement_test_hook(&self.session_id)
                .await;
        }
    }

    /// Tell the session's interrupted-run evidence store that `run_id`
    /// reached a durable terminal (committed, failed, cancelled or stopped),
    /// off the loop's critical path. Best effort: a marker left behind is
    /// moot at the next recovery.
    fn release_ended_run_tool_markers(&self, run_id: &RunId) {
        let Some(machine) = self.machine.upgrade() else {
            return;
        };
        let session_id = self.session_id.clone();
        let run_id = run_id.clone();
        tokio::spawn(async move {
            let Some(evidence) = machine.bound_interrupted_tool_evidence(&session_id).await else {
                return;
            };
            if let Err(error) = evidence.run_ended(&run_id).await {
                tracing::warn!(
                    %session_id,
                    %run_id,
                    %error,
                    "could not release completed-tool markers of an ended run"
                );
            }
        });
    }

    /// The terminal has landed and this run cannot resume again. Record
    /// the obligation while the registration's mutation guard is held.
    async fn owe_ended_run_evidence(&self, run_id: &RunId) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .owe_ended_run_evidence(&self.session_id, run_id)
                .await;
        }
    }

    /// Record the typed interrupted-run notices owed to this session's model
    /// in the durable transcript through the executor's transcript-notice
    /// endpoint, without a turn, then acknowledge their evidence. Called at
    /// the pre-dequeue position (boundary held, actor idle, next input not
    /// dequeued), so the notices are part of the next real turn's transcript.
    /// Notices that cannot be recorded yet stay owed for a later lap.
    async fn record_interrupted_tool_notices(
        &self,
        executor: &dyn meerkat_core::lifecycle::CoreExecutor,
    ) -> Result<(), InterruptedNoticeHold> {
        let Some(machine) = self.machine.upgrade() else {
            return Ok(());
        };
        if machine
            .interrupted_notice_handoff_pending(&self.session_id)
            .await
        {
            #[cfg(any(test, feature = "test-support"))]
            machine
                .run_runtime_loop_after_empty_interrupted_notice_check_test_hook(&self.session_id)
                .await;
            return Err(InterruptedNoticeHold::Publishing);
        }
        machine
            .prepare_ended_run_notices(&self.session_id)
            .await
            .map_err(InterruptedNoticeHold::Evidence)?;
        let Some(mut notices) = machine
            .take_interrupted_tool_notices(&self.session_id)
            .await
        else {
            #[cfg(any(test, feature = "test-support"))]
            machine
                .run_runtime_loop_after_empty_interrupted_notice_check_test_hook(&self.session_id)
                .await;
            return Ok(());
        };
        let Some(handle) = executor.transcript_notice_handle() else {
            machine
                .enqueue_interrupted_tool_notices(&self.session_id, notices)
                .await;
            return Err(InterruptedNoticeHold::MissingWriter);
        };
        loop {
            let mut recorded: Vec<uuid::Uuid> = Vec::new();
            for (notice, entry_ids) in notices.run_notices() {
                if let Err(error) = handle
                    .append_system_notice_under_turn_finalization_boundary(notice)
                    .await
                {
                    let remaining = crate::meerkat_machine::InterruptedToolNotices {
                        evidence: std::sync::Arc::clone(&notices.evidence),
                        calls: notices
                            .calls
                            .iter()
                            .filter(|owed| !recorded.contains(&owed.call.entry_id))
                            .cloned()
                            .collect(),
                    };
                    machine
                        .enqueue_interrupted_tool_notices(&self.session_id, remaining)
                        .await;
                    return Err(InterruptedNoticeHold::Append(error));
                }
                if let Err(error) = notices.evidence.acknowledge(&entry_ids).await {
                    // The notice is in the transcript; a later materialization
                    // owes the same typed notice again (the settlement and its
                    // input count are durable), which the transcript records as a
                    // duplicate (no-op) before acknowledging.
                    tracing::warn!(
                        session_id = %self.session_id,
                        %error,
                        "interrupted-run notice recorded; evidence acknowledgement will be retried"
                    );
                }
                recorded.extend(entry_ids);
            }
            let Some(next) = machine
                .take_interrupted_tool_notices(&self.session_id)
                .await
            else {
                return Ok(());
            };
            notices = next;
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn note_run_start_held(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine.note_run_start_held_park();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn run_before_executor_apply_test_hook(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .run_runtime_loop_before_executor_apply_test_hook(&self.session_id)
                .await;
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn run_before_batch_staging_test_hook(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .run_runtime_loop_before_batch_staging_test_hook(&self.session_id)
                .await;
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    async fn run_before_queue_authority_test_hook(&self) {
        if let Some(machine) = self.machine.upgrade() {
            machine
                .run_runtime_loop_before_queue_authority_test_hook(&self.session_id)
                .await;
        }
    }

    async fn lock_current_driver_authority(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
        context: &'static str,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, crate::traits::RuntimeDriverError> {
        #[cfg(test)]
        if let Some(gate) = &self.detached_test_gate {
            let _ = (driver, context);
            return Ok(std::sync::Arc::clone(gate).lock_owned().await);
        }

        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .lock_current_runtime_loop_driver_authority(&self.session_id, driver)
            .await
            .map_err(|err| {
                tracing::warn!(
                    session_id = %self.session_id,
                    error = %err,
                    context,
                    "runtime loop refused stale session driver authority"
                );
                err
            })
    }

    async fn lock_current_queue_driver_authority(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
        context: &'static str,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, crate::traits::RuntimeDriverError> {
        #[cfg(test)]
        if let Some(gate) = &self.detached_test_gate {
            let _ = (driver, context);
            return Ok(std::sync::Arc::clone(gate).lock_owned().await);
        }

        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .lock_current_runtime_loop_queue_driver_authority(&self.session_id, driver)
            .await
            .map_err(|err| {
                tracing::warn!(
                    session_id = %self.session_id,
                    error = %err,
                    context,
                    "runtime loop refused queue admission outside Active registration"
                );
                err
            })
    }

    /// Exact teardown authority for an executor already retained by the
    /// runtime-loop handoff slot. Unlike live loop work, teardown recovery must
    /// also admit `Queuing` after `RuntimeExecutorExited`; exact session/driver
    /// identity under M is the authority, not an Active registration claim.
    async fn lock_current_teardown_driver_authority(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
        context: &'static str,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, crate::traits::RuntimeDriverError> {
        #[cfg(test)]
        if let Some(gate) = &self.detached_test_gate {
            let _ = (driver, context);
            return Ok(std::sync::Arc::clone(gate).lock_owned().await);
        }

        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .lock_current_session_driver_gate(&self.session_id, driver)
            .await
            .map_err(|err| {
                tracing::warn!(
                    session_id = %self.session_id,
                    error = %err,
                    context,
                    "runtime teardown refused stale session driver authority"
                );
                err
            })
    }

    async fn runtime_stop_cleanup_in_progress(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> Result<bool, crate::traits::RuntimeDriverError> {
        #[cfg(test)]
        if self.detached_test_gate.is_some() {
            let _ = driver;
            return Ok(false);
        }

        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .current_runtime_stop_cleanup_in_progress(&self.session_id, driver)
            .await
    }

    async fn begin_durable_unregister_for_teardown(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .begin_unregister_from_runtime_loop_teardown(&self.session_id, driver)
            .await
    }

    /// Same as [`Self::begin_durable_unregister_for_teardown`], for a
    /// teardown that keeps the session's work for its next start: the
    /// unregister begins with the disposition a graceful shutdown uses when
    /// its host names none.
    async fn begin_durable_unregister_keeping_work(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .begin_unregister_from_runtime_loop_teardown_keeping_work(&self.session_id, driver)
            .await
    }

    /// Same as [`Self::begin_durable_unregister_for_teardown`], but stages
    /// `BeginUnregisterSession` only on MeerkatMachine's empty-resume verdict
    /// `Retire`, asked under the session mutation gate. Only the no-pending
    /// terminal path may use this: a failed run that requires teardown must
    /// still fail closed.
    async fn begin_durable_unregister_for_empty_resume(
        &self,
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> Result<RuntimeLoopTeardownUnregisterAdmission, crate::traits::RuntimeDriverError> {
        let machine =
            self.machine
                .upgrade()
                .ok_or(crate::traits::RuntimeDriverError::NotReady {
                    state: crate::runtime_state::RuntimeState::Destroyed,
                })?;
        machine
            .begin_unregister_from_runtime_loop_empty_resume(&self.session_id, driver)
            .await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedWakeOutcome {
    /// Nothing wake-worthy is being withheld: either the batch carried no
    /// generated wake completion (the observed cursor advanced past it) or
    /// there was no feed to consult.
    Noop,
    /// A wake-worthy completion was deliberately left visible in the feed and
    /// the observed cursor did NOT advance (fail-closed hold). Re-arming the
    /// idle wake instantly at the unchanged cursor returns immediately and
    /// hot-spins — the 2026-07 "meerkat-machine-cleanup" incident: one held
    /// wake pegged the process-singleton one-worker cleanup runtime (which
    /// also dispatches every session command) at ~100% CPU, silently, until
    /// fleet provisioning degraded to 44+ minutes. Callers must re-arm
    /// edge-triggered past the held watermark plus a bounded re-poll.
    NoopHeld(FeedWakeHold),
    Injected,
    /// The generated cursor predates the bounded feed's retained window. The
    /// runtime cannot prove whether an unavailable entry carried a wake
    /// obligation, so it must stop this attachment rather than advance past
    /// the gap.
    FeedGap(meerkat_core::completion_feed::CompletionFeedGap),
    StaleAuthority,
}

// Long-lived runtime loops must not inherit the runtime of the cancellation-
// safe attachment saga: that saga deliberately lives on the process singleton
// one-worker cleanup runtime. They also cannot retain an application runtime
// handle captured at machine construction because that runtime may be dropped
// before the first session is attached. Native builds therefore use a
// dedicated process-owned serving runtime whose lifetime is independent of
// both construction and attachment context.
#[cfg(not(target_arch = "wasm32"))]
static RUNTIME_LOOP_SERVING_RUNTIME: std::sync::OnceLock<
    std::sync::Mutex<Option<tokio::runtime::Runtime>>,
> = std::sync::OnceLock::new();

#[derive(Clone)]
pub(crate) struct RuntimeLoopTaskSpawner {
    #[cfg(not(target_arch = "wasm32"))]
    handle: Option<tokio::runtime::Handle>,
}

impl RuntimeLoopTaskSpawner {
    pub(crate) fn acquire_process_owned() -> Result<Self, crate::traits::RuntimeDriverError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let slot = RUNTIME_LOOP_SERVING_RUNTIME.get_or_init(|| std::sync::Mutex::new(None));
            let mut runtime = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(runtime) = runtime.as_ref() {
                return Ok(Self {
                    handle: Some(runtime.handle().clone()),
                });
            }

            // Its threads get the process-runtime stack: 16 MiB, or what the
            // host stack knobs set (see `crate::host_stack`).
            let stack_bytes =
                crate::host_stack::process_runtime_stack_bytes().map_err(|error| {
                    crate::traits::RuntimeDriverError::Internal(format!(
                        "failed to start runtime-loop serving runtime: {error}"
                    ))
                })?;
            let candidate = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("meerkat-runtime-serving")
                .thread_stack_size(stack_bytes)
                // A commit that waits for its durable write hands its
                // worker back to this runtime (`crate::worker_wait`).
                .on_thread_start(crate::worker_wait::mark_own_runtime_thread)
                .enable_all()
                .build()
                .map_err(|error| {
                    crate::traits::RuntimeDriverError::Internal(format!(
                        "failed to start runtime-loop serving runtime: {error}"
                    ))
                })?;
            let handle = candidate.handle().clone();
            *runtime = Some(candidate);
            Ok(Self {
                handle: Some(handle),
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(Self {})
        }
    }

    #[cfg(test)]
    fn ambient_for_test() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            handle: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn<F>(&self, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        match self.handle.as_ref() {
            Some(handle) => handle.spawn(future),
            #[cfg(test)]
            None => tokio::spawn(future),
            #[cfg(not(test))]
            None => unreachable!("production runtime-loop spawner is always process-owned"),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn<F>(&self, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + 'static,
        F::Output: 'static,
    {
        tokio::spawn(future)
    }
}

/// Details of one fail-closed feed-wake hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FeedWakeHold {
    reason: FeedWakeHoldReason,
    /// Feed watermark at the instant the hold was taken. Completions newer
    /// than this must still wake the loop edge-triggered.
    held_watermark: meerkat_core::completion_feed::CompletionSeq,
}

/// Why a wake-worthy completion was left visible instead of injected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedWakeHoldReason {
    /// The session was not quiescent for a detached wake.
    NonQuiescent,
    /// Continuation injection failed; the completion stays visible for retry.
    InjectionFailed,
}

/// Loop-local bookkeeping for an active feed-wake hold.
struct FeedWakeHoldState {
    reason: FeedWakeHoldReason,
    /// Highest watermark already known to be held; only newer completions
    /// re-arm the edge-triggered wake.
    held_watermark: meerkat_core::completion_feed::CompletionSeq,
    /// Current bounded re-poll delay (base 25ms, doubling, cap 1s — the same
    /// ladder as the interaction-terminal recovery drain).
    repoll_delay: std::time::Duration,
}

/// The least time between two waits of a resume lap for a store fence that
/// stays closed: the realm's own wait already lasts its bound, and a fence
/// whose wait answers at once is polled no faster than this.
pub(crate) const FENCE_GAP_REPOLL: std::time::Duration = std::time::Duration::from_secs(1);

/// Wait out one lap of a store fence gap: the realm's own bounded wait for
/// the writer's re-acquire, then, while the fence still reads closed and no
/// other writer is proven, [`FENCE_GAP_REPOLL`], so a fence whose wait
/// answers at once never spins the loop. Returns at once while the fence
/// reads open, or lost (the lost fence's teardown is the lap's). The caller
/// holds no guard while it waits.
async fn wait_out_store_fence_gap(fence: &dyn meerkat_core::host_store::SelfFence) {
    if fence.lost() || fence.window().is_open() {
        return;
    }
    let window = fence.dispatch_window().await;
    if !window.is_open() && !fence.lost() {
        tokio::time::sleep(FENCE_GAP_REPOLL).await;
    }
}

/// Tell the local waiters of the session's inputs that the store keeps (every
/// unfinished input but an ephemeral one) that their inputs stay queued
/// (`RequeuedAcrossStop`): another writer holds the session store's fence, or
/// the store refuses the session's writes until its realm is reopened, so
/// nothing this process does for them lands, and the new owner, or the next
/// start, runs them. An ephemeral input is in no store: the session's
/// teardown ends it, and answers its waiters, as before.
async fn answer_waiters_for_store_kept_inputs(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
) {
    let Some(completions) = completions else {
        return;
    };
    let kept = driver.lock().await.store_kept_input_ids();
    completions.lock().await.fail_inputs(
        kept,
        crate::completion::CompletionWaitError::RequeuedAcrossStop {
            stopped_at: chrono::Utc::now(),
        },
    );
}

const FEED_HOLD_REPOLL_BASE: std::time::Duration = std::time::Duration::from_millis(25);
const FEED_HOLD_REPOLL_CAP: std::time::Duration = std::time::Duration::from_secs(1);

/// Record a fail-closed feed-wake hold on the loop-local hold state.
///
/// The warn fires once per (session, hold-reason) transition — not per
/// iteration. A fail-closed hold must never be silent: the 2026-07 hot-spin
/// incident was invisible at every log level, which cost three misattributions
/// and a 42-minute-per-diagnosis field hunt. Repeated holds for the same
/// reason stay quiet and grow the bounded re-poll ladder instead.
fn note_feed_wake_hold(
    hold_state: &mut Option<FeedWakeHoldState>,
    session_id: &meerkat_core::types::SessionId,
    hold: FeedWakeHold,
) {
    match hold_state {
        Some(state) if state.reason == hold.reason => {
            state.held_watermark = state.held_watermark.max(hold.held_watermark);
            state.repoll_delay = state
                .repoll_delay
                .saturating_mul(2)
                .min(FEED_HOLD_REPOLL_CAP);
        }
        _ => {
            tracing::warn!(
                session_id = %session_id,
                reason = ?hold.reason,
                held_watermark = hold.held_watermark,
                "runtime loop is holding a wake-worthy completion visible in the feed \
                 (fail-closed hold); re-polling with bounded backoff until the hold clears"
            );
            *hold_state = Some(FeedWakeHoldState {
                reason: hold.reason,
                held_watermark: hold.held_watermark,
                repoll_delay: FEED_HOLD_REPOLL_BASE,
            });
        }
    }
}

async fn stop_runtime_loop_after_feed_gap(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    handoff: &mut RuntimeLoopTerminalHandoff,
    gap: meerkat_core::completion_feed::CompletionFeedGap,
) {
    let turn_finalization_guard = match executor.turn_finalization_boundary_handle() {
        Some(boundary) => match boundary.acquire().await {
            Ok(guard) => Some(guard),
            Err(error) => {
                tracing::error!(
                    %error,
                    requested_after_seq = gap.requested_after_seq,
                    dropped_through = gap.dropped_through,
                    watermark = gap.watermark,
                    "failed to acquire turn-finalization boundary for completion-feed gap"
                );
                return;
            }
        },
        None => None,
    };
    let _ = stop_runtime_loop_executor_from_dsl_effect(
        driver,
        completions,
        executor,
        format!(
            "completion feed lost generated wake authority after cursor {} (dropped through {}, watermark {})",
            gap.requested_after_seq, gap.dropped_through, gap.watermark
        ),
        handoff,
        turn_finalization_guard,
    )
    .await;
}

/// Test-support marker of the runtime loop's park: it publishes "parked"
/// as the loop awaits its next wake with no buffered wake or effect, and
/// clears it the moment any of them fires, so a test admits input "now that
/// the loop is idle" on a positive event instead of a state poll (a poll
/// cannot see a wake buffered while the loop was busy). Zero-sized and inert
/// outside test builds.
struct RuntimeLoopParkMarker {
    #[cfg(any(test, feature = "test-support"))]
    machine: std::sync::Weak<crate::meerkat_machine::MeerkatMachine>,
    #[cfg(any(test, feature = "test-support"))]
    session_id: meerkat_core::types::SessionId,
}

impl RuntimeLoopParkMarker {
    /// Publish the park when the loop's wake and effect channels are drained.
    fn park_if_drained(&self, drained: bool) {
        #[cfg(any(test, feature = "test-support"))]
        if drained && let Some(machine) = self.machine.upgrade() {
            machine.note_runtime_loop_parked(&self.session_id, true);
        }
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = drained;
    }

    /// Await one of the loop's wake sources, clearing the park when it fires.
    async fn unpark_after<F: std::future::Future>(&self, wake: F) -> F::Output {
        let output = wake.await;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(machine) = self.machine.upgrade() {
            machine.note_runtime_loop_parked(&self.session_id, false);
        }
        output
    }
}

/// Spawn the per-session runtime loop with optional completion registry.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_runtime_loop_with_completions(
    task_spawner: RuntimeLoopTaskSpawner,
    driver: crate::meerkat_machine::SharedDriver,
    executor: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    mut wake_rx: tokio::sync::mpsc::Receiver<()>,
    mut effect_rx: tokio::sync::mpsc::Receiver<crate::effect::RuntimeEffect>,
    completions: Option<crate::meerkat_machine::SharedCompletionRegistry>,
    completion_feed: Option<std::sync::Arc<dyn meerkat_core::completion_feed::CompletionFeed>>,
    ops_lifecycle: Option<std::sync::Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>>,
    epoch_cursor_state: Option<std::sync::Arc<meerkat_core::EpochCursorState>>,
    machine_weak: std::sync::Weak<crate::meerkat_machine::MeerkatMachine>,
    session_id: meerkat_core::types::SessionId,
    startup_turn_finalization_boundary_already_held: bool,
    commit_deadline: Option<RuntimeLoopCommitDeadline>,
) -> SpawnedRuntimeLoop {
    #[cfg(test)]
    let authority_binding = if machine_weak.strong_count() == 0 {
        RuntimeLoopAuthorityBinding::detached_for_test()
    } else {
        RuntimeLoopAuthorityBinding::new(machine_weak.clone(), session_id.clone())
    };
    #[cfg(not(test))]
    let authority_binding =
        RuntimeLoopAuthorityBinding::new(machine_weak.clone(), session_id.clone());
    let authority_binding =
        authority_binding
            .with_commit_deadline(commit_deadline)
            .with_completion_carry(ops_lifecycle.as_ref().map(|registry| {
                RuntimeLoopCompletionCarry {
                    registry: std::sync::Arc::clone(registry),
                    epoch_cursor_state: epoch_cursor_state.clone(),
                }
            }));
    #[cfg(test)]
    let detached_test_startup = machine_weak.strong_count() == 0;
    let teardown_slot = RuntimeLoopTeardownSlot::pending_with_recovery(
        authority_binding.clone(),
        completions.clone(),
    );
    let startup = RuntimeLoopStartupSlot::pending();
    let (startup_authority_sender, startup_authority_receiver) = tokio::sync::oneshot::channel();
    let (serving_release_sender, serving_release_receiver) = tokio::sync::oneshot::channel();
    let startup_guard = RuntimeLoopStartupGuard::new(std::sync::Arc::clone(&startup));
    let teardown_watcher_slot = std::sync::Arc::clone(&teardown_slot);
    let park_marker = RuntimeLoopParkMarker {
        #[cfg(any(test, feature = "test-support"))]
        machine: machine_weak.clone(),
        #[cfg(any(test, feature = "test-support"))]
        session_id: session_id.clone(),
    };
    let teardown_machine = machine_weak;
    let teardown_session_id = session_id;
    tokio::spawn(async move {
        teardown_watcher_slot.wait_until_published().await;
        #[cfg(feature = "test-support")]
        teardown_watcher_slot.run_watcher_wake_support_hold().await;
        #[cfg(test)]
        teardown_watcher_slot
            .run_watcher_test_hold(|hooks| hooks.wake_hold.take())
            .await;
        let disposition = teardown_watcher_slot.disposition();
        // This watcher is deliberately separate from both the loop body and
        // the owned unregister saga. It may join an already-running direct
        // unregister or observe its retained terminal result, but never turns
        // a completed failure into an implicit retry. The saga never awaits
        // this watcher, so no self-join cycle is possible.
        //
        // Nobody joins this watcher either. It takes the machine, and through
        // it the session driver, only inside a kickoff fenced on its exact
        // slot, and waits for what that kickoff joined on result channels
        // alone. An unregister of this slot publishes its result only after a
        // kickoff in flight has dropped those aliases, and once a successful
        // unregister has acknowledged its result no later kickoff takes the
        // machine at all.
        let observed = {
            let Some(kickoff) = teardown_watcher_slot.begin_watcher_kickoff() else {
                #[cfg(test)]
                teardown_watcher_slot
                    .report_watcher_test_witness(|hooks| hooks.kickoff_refused.take());
                return;
            };
            let Some(machine) = teardown_machine.upgrade() else {
                return;
            };
            let observed = machine
                .observe_runtime_loop_teardown(
                    &teardown_session_id,
                    std::sync::Arc::clone(&teardown_watcher_slot),
                    disposition,
                )
                .await;
            #[cfg(test)]
            teardown_watcher_slot
                .run_watcher_test_hold(|hooks| hooks.kickoff_hold.take())
                .await;
            drop(machine);
            drop(kickoff);
            observed
        };
        let finished = match observed {
            Ok(wait) => {
                wait.finish(
                    &teardown_machine,
                    &teardown_session_id,
                    &teardown_watcher_slot,
                )
                .await
            }
            Err(error) => RuntimeLoopTeardownFinish::Ended(Err(error)),
        };
        // What the watcher found is said, never acted on: no implicit retry
        // and no timer. An unregister still running stays with its
        // coordinator; a failed one stays `Detached` until an explicit
        // resume (see `report_unfinished_loop_teardown`).
        let say = |error: &crate::RuntimeDriverError| {
            let unfinished =
                report_unfinished_loop_teardown(&teardown_session_id, disposition, error);
            #[cfg(test)]
            teardown_watcher_slot.report_watcher_unfinished_teardown(unfinished);
            #[cfg(not(test))]
            let _ = unfinished;
        };
        match finished {
            RuntimeLoopTeardownFinish::Ended(Ok(())) => {}
            RuntimeLoopTeardownFinish::Ended(Err(error)) => say(&error),
            RuntimeLoopTeardownFinish::StillInProgress { error, rest } => {
                say(&error);
                // The unregister runs on after this watcher's own wait, and
                // nobody else would warn of its failure: where the loop's
                // exit itself asked for the unregister, no caller waits for
                // it. So the watcher goes on waiting for its end and says a
                // failed end with the warning; a clean end is not said again.
                // The wait is on the result channel alone and ends with the
                // unregister: its coordinator publishes one result or closes
                // the channel. Nobody joins this watcher, so a shutdown does
                // not wait for it either.
                if let Err(error) = rest.end().await {
                    say(&error);
                }
            }
        }
    });
    let loop_teardown_slot = std::sync::Arc::clone(&teardown_slot);
    let loop_process_teardown_slot = std::sync::Arc::clone(&teardown_slot);
    let supports_work_authorization = executor.supports_work_authorization();
    let loop_handoff_guard = RuntimeLoopHandoffGuard::new(loop_teardown_slot, executor);
    let loop_body = async move {
        driver
            .lock()
            .await
            .set_executor_work_authorization_support(supports_work_authorization);
        let mut loop_handoff_guard = loop_handoff_guard;
        let mut startup_guard = startup_guard;
        let post_commit_hooks = authority_binding.post_commit_hooks().await;
        macro_rules! executor_or_return {
            () => {
                match loop_handoff_guard.executor_mut() {
                    Ok(executor) => executor,
                    Err(error) => {
                        tracing::error!(%error, "runtime loop lost executor handoff authority");
                        return;
                    }
                }
            };
        }
        let mut terminal_handoff = RuntimeLoopTerminalHandoff {
            disposition: RuntimeLoopTeardownDisposition::UnservedAttachment,
            machine: authority_binding.machine.clone(),
            ..RuntimeLoopTerminalHandoff::default()
        };
        // Feed-based idle wake state (local to this loop).
        // Seed from generated cursor authority when available. Even an
        // all-zero runtime-owned cursor must win over the feed watermark so a
        // fresh runtime loop cannot silently skip background completions that
        // land before the task reaches its first select iteration.
        let initial_watermark = match ops_lifecycle.as_ref() {
            Some(registry) => {
                let obs = match registry.completion_cursor(
                    meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeObserved,
                ) {
                    Ok(value) => value,
                    Err(err) => {
                        tracing::error!(
                            session_id = %authority_binding.session_id,
                            error = %err,
                            "runtime loop refused to seed idle-wake watermark from poisoned ops cursor authority"
                        );
                        return;
                    }
                };
                let inj = match registry.completion_cursor(
                    meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeInjected,
                ) {
                    Ok(value) => value,
                    Err(err) => {
                        tracing::error!(
                            session_id = %authority_binding.session_id,
                            error = %err,
                            "runtime loop refused to seed idle-wake watermark from poisoned ops cursor authority"
                        );
                        return;
                    }
                };
                // `Ok(None)` from either consumer means no generated cursor
                // authority for that consumer; treat the missing value as 0 so
                // the watermark falls back to the legitimate no-authority floor.
                obs.unwrap_or(0).max(inj.unwrap_or(0))
            }
            None => 0,
        };
        let mut observed_seq: meerkat_core::completion_feed::CompletionSeq = initial_watermark;
        let mut last_injected_seq: meerkat_core::completion_feed::CompletionSeq =
            match ops_lifecycle.as_ref() {
                Some(registry) => match registry.completion_cursor(
                    meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeInjected,
                ) {
                    Ok(Some(value)) if value > 0 => value,
                    Ok(_) => initial_watermark,
                    Err(err) => {
                        tracing::error!(
                            session_id = %authority_binding.session_id,
                            error = %err,
                            "runtime loop refused to seed idle-wake watermark from poisoned ops cursor authority"
                        );
                        return;
                    }
                },
                None => initial_watermark,
            };

        // Committed transcript/compaction projection recovery precedes public
        // terminal publication. A cold process can carry both outboxes from
        // one atomic run boundary; resolving the Interaction first would let
        // callers observe completion before the authoritative session
        // checkpoint converged. Startup recovery owns the same B -> M order as
        // ordinary turn finalization and abnormal teardown, so no concurrent
        // turn can interleave between the recovered checkpoint and terminal
        // drain.
        let startup_turn_finalization_guard = if startup_turn_finalization_boundary_already_held {
            // A shared actor/attachment transaction retains the exact outer B
            // while awaiting this startup result. Reacquiring the same
            // non-reentrant boundary here would deadlock that transaction.
            None
        } else {
            match executor_or_return!().turn_finalization_boundary_handle() {
                Some(boundary) => match boundary.acquire().await {
                    Ok(guard) => Some(guard),
                    Err(error) => {
                        startup_guard.publish(Err(error.to_string()));
                        tracing::error!(
                            session_id = %authority_binding.session_id,
                            %error,
                            "runtime loop failed to acquire startup recovery turn boundary"
                        );
                        return;
                    }
                },
                None => None,
            }
        };
        // The attachment owner claimed M before spawning us. It publishes the
        // exact attachment while keeping that claim, then transfers the owned
        // guard through this one-shot only after B is either acquired here or
        // proved retained by the boundary-aware caller. The channel therefore
        // closes the attachment race without an M -> B lock inversion or a
        // caller-waits-startup/task-waits-M cycle.
        let startup_authority_guard = match startup_authority_receiver.await {
            Ok(Some(authority_guard)) => authority_guard,
            Ok(None) => match authority_binding
                .lock_current_driver_authority(&driver, "runtime startup projection recovery")
                .await
            {
                Ok(guard) => guard,
                Err(error) => {
                    drop(startup_turn_finalization_guard);
                    startup_guard.publish(Err(error.to_string()));
                    tracing::error!(
                        session_id = %authority_binding.session_id,
                        %error,
                        "runtime loop lost exact authority before startup projection recovery"
                    );
                    return;
                }
            },
            Err(_) => {
                drop(startup_turn_finalization_guard);
                startup_guard.publish(Err(
                    "runtime-loop attachment dropped startup authority before transfer".to_string(),
                ));
                return;
            }
        };
        let compaction_recovery = reconcile_compaction_projection_outbox(
            &driver,
            executor_or_return!(),
            EmptyOutboxCheckpoint::RefreshFromStore,
        )
        .await;
        if let Err(error) = compaction_recovery {
            drop(startup_authority_guard);
            drop(startup_turn_finalization_guard);
            startup_guard.publish(Err(error.to_string()));
            tracing::error!(
                session_id = %authority_binding.session_id,
                %error,
                "runtime loop failed compaction projection recovery before accepting work"
            );
            return;
        }
        if let Err(error) = drain_recovered_interaction_terminal_outboxes_under_authority(
            &driver,
            &post_commit_hooks,
            completions.as_ref(),
            executor_or_return!(),
            &startup_authority_guard,
        )
        .await
        {
            drop(startup_authority_guard);
            drop(startup_turn_finalization_guard);
            startup_guard.publish(Err(error.to_string()));
            tracing::error!(
                session_id = %authority_binding.session_id,
                %error,
                "runtime loop failed interaction-terminal recovery before accepting work"
            );
            return;
        }
        drop(startup_authority_guard);
        drop(startup_turn_finalization_guard);
        startup_guard.publish(Ok(()));

        // Startup readiness is deliberately distinct from serving readiness.
        // The machine returns a non-clone pending attachment lease after the
        // first phase; its owner publishes exact surface sidecars and releases
        // this gate only when the same attachment is committed. Dropping the
        // release half aborts the loop before any queued/completion work runs.
        if serving_release_receiver.await.is_err() {
            return;
        }
        terminal_handoff.disposition = RuntimeLoopTeardownDisposition::PreserveRegistration;
        loop_handoff_guard
            .set_fallback_disposition(RuntimeLoopTeardownDisposition::PreserveRegistration);

        // Active fail-closed feed-wake hold, if any. While a wake-worthy
        // completion is deliberately left visible (non-quiescent session or
        // failed injection), the idle wake must NOT re-arm instantly at the
        // unchanged observed cursor — that select! re-fires immediately and
        // hot-spins forever (2026-07 "meerkat-machine-cleanup" incident:
        // 9.94s/10s CPU on the one worker dispatching every session command).
        let mut feed_hold: Option<FeedWakeHoldState> = None;
        // The earliest the controller re-ask may fire again: one pause after
        // it last fired, so a queue pass that returns before its asking lap
        // (a stop's cleanup in progress) never spins the loop.
        let mut controller_reask_floor: Option<meerkat_core::time_compat::Instant> = None;
        // The loop's exit (stop, terminal handoff) can end a run too.
        let _loop_exit_run_settlement = authority_binding.run_settlement_publication();
        // Keep this readiness future across unrelated wakes. With no hooks it
        // only awaits configuration; no timer, source scan or task allocation
        // is repeated for ordinary runtime traffic.
        let background_ready =
            post_commit_hooks.wait_for_background_completion(FEED_HOLD_REPOLL_CAP);
        tokio::pin!(background_ready);
        loop {
            // Effects handled in an iteration (a terminal run effect, a stop)
            // can end a run outside `process_queue`.
            let _run_settlement = authority_binding.run_settlement_publication();
            // Build a future for the idle wake. Backed by the completion feed
            // only when generated ops cursor authority is present; otherwise
            // pends forever because the feed watermark is not delivery
            // authority.
            //
            // Snapshot the hold parameters (Copy) before the async block so
            // the select handlers below can mutate the hold state.
            let feed_hold_arm = feed_hold
                .as_ref()
                .map(|hold| (hold.held_watermark, hold.repoll_delay));
            let idle_wake = async {
                if let (Some(feed), Some(_)) = (completion_feed.as_ref(), ops_lifecycle.as_ref()) {
                    match feed_hold_arm {
                        None => {
                            feed.wait_for_advance(observed_seq).await;
                        }
                        // Held wake: re-arm edge-triggered so only completions
                        // NEWER than the held batch wake the loop instantly,
                        // plus a bounded re-poll so the hold-clearing condition
                        // (quiescence flip, injection retry) is still observed.
                        Some((held_watermark, repoll_delay)) => {
                            tokio::select! {
                                _ = feed.wait_for_advance(held_watermark) => {}
                                () = tokio::time::sleep(repoll_delay) => {}
                            }
                        }
                    }
                } else {
                    std::future::pending::<()>().await;
                }
            };

            // The re-ask of the kept inputs the machine holds for their
            // controller client: armed exactly while the machine reports
            // holds, one pause after the last ask, and independent of every
            // other wake, so unrelated batches never move it and a failed
            // wake never drops it. It runs a queue pass, whose first lap asks.
            let controller_reask_at = driver
                .lock()
                .await
                .controller_reask_due_at()
                .map(|due| controller_reask_floor.map_or(due, |floor| due.max(floor)));
            let controller_reask = async move {
                match controller_reask_at {
                    Some(at) => {
                        tokio::time::sleep(
                            at.saturating_duration_since(meerkat_core::time_compat::Instant::now()),
                        )
                        .await;
                    }
                    None => std::future::pending::<()>().await,
                }
            };

            // Parked means nothing can wake the loop on its own: no buffered
            // wake or effect, no unobserved completion-feed advance (the idle
            // wake resolves at once on one), no feed hold (it re-polls), and
            // no controller hold (its re-ask wakes the loop).
            let feed_idle = match (completion_feed.as_ref(), ops_lifecycle.as_ref()) {
                (Some(feed), Some(_)) => feed_hold.is_none() && feed.watermark() <= observed_seq,
                _ => true,
            };
            park_marker.park_if_drained(
                effect_rx.is_empty()
                    && wake_rx.is_empty()
                    && feed_idle
                    && controller_reask_at.is_none(),
            );
            tokio::select! {
                biased;
                maybe_effect = park_marker.unpark_after(effect_rx.recv()) => {
                    match maybe_effect {
                        Some(effect) => {
                            let turn_finalization_guard = match executor_or_return!()
                                .turn_finalization_boundary_handle()
                            {
                                Some(boundary) => match boundary.acquire().await {
                                    Ok(guard) => Some(guard),
                                    Err(error) => {
                                        tracing::error!(
                                            %error,
                                            "failed to acquire turn-finalization boundary for direct executor effect"
                                        );
                                        break;
                                    }
                                },
                                None => None,
                            };
                            let authority_guard = match authority_binding
                                .lock_current_driver_authority(
                                    &driver,
                                    "runtime loop direct executor effect",
                                )
                                .await
                            {
                                Ok(guard) => guard,
                                Err(_) => break,
                            };
                            if effect.is_stop() {
                                // Stop hooks may re-enter machine control, and
                                // required cleanup is an explicit post-loop
                                // handoff. Relinquish session authority before
                                // realizing either boundary.
                                drop(authority_guard);
                            }
                            if apply_runtime_loop_effect_and_record_handoff(
                                &driver,
                                completions.as_ref(),
                                executor_or_return!(),
                                effect,
                                &mut terminal_handoff,
                                turn_finalization_guard,
                            )
                            .await
                            {
                                break;
                            }
                            // Effects can flip quiescence (e.g. a terminal run
                            // effect). Re-poll a held completion promptly
                            // instead of waiting out the current ladder step;
                            // keep the hold episode (no re-warn).
                            if let Some(hold) = feed_hold.as_mut() {
                                hold.repoll_delay = FEED_HOLD_REPOLL_BASE;
                            }
                        }
                        None => {
                            // Closed effect receiver is NOT an applied stop —
                            // route through the canonical stop/terminalize
                            // path so the DSL executor-exit, durable
                            // runtime-state commit, and waiter terminalization
                            // all fire (same shape as the ready-effect drain
                            // ChannelClosed arm).
                            let turn_finalization_guard = match executor_or_return!()
                                .turn_finalization_boundary_handle()
                            {
                                Some(boundary) => match boundary.acquire().await {
                                    Ok(guard) => Some(guard),
                                    Err(error) => {
                                        tracing::error!(
                                            %error,
                                            "failed to acquire turn-finalization boundary for closed effect channel"
                                        );
                                        break;
                                    }
                                },
                                None => None,
                            };
                            let _ = stop_runtime_loop_executor_from_dsl_effect(
                                &driver,
                                completions.as_ref(),
                                executor_or_return!(),
                                "runtime effect channel closed".to_string(),
                                &mut terminal_handoff,
                                turn_finalization_guard,
                            )
                            .await;
                            break;
                        }
                    }
                }
                () = park_marker.unpark_after(&mut background_ready) => {
                    // Fixed same-session facts wake the existing idle owner.
                    // Processing records them without admitting a model turn.
                    if process_queue(
                        &driver,
                        executor_or_return!(),
                        &mut effect_rx,
                        completions.as_ref(),
                        &authority_binding,
                        &loop_process_teardown_slot,
                        &mut terminal_handoff,
                    ).await {
                        break;
                    }
                    background_ready.set(post_commit_hooks.wait_for_background_completion(FEED_HOLD_REPOLL_CAP));
                }
                maybe_wake = park_marker.unpark_after(wake_rx.recv()) => {
                    match maybe_wake {
                        Some(()) => {
                            if process_queue(
                                &driver,
                                executor_or_return!(),
                                &mut effect_rx,
                                completions.as_ref(),
                                &authority_binding,
                                &loop_process_teardown_slot,
                                &mut terminal_handoff,
                            )
                            .await
                            {
                                break;
                            }
                            // Secondary wake path: re-check after queue drain.
                            // If a completion arrived during process_queue, inject
                            // and immediately process the continuation.
                            match maybe_inject_feed_wake(
                                &driver,
                                completion_feed.as_deref(),
                                &mut observed_seq,
                                &mut last_injected_seq,
                                epoch_cursor_state.as_deref(),
                                ops_lifecycle.as_deref(),
                                &authority_binding,
                            )
                            .await
                            {
                                FeedWakeOutcome::Injected => {
                                    feed_hold = None;
                                    if process_queue(
                                        &driver,
                                        executor_or_return!(),
                                        &mut effect_rx,
                                        completions.as_ref(),
                                        &authority_binding,
                                        &loop_process_teardown_slot,
                                        &mut terminal_handoff,
                                    )
                                    .await
                                    {
                                        break;
                                    }
                                }
                                FeedWakeOutcome::FeedGap(gap) => {
                                    stop_runtime_loop_after_feed_gap(
                                        &driver,
                                        completions.as_ref(),
                                        executor_or_return!(),
                                        &mut terminal_handoff,
                                        gap,
                                    )
                                    .await;
                                    break;
                                }
                                FeedWakeOutcome::StaleAuthority => break,
                                FeedWakeOutcome::Noop => {
                                    feed_hold = None;
                                }
                                FeedWakeOutcome::NoopHeld(hold) => {
                                    note_feed_wake_hold(
                                        &mut feed_hold,
                                        &authority_binding.session_id,
                                        hold,
                                    );
                                }
                            }
                        }
                        None => {
                            // Closed wake channel is NOT an applied stop —
                            // terminalize through the canonical
                            // StopRuntimeExecutor path rather than silently
                            // exiting the loop.
                            let turn_finalization_guard = match executor_or_return!()
                                .turn_finalization_boundary_handle()
                            {
                                Some(boundary) => match boundary.acquire().await {
                                    Ok(guard) => Some(guard),
                                    Err(error) => {
                                        tracing::error!(
                                            %error,
                                            "failed to acquire turn-finalization boundary for closed wake channel"
                                        );
                                        break;
                                    }
                                },
                                None => None,
                            };
                            let _ = stop_runtime_loop_executor_from_dsl_effect(
                                &driver,
                                completions.as_ref(),
                                executor_or_return!(),
                                "runtime wake channel closed".to_string(),
                                &mut terminal_handoff,
                                turn_finalization_guard,
                            )
                            .await;
                            break;
                        }
                    }
                }
                () = park_marker.unpark_after(idle_wake) => {
                    // A completion arrived while idle. Generated ops authority
                    // classifies whether it should wake this runtime; other
                    // completions already wake through their owning channels.
                    match maybe_inject_feed_wake(
                        &driver,
                        completion_feed.as_deref(),
                        &mut observed_seq,
                        &mut last_injected_seq,
                        epoch_cursor_state.as_deref(),
                        ops_lifecycle.as_deref(),
                        &authority_binding,
                    )
                    .await
                    {
                        FeedWakeOutcome::Injected => {
                            feed_hold = None;
                            if process_queue(
                                &driver,
                                executor_or_return!(),
                                &mut effect_rx,
                                completions.as_ref(),
                                &authority_binding,
                                &loop_process_teardown_slot,
                                &mut terminal_handoff,
                            )
                            .await
                            {
                                break;
                            }
                        }
                        FeedWakeOutcome::FeedGap(gap) => {
                            stop_runtime_loop_after_feed_gap(
                                &driver,
                                completions.as_ref(),
                                executor_or_return!(),
                                &mut terminal_handoff,
                                gap,
                            )
                            .await;
                            break;
                        }
                        FeedWakeOutcome::StaleAuthority => break,
                        FeedWakeOutcome::Noop => {
                            feed_hold = None;
                        }
                        FeedWakeOutcome::NoopHeld(hold) => {
                            note_feed_wake_hold(
                                &mut feed_hold,
                                &authority_binding.session_id,
                                hold,
                            );
                        }
                    }
                }
                () = park_marker.unpark_after(controller_reask) => {
                    // The pause of the held inputs' controller re-ask is
                    // over: the queue pass's first lap asks their host once
                    // more, ends any refused or out of budget, and plans
                    // whatever a released hold lets run.
                    controller_reask_floor = Some(
                        meerkat_core::time_compat::Instant::now()
                            + crate::retained_work::CONTROLLER_HOLD_RETRY_DELAY,
                    );
                    if process_queue(
                        &driver,
                        executor_or_return!(),
                        &mut effect_rx,
                        completions.as_ref(),
                        &authority_binding,
                        &loop_process_teardown_slot,
                        &mut terminal_handoff,
                    )
                    .await
                    {
                        break;
                    }
                }
            }
        }

        // Stop requests the machine accepted while this loop was already
        // realizing its terminal stop are still queued behind it. Close the
        // channel so no further request can enter, and carry every queued
        // stop completion into the handoff: the owed cleanup acknowledges
        // each with its result instead of dropping it with the channel.
        effect_rx.close();
        while let Ok(mut queued) = effect_rx.try_recv() {
            terminal_handoff
                .stop_completion
                .adopt(queued.take_stop_completion());
        }

        // This publication is the loop task's final action. The machine-owned
        // coordinator receives the exact executor, awaits this task externally,
        // and runs the external-only cleanup hook before any separately
        // authorized unregister removal.
        if let Err(error) = loop_handoff_guard.publish(terminal_handoff) {
            tracing::error!(%error, "runtime loop failed to publish executor handoff");
        }
    };
    // The spawner is acquired before executor attachment and is always backed
    // by the process-owned serving runtime in production. This makes ambient
    // fallback unrepresentable: construction outside Tokio, construction
    // inside a short-lived Tokio runtime, and attachment from the cleanup
    // runtime all land on the same durable serving topology.
    let loop_handle = task_spawner.spawn(loop_body);
    let spawned = SpawnedRuntimeLoop {
        loop_handle,
        teardown_slot,
        startup,
        startup_authority_transfer: Some(RuntimeLoopStartupAuthorityTransfer {
            sender: startup_authority_sender,
        }),
        serving_release: Some(RuntimeLoopServingRelease {
            sender: serving_release_sender,
        }),
    };
    #[cfg(test)]
    let mut spawned = spawned;
    #[cfg(test)]
    if detached_test_startup {
        match spawned.take_startup_authority_transfer() {
            Ok(transfer) => {
                if let Err(error) = transfer.send(None) {
                    tracing::error!(%error, "failed to transfer detached test startup authority");
                }
            }
            Err(error) => {
                tracing::error!(%error, "detached test startup authority transfer was missing");
            }
        }
        match spawned.take_serving_release() {
            Ok(release) => {
                if let Err(error) = release.release() {
                    tracing::error!(%error, "failed to release detached test serving gate");
                }
            }
            Err(error) => {
                tracing::error!(%error, "detached test serving release was missing");
            }
        }
    }
    spawned
}

/// Check for new background op completions and inject a continuation if needed.
///
/// Called after queue processing completes (session has returned to idle).
/// Cursor-advance plan for the quiescent detached-wake injection tail.
///
/// A successful injection advances BOTH the injected and observed cursors so
/// the completion is recorded as delivered. A failed injection must advance
/// NEITHER: the completion stays visible at the unchanged observed cursor so
/// the next wake re-presents it for retry instead of laundering a failed
/// injection into a watermark advance that hides the completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetachedWakeCursorPlan {
    /// Injection succeeded: advance the injected then the observed cursor.
    AdvanceInjectedAndObserved,
    /// Injection failed: leave both cursors untouched so the completion is
    /// re-presented on the next wake.
    LeaveVisibleForRetry,
}

impl DetachedWakeCursorPlan {
    /// Decide the cursor-advance plan from the injection outcome.
    fn from_injection(injection_succeeded: bool) -> Self {
        if injection_succeeded {
            Self::AdvanceInjectedAndObserved
        } else {
            Self::LeaveVisibleForRetry
        }
    }

    /// Test-only convenience query: the runtime path itself matches on the
    /// plan variants directly (see the `match` at the detached-wake site), so
    /// this boolean projection exists only for the unit tests.
    #[cfg(test)]
    fn advances_observed_cursor(self) -> bool {
        matches!(self, Self::AdvanceInjectedAndObserved)
    }
}

/// Distinguishes ordinary no-op from stale-authority shutdown so cursor
/// projection cannot advance after the runtime loop loses current ownership.
fn advance_runtime_completion_cursor(
    ops_lifecycle: Option<&dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    consumer: meerkat_core::ops_lifecycle::CompletionCursorConsumer,
    cursor: meerkat_core::completion_feed::CompletionSeq,
    epoch_cursor_state: Option<&meerkat_core::EpochCursorState>,
) -> Result<meerkat_core::completion_feed::CompletionSeq, FeedWakeOutcome> {
    let Some(registry) = ops_lifecycle else {
        tracing::warn!(
            ?consumer,
            cursor,
            has_epoch_projection = epoch_cursor_state.is_some(),
            "runtime loop refused completion cursor advance without generated ops authority"
        );
        return Err(FeedWakeOutcome::StaleAuthority);
    };
    registry
        .advance_completion_cursor(consumer, cursor, epoch_cursor_state)
        .map_err(|err| {
            tracing::warn!(
                ?consumer,
                cursor,
                error = %err,
                "generated ops authority rejected runtime completion cursor advance"
            );
            FeedWakeOutcome::StaleAuthority
        })
}

fn batch_has_generated_wake_completion(
    batch: &meerkat_core::completion_feed::CompletionBatch,
    last_injected_seq: meerkat_core::completion_feed::CompletionSeq,
    registry: &dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry,
) -> Result<bool, FeedWakeOutcome> {
    for entry in batch
        .entries
        .iter()
        .filter(|entry| entry.seq > last_injected_seq)
    {
        match registry.classify_operation_completion_wake(&entry.operation_id, entry.kind) {
            Ok(meerkat_core::ops_lifecycle::OperationCompletionWakeClass::Wake) => {
                return Ok(true);
            }
            Ok(meerkat_core::ops_lifecycle::OperationCompletionWakeClass::Ignore) => {}
            Err(err) => {
                tracing::warn!(
                    operation_id = %entry.operation_id,
                    kind = ?entry.kind,
                    error = %err,
                    "generated completion-wake authority rejected runtime feed entry"
                );
                return Err(FeedWakeOutcome::StaleAuthority);
            }
        }
    }
    Ok(false)
}

/// The most a starter continuation's durable record keeps of a job's result.
/// The whole output stays with the job (`shell_job_status`); the record is
/// transcript history and must stay small.
const STARTER_JOB_RECORD_DETAIL_MAX_CHARS: usize = 4096;

/// The most ended jobs one starter continuation carries a record for. Jobs
/// past it are told by the ordinary completion notice of the same request;
/// a job that has its record there gets no such notice beside it.
const STARTER_JOB_RECORDS_MAX: usize = 8;

/// One ended job of the session's own agent, as its record names it.
struct EndedStarterJob {
    /// The job's completion-feed sequence: the order the wake hands ends
    /// over in, and how far its cursors move.
    seq: meerkat_core::completion_feed::CompletionSeq,
    display_name: String,
    job_id: String,
    status: meerkat_core::event::BackgroundJobTerminalStatus,
    detail: String,
    /// The retained work of the run that started the job, when the
    /// registry's generated resume classifier says the job's turn may be
    /// asked as a resume of it (a governed starter). `None` for every other
    /// starter: its turn is the job-end continuation.
    retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
}

/// One ended job as its record names it, from the job's completion-feed
/// entry: the result is cut to [`STARTER_JOB_RECORD_DETAIL_MAX_CHARS`].
fn ended_starter_job(
    entry: &meerkat_core::completion_feed::CompletionEntry,
    job_id: String,
    retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
) -> EndedStarterJob {
    let mut detail = entry.terminal_outcome.owner_detail();
    if let Some((cut, _)) = detail
        .char_indices()
        .nth(STARTER_JOB_RECORD_DETAIL_MAX_CHARS)
    {
        detail.truncate(cut);
        detail.push_str("\n[truncated; shell_job_status returns the whole output]");
    }
    EndedStarterJob {
        seq: entry.seq,
        display_name: entry.display_name.clone(),
        job_id,
        status: meerkat_core::event::BackgroundJobTerminalStatus::from_terminal_outcome(
            &entry.terminal_outcome,
        ),
        detail,
        retained_work,
    }
}

/// The durable record of the starter job `job_id` whose stored end is
/// `entry`, exactly as a job-end turn carries it.
pub(crate) fn starter_job_record_for_entry(
    entry: &meerkat_core::completion_feed::CompletionEntry,
    job_id: String,
) -> meerkat_core::types::SystemNoticeMessage {
    starter_job_record(ended_starter_job(entry, job_id, None))
}

/// The not-yet-delivered completions in `batch` that continue the agent that
/// started them, as the registry's generated classifier answers each, in feed
/// order and at most [`STARTER_JOB_RECORDS_MAX`] of them.
///
/// A registry that cannot answer, or an answer it refuses to give, yields
/// nothing for that entry: with none, the wake stays the ordinary notice-only
/// continuation.
fn batch_ended_starter_jobs(
    batch: &meerkat_core::completion_feed::CompletionBatch,
    delivered_through: meerkat_core::completion_feed::CompletionSeq,
    registry: &dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry,
) -> Vec<EndedStarterJob> {
    let mut ended = Vec::new();
    for entry in batch
        .entries
        .iter()
        .filter(|entry| entry.seq > delivered_through)
    {
        if ended.len() == STARTER_JOB_RECORDS_MAX {
            break;
        }
        let job = match registry.classify_operation_starter_continuation(&entry.operation_id) {
            Ok(Some(job)) => job,
            Ok(None) | Err(meerkat_core::ops_lifecycle::OpsLifecycleError::Unsupported(_)) => {
                continue;
            }
            Err(err) => {
                tracing::warn!(
                    operation_id = %entry.operation_id,
                    error = %err,
                    "generated starter-continuation authority rejected runtime feed entry; \
                     its end stays a notice"
                );
                continue;
            }
        };
        // Whether this starter's turn is asked as a resume of its starting
        // run's retained work is the registry's generated answer too. A
        // registry that cannot answer names none: the continuation is
        // offered, which a governed runtime refuses.
        let retained_work = match registry.classify_operation_starter_resume(&entry.operation_id) {
            Ok(retained_work) => retained_work,
            Err(err) => {
                tracing::warn!(
                    operation_id = %entry.operation_id,
                    error = %err,
                    "generated starter-resume authority rejected runtime feed entry"
                );
                None
            }
        };
        ended.push(ended_starter_job(entry, job.job_id, retained_work));
    }
    ended
}

/// What the wake did with the retained ends it held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetainedHandOver {
    /// The end with this feed sequence was handed over, or an earlier
    /// attempt had committed it: the wake's cursors move through it and no
    /// further, so a later end stays visible.
    Through(meerkat_core::completion_feed::CompletionSeq),
    /// Nothing was handed over now (a turn is active, an earlier delivery
    /// is not settled, or the hand-over failed): the completions stay
    /// visible and the wake asks again.
    AskAgain,
    /// No end is handed over (no carrier, or the chain is at its bound):
    /// the ordinary notice-only wake was offered, with this answer.
    Ordinary(bool),
}

/// Hand the end of a starter job whose starting run holds retained work to
/// the carrier the host installed.
///
/// One wake starts one governed turn. Of the retained ends the wake holds,
/// the first by feed sequence is handed over, and the wake's cursors move
/// through that end only. The turn it starts takes every end the feed holds
/// at its boundary and tells the others by the ordinary notice in its first
/// request, so a second delivery beside it would only race that boundary.
/// No end is stranded: a later end stays above the wake's cursors, and when
/// the earlier delivery is refused (no turn comes of it) the next wake
/// hands the later end over. Until the earlier delivery is admitted or
/// refused the carrier answers `EarlierPending` and the wake asks again.
///
/// The chain counts such turns. The wake's place is reserved first, on the
/// session's driver, under the job-end continuation arm's bound: below the
/// bound with no turn active the chain grows by one and the reservation is
/// open; at the bound nothing is handed over; with a turn active the
/// reservation is refused and the wake asks again. The wake then settles
/// its reservation with one fact: it committed a new delivery (the place is
/// kept) or it did not (the place is given back, so the attempt after a
/// failed hand-over takes the same place and not a second one). Without a
/// carrier, and at the bound, the ordinary notice-only continuation is
/// offered, which a governed runtime refuses as before.
async fn hand_over_retained_starter_job_end(
    driver: &crate::meerkat_machine::SharedDriver,
    ended: Vec<EndedStarterJob>,
    carrier: Option<Arc<dyn crate::starter_job_end::StarterJobEndCarrier>>,
    session_id: &meerkat_core::types::SessionId,
) -> RetainedHandOver {
    use crate::starter_job_end::StarterJobEndDelivery;
    async fn offer_ordinary_wake(driver: &crate::meerkat_machine::SharedDriver) -> bool {
        let input = crate::input::Input::Continuation(
            crate::input::ContinuationInput::detached_background_op_completed(),
        );
        let mut d = driver.lock().await;
        d.as_driver_mut().accept_input(input).await.is_ok()
    }
    let Some(carrier) = carrier else {
        return RetainedHandOver::Ordinary(offer_ordinary_wake(driver).await);
    };
    // The one end this wake hands over: the first retained end by feed
    // sequence, with the retained work of the run that started its job.
    let Some((job, retained_work)) = ended
        .into_iter()
        .filter_map(|job| {
            let retained_work = job.retained_work.clone()?;
            Some((job, retained_work))
        })
        .min_by_key(|(job, _)| job.seq)
    else {
        return RetainedHandOver::Ordinary(offer_ordinary_wake(driver).await);
    };
    let reserved = {
        let mut d = driver.lock().await;
        d.reserve_starter_job_ended_turn()
    };
    let reservation = match reserved {
        Ok(Some(reservation)) => reservation,
        Ok(None) => return RetainedHandOver::Ordinary(offer_ordinary_wake(driver).await),
        Err(error) => {
            tracing::debug!(
                %error,
                "a job-end turn for a retained starter was not reserved; the wake asks again"
            );
            return RetainedHandOver::AskAgain;
        }
    };
    let seq = job.seq;
    let job_id = job.job_id.clone();
    let record = starter_job_record(job);
    let delivered = match crate::starter_job_end::starter_job_end_result_digest(&record) {
        Ok(result_digest) => {
            carrier
                .deliver(
                    session_id,
                    crate::starter_job_end::StarterJobEnd {
                        job_id: job_id.clone(),
                        record,
                        retained_work,
                        result_digest,
                    },
                )
                .await
        }
        Err(error) => Err(format!("its record could not be digested: {error}")),
    };
    // Whether this wake committed a new delivery (one governed turn comes
    // of it), and what the wake does next.
    let (committed, outcome) = match delivered {
        Ok(StarterJobEndDelivery::Committed) => (true, RetainedHandOver::Through(seq)),
        Ok(StarterJobEndDelivery::AlreadyCommitted) => (false, RetainedHandOver::Through(seq)),
        Ok(StarterJobEndDelivery::EarlierPending) => (false, RetainedHandOver::AskAgain),
        Err(error) => {
            tracing::warn!(
                %job_id,
                %error,
                "a starter job's end could not be handed to the retained-work carrier; the wake asks again"
            );
            (false, RetainedHandOver::AskAgain)
        }
    };
    // The wake settles the reservation it opened: kept when it committed,
    // given back when it did not.
    let settled = {
        let mut d = driver.lock().await;
        d.settle_starter_job_ended_turn_reservation(reservation, committed)
    };
    if let Err(error) = settled {
        tracing::warn!(
            %error,
            committed,
            "a job-end turn's reservation was not settled; its place stays counted"
        );
    }
    outcome
}

/// The durable record of one ended job, in the one shape a detached job's
/// completion record has (as `SystemNoticeMessage::persisted_background_job`
/// builds it): the notice's body names the job, its one persisted block holds
/// the job's id, display name, status and bare result. The body names the job
/// by its id only: the operation's display name already holds it.
fn starter_job_record(job: EndedStarterJob) -> meerkat_core::types::SystemNoticeMessage {
    use meerkat_core::types::{SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};
    SystemNoticeMessage::with_blocks(
        SystemNoticeKind::BackgroundJob,
        Some(format!(
            "Background job {} finished ({}):",
            job.job_id,
            job.status.as_str()
        )),
        vec![SystemNoticeBlock::BackgroundJob {
            job_id: job.job_id,
            display_name: Some(job.display_name),
            status: job.status,
            detail: Some(job.detail),
            persisted: true,
        }],
    )
}

async fn maybe_inject_feed_wake(
    driver: &crate::meerkat_machine::SharedDriver,
    feed: Option<&dyn meerkat_core::completion_feed::CompletionFeed>,
    observed_seq: &mut meerkat_core::completion_feed::CompletionSeq,
    last_injected_seq: &mut meerkat_core::completion_feed::CompletionSeq,
    epoch_cursor_state: Option<&meerkat_core::EpochCursorState>,
    ops_lifecycle: Option<&dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    authority_binding: &RuntimeLoopAuthorityBinding,
) -> FeedWakeOutcome {
    let Some(feed) = feed else {
        return FeedWakeOutcome::Noop;
    };
    let Some(registry) = ops_lifecycle else {
        tracing::warn!(
            "runtime loop refused completion feed wake without generated ops cursor authority"
        );
        return FeedWakeOutcome::StaleAuthority;
    };
    let batch = feed.list_since(*observed_seq);
    if let Some(gap) = batch.gap_after(*observed_seq) {
        tracing::error!(
            requested_after_seq = gap.requested_after_seq,
            dropped_through = gap.dropped_through,
            watermark = gap.watermark,
            "runtime loop refused to advance across a bounded completion-feed gap"
        );
        return FeedWakeOutcome::FeedGap(gap);
    }

    // A completion the owner's own turn already applied (AgentApplied is
    // advanced only after its boundary put the notice into the model's
    // context) is delivered: waking the idle owner for it again would run an
    // empty resume and retire the executor for nothing.
    let agent_applied = match registry
        .completion_cursor(meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied)
    {
        Ok(cursor) => cursor.unwrap_or(0),
        Err(err) => {
            tracing::warn!(
                error = %err,
                "runtime loop refused completion feed wake from poisoned agent cursor authority"
            );
            return FeedWakeOutcome::StaleAuthority;
        }
    };
    let delivered_through = (*last_injected_seq).max(agent_applied);
    let has_new_wake_completion =
        match batch_has_generated_wake_completion(&batch, delivered_through, registry) {
            Ok(has_wake_completion) => has_wake_completion,
            Err(outcome) => return outcome,
        };

    let Ok(_authority_guard) = authority_binding
        .lock_current_driver_authority(driver, "runtime loop feed wake")
        .await
    else {
        return FeedWakeOutcome::StaleAuthority;
    };

    if !has_new_wake_completion {
        // No generated wake-worthy completions: advance to prevent hot-spin
        // on observe-only entries. RuntimeInjected records that a one-shot
        // continuation was accepted; AgentApplied may lag while that accepted
        // continuation performs its own boundary-level delivery retry.
        let advanced = match advance_runtime_completion_cursor(
            Some(registry),
            meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeObserved,
            batch.watermark,
            epoch_cursor_state,
        ) {
            Ok(cursor) => cursor,
            Err(outcome) => return outcome,
        };
        *observed_seq = advanced;
        return FeedWakeOutcome::Noop;
    }

    // Verify quiescence before injecting.
    let d = driver.lock().await;
    if !d.is_quiescent_for_detached_wake() {
        // Non-quiescent: do NOT advance observed_seq. The completion
        // stays visible for the next wake so it's not permanently lost.
        // This is a HOLD, not a caught-up cursor: re-arming the idle wake
        // instantly at the unchanged cursor spins (2026-07
        // "meerkat-machine-cleanup" incident), so the caller must re-arm
        // edge-triggered past this batch plus a bounded re-poll for the
        // quiescence flip.
        return FeedWakeOutcome::NoopHeld(FeedWakeHold {
            reason: FeedWakeHoldReason::NonQuiescent,
            held_watermark: batch.watermark,
        });
    }
    drop(d);

    // Background jobs the session's own agent started give the idle agent
    // one turn that carries each one's result; every other wake-worthy
    // completion keeps the ordinary continuation, which starts no turn of its
    // own. Admission gives the turn only while no turn is active (a refusal
    // leaves the completions visible for the next wake), bounds a chain of
    // such turns and withholds the turn past the bound.
    //
    // A starter whose run holds retained work (a governed run) is never given
    // its turn by a continuation, which carries no work authority: its end is
    // handed to the retained-work carrier, and the turn is asked as a resume
    // of exactly that work.
    let ended = batch_ended_starter_jobs(&batch, delivered_through, registry);
    // How far the wake's cursors move: the whole batch, or, when one
    // retained end was handed over, through that end only.
    let mut advance_to = batch.watermark;
    let injection_succeeded = if ended.iter().any(|job| job.retained_work.is_some()) {
        let carrier = authority_binding
            .machine
            .upgrade()
            .and_then(|machine| machine.starter_job_end_carrier());
        match hand_over_retained_starter_job_end(
            driver,
            ended,
            carrier,
            &authority_binding.session_id,
        )
        .await
        {
            RetainedHandOver::Through(seq) => {
                advance_to = seq;
                true
            }
            RetainedHandOver::AskAgain => false,
            RetainedHandOver::Ordinary(admitted) => admitted,
        }
    } else {
        let mut records = ended.into_iter().map(starter_job_record);
        let input = crate::input::Input::Continuation(match records.next() {
            Some(first) => {
                crate::input::ContinuationInput::starter_job_ended(first, records.collect())
            }
            None => crate::input::ContinuationInput::detached_background_op_completed(),
        });
        let mut d = driver.lock().await;
        let accepted = d.as_driver_mut().accept_input(input).await.is_ok();
        drop(d);
        accepted
    };

    match DetachedWakeCursorPlan::from_injection(injection_succeeded) {
        DetachedWakeCursorPlan::LeaveVisibleForRetry => {
            // Injection failed: do NOT advance either cursor. Mirror the
            // non-quiescent branch above and leave the completion visible so
            // the next wake re-presents it for retry instead of laundering the
            // failed injection into a watermark advance that hides the
            // completion. Held, not caught up: the failure cause is external,
            // so the caller retries on a bounded re-poll ladder rather than
            // re-arming instantly at the same cursor (2026-07 hot-spin
            // incident).
            FeedWakeOutcome::NoopHeld(FeedWakeHold {
                reason: FeedWakeHoldReason::InjectionFailed,
                held_watermark: batch.watermark,
            })
        }
        DetachedWakeCursorPlan::AdvanceInjectedAndObserved => {
            // Injection succeeded: advance both the injected and observed
            // cursors so the completion is recorded as delivered and the loop
            // does not hot-spin on it.
            let injected = match advance_runtime_completion_cursor(
                Some(registry),
                meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeInjected,
                advance_to,
                epoch_cursor_state,
            ) {
                Ok(cursor) => cursor,
                Err(outcome) => return outcome,
            };
            *last_injected_seq = injected;
            let observed = match advance_runtime_completion_cursor(
                Some(registry),
                meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeObserved,
                advance_to,
                epoch_cursor_state,
            ) {
                Ok(cursor) => cursor,
                Err(outcome) => return outcome,
            };
            *observed_seq = observed;
            FeedWakeOutcome::Injected
        }
    }
}

/// What the runtime loop should do with the backlog after a batch failed
/// terminally and its surviving members were rolled back to their lanes.
enum FailedBatchBacklogOutcome {
    /// Keep draining. Two producers reach this, and they differ:
    ///
    /// - Other queued work exists, so the failed batch was deferred behind
    ///   the backlog and that other work runs before the failed payload is
    ///   retried.
    /// - The failed batch is the ONLY queued work, so nothing was deferred
    ///   (there is no backlog to defer behind) and the failed payload itself
    ///   is what runs next, immediately. Parking here is what left members
    ///   disarmed; the machine's stage-attempt budget is what bounds it.
    ///
    /// Both mean "do not park", which is the decision the caller acts on.
    ContinueProcessing,
    /// Machine-owned lane truth holds no queued work at all, so there is
    /// nothing left for anyone to come back for and parking is honest.
    ///
    /// Parking while a lane still holds work is the general form of the
    /// disarmed-member defect: "queued work exists" and "no wake pending"
    /// true at the same time.
    Park,
    /// Deferring the batch hit a genuine projection invariant break. The loop
    /// was stopped through the canonical executor-stop path (a silent return
    /// here strands the backlog behind a dropped wake); the payload is the
    /// stop path's should_stop verdict.
    Stopped(bool),
}

/// Canonical post-failure backlog handling for a terminally failed batch.
///
/// The machine's failure realization may have resolved individual batch
/// members past the queued world: its staged rollback resolution ends a
/// member at the attempt cap (`ResolveStagedRollbackMaxAttemptsExhausted`)
/// or for a stop of the member's run (`ResolveStagedRollbackRunStopped`),
/// and boundary-applied members sit in no lane. The defer sweep is total
/// over those through the machine's no-op arms:
/// `DeferInputBehindBacklogAlreadyResolved` while the member is still
/// tracked, and `DeferInputBehindBacklogEndedByStagedRollback` once a
/// persistent driver has archived an ended member with its receipt (the
/// machine answers from the record that resolution wrote for this run).
/// The arms for an exactly cancelled run and for a refused request cover
/// their archived members. So a defer error here is projection corruption,
/// never a machine-owned resolution.
///
/// Callers must drop any driver-authority guard before invoking this: a stop
/// hook may re-enter machine control, while required cleanup is handed off
/// only after the loop exits.
///
/// The park decision is derived from machine-owned lane truth and nothing
/// else. Returning work to a lane therefore owns its own re-arm: the loop
/// cannot park while the machine still holds selectable queued work, which is
/// a stronger guarantee than a re-arm flag a future rollback path could
/// forget to set.
async fn resolve_failed_batch_backlog(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    input_ids: &[InputId],
    cancelled_run_id: Option<&RunId>,
    handoff: &mut RuntimeLoopTerminalHandoff,
    turn_finalization_guard: Option<
        Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
    >,
) -> FailedBatchBacklogOutcome {
    let defer_error = {
        let mut d = driver.lock().await;
        if !d.has_queued_input_in_any_lane() {
            return FailedBatchBacklogOutcome::Park;
        }
        if !d.has_queued_input_outside(input_ids) {
            // The only queued work left is exactly what this failure rolled
            // back, and no wake producer will ask for it: wakes come from
            // ingress admission, attachment commit, the completion feed and
            // retire, and a rollback triggers none of them. Field evidence
            // (2026-08-12, production deployment): a rolled-back input sat queued
            // for 21 minutes with no attempts and no refusals until an app
            // restart re-armed the loop, while its sibling moved only because
            // unrelated ingress happened to wake the loop 288 seconds later.
            // Keep draining instead. There is nothing to defer behind an
            // empty backlog, and the machine's own stage-attempt budget bounds
            // the retry: the payload either succeeds or `ResolveStagedRollback`
            // terminalizes it as MaxAttemptsExhausted.
            return FailedBatchBacklogOutcome::ContinueProcessing;
        }
        d.defer_queued_inputs_behind_backlog(input_ids, cancelled_run_id)
            .err()
    };
    let Some(err) = defer_error else {
        return FailedBatchBacklogOutcome::ContinueProcessing;
    };
    tracing::error!(
        error = %err,
        "failed to defer failed input batch behind backlog"
    );
    let should_stop = stop_runtime_loop_executor_from_dsl_effect(
        driver,
        completions,
        executor,
        format!("failed to defer failed input batch behind backlog: {err}"),
        handoff,
        turn_finalization_guard,
    )
    .await;
    FailedBatchBacklogOutcome::Stopped(should_stop)
}

/// Process all queued inputs until the queue is empty.
#[allow(clippy::too_many_arguments)]
/// Resolve every durable Steer input that joined `run_id` at a cooperative
/// model boundary against its core delivery witness, before any terminal
/// realization of the run. The witness is final here: `apply` has returned, so
/// the run guard closed the run and every unapplied delivery is withdrawn.
///
/// Appends that survive in the run's image come back as `retained` (consumed
/// with the run); unapplied or discarded ones are already back at the head of
/// their lane for exactly one follow-up turn.
async fn resolve_live_boundary_joins_for_terminal(
    driver: &crate::meerkat_machine::SharedDriver,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    session_id: &meerkat_core::types::SessionId,
    run_id: &RunId,
) -> Result<crate::meerkat_machine::driver::LiveBoundaryJoinResolution, crate::RuntimeDriverError> {
    let resolution = driver
        .lock()
        .await
        .machine_resolve_live_boundary_joins_for_terminal(run_id)
        .await?;
    // The persistent driver has committed every requeue before returning.
    // Release its mutex before invoking actor publication. A publication
    // failure cannot reverse that truth or admit a second application.
    if !resolution.discarded.is_empty() {
        let discarded = meerkat_core::event::BoundaryAppendsDiscarded {
            session_id: session_id.clone(),
            run_id: run_id.clone(),
            input_ids: resolution.discarded.clone(),
        };
        if let Err(error) = executor
            .publish_boundary_appends_discarded(&discarded)
            .await
        {
            tracing::error!(%session_id, %run_id, %error,
                "durable boundary requeue committed but discard projection publication failed");
        }
    }
    Ok(resolution)
}

/// A run that ends without a committed boundary (failed or cancelled) still
/// consumes every Retained durable join: its append is in the image the
/// session keeps (an ephemeral session retains a failed run's transcript), so
/// requeueing it would deliver the same record twice. Each input is consumed
/// under the still-current run with its own checkpoint receipt and completion.
async fn consume_retained_live_boundary_joins_without_commit(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    run_id: &RunId,
    retained: &[InputId],
    owner_session_id: &meerkat_core::types::SessionId,
) -> Result<(), crate::RuntimeDriverError> {
    for input_id in retained {
        driver
            .lock()
            .await
            .machine_realize_retained_live_boundary_join_consumed(
                run_id,
                input_id,
                owner_session_id,
            )
            .await?;
        crate::meerkat_machine::MeerkatMachine::finalize_live_boundary_completion_owned(
            driver,
            completions,
            input_id.clone(),
            run_id.clone(),
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
            None,
        )
        .await?;
    }
    Ok(())
}

/// Reason carried by the runtime-terminal completion of a durable join that
/// a run-fenced Stop terminalized instead of requeueing.
const STOPPED_RUN_JOIN_REASON: &str = "durable steer cancelled with its stopped run";

/// Reason carried by the runtime-terminal completion of a kept retained-work
/// resume whose installed host answered definitely that it supplies no
/// controller for it any more, or did not answer within its budget. Fixed and
/// host-neutral, as for a refused resumed run.
const REFUSED_RETAINED_RESUME_REASON: &str = "the resume of retained work was refused";

/// Publish and resolve the runtime terminations of kept inputs the machine
/// ended as refused resumes (`settled`, each with the directed owner of its
/// carrier when it is directed), with `reason`, once the queue authority is
/// released, as an exact queued-input cancellation publishes its one. A
/// directed carrier goes through the executor's publication capability.
async fn publish_refused_retained_resumes(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &dyn meerkat_core::lifecycle::CoreExecutor,
    settled: &[(InputId, Option<InputId>)],
    reason: &str,
) -> Result<(), crate::RuntimeDriverError> {
    if settled.is_empty() {
        return Ok(());
    }
    let publication_handle = executor.publication_handle();
    for (input_id, directed_owner) in settled {
        crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
            driver,
            completions,
            publication_handle.as_deref(),
            std::slice::from_ref(input_id),
            directed_owner.as_ref(),
            reason,
            None,
        )
        .await?;
    }
    Ok(())
}

/// A run stopped by `StopCurrentRunForRun` never hands an unretained durable
/// join to a successor: the generated `RunStopped` arm terminalizes each one as
/// `Cancelled` before the run's own terminal realization, with the same
/// runless terminal carrier an exact queued-input cancellation commits, and its
/// waiter resolves before the run terminal publishes.
async fn cancel_stopped_live_boundary_joins(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    run_id: &RunId,
    stopped: &[InputId],
) -> Result<(), crate::RuntimeDriverError> {
    for input_id in stopped {
        {
            let mut driver = driver.lock().await;
            let prepared = driver.prepare_sole_runless_runtime_termination(
                input_id,
                STOPPED_RUN_JOIN_REASON.to_string(),
            )?;
            if prepared.is_directed() {
                driver.rollback_prepared_sole_runless_termination(prepared);
                return Err(crate::RuntimeDriverError::Internal(format!(
                    "stopped durable live-boundary input {input_id} carries a directed interaction terminal"
                )));
            }
            if let Err(error) = driver
                .machine_realize_stopped_live_boundary_join_cancelled(run_id, input_id)
                .await
            {
                driver.rollback_prepared_sole_runless_termination(prepared);
                return Err(error);
            }
            let _ = crate::meerkat_machine::driver::DriverEntry::commit_prepared_sole_runless_termination(prepared);
        }
        crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
            driver,
            completions,
            None,
            std::slice::from_ref(input_id),
            None,
            STOPPED_RUN_JOIN_REASON,
            None,
        )
        .await?;
    }
    Ok(())
}

/// What the resumed-run admission of one loop lap decided.
enum ResumedRunAdmissionLap {
    /// Begin the run: its admission let it continue.
    Resume(RunId),
    /// The run was settled without running: go round again.
    Again,
    /// Leave the loop with this wake decision.
    Exit(bool),
}

/// Ask the resumed-run admission bound to the session's registration about
/// the run its durable tail left open, before the run is begun again.
///
/// The loop holds neither queue authority nor the driver lock while it asks:
/// an admission may take its bounded attempts. A refused run is settled at
/// once, as a stop settles a run, without running. A marked run with no
/// input bound to it is settled the same way before anything is asked of it.
///
/// First, the run must be describable. A run whose first input is kept
/// governed work with no way back to its controller client (a governed
/// prompt whose client did not survive the store) can never resume: it is
/// settled as refused, instead of stopping the loop. A run with an input the
/// machine holds for its controller (a kept resume of retained work whose
/// host cannot say yet) waits, marked, with its inputs bound: the loop parks
/// and the controller re-ask brings it back, which releases the hold or ends
/// the run as refused. A governed run on a document that requires a
/// destination waits the same way until the registration owner binds its
/// destination again (the machine's `resumed_run_destination_attached`); the
/// owner's bind and the wake that follows it bring the loop back, and the
/// run then resumes under that destination. Its admission is not asked
/// before.
async fn admit_resumed_run(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    authority_binding: &RuntimeLoopAuthorityBinding,
    run_id: RunId,
) -> ResumedRunAdmissionLap {
    // The loop read the marked run under an earlier hold of this lock, and
    // another party may have settled or released the run since (a stop's
    // terminalization, a host's release). A run that is no longer the marked
    // one is not this lap's to settle or to ask about, and its empty bound
    // set would read as a mark with nothing to resume: the lap goes round,
    // and the next one reads what stands.
    //
    // A run whose stop was asked (a cancel it accepted before a store fence
    // gap suspended it, a stop or an interrupt of it at the fence, or one of
    // it while it was suspended or marked resumable) never resumes: it is
    // settled, its inputs abandoned as cancelled. The loop gets here only
    // once the session's store takes writes again.
    //
    // A marked run with no input bound to it has nothing to resume: the
    // machine does not begin it (its begin answers that nothing resumes), and
    // while its mark stands no queued input starts a run. It is settled here
    // too, so the mark clears and the queue behind it is served. The machine
    // owns the facts read here (the mark, the stop and the inputs bound to
    // the run) and the settlement applied.
    let settled_before_asking = {
        let d = driver.lock().await;
        if d.resumable_run_id().as_ref() != Some(&run_id) {
            return ResumedRunAdmissionLap::Again;
        }
        if d.resumable_run_stop_requested() {
            Some(UnresumedRun::Stopped)
        } else if d.resumed_run_bound_input_ids(&run_id).is_empty() {
            Some(UnresumedRun::NothingBound)
        } else {
            None
        }
    };
    if let Some(why) = settled_before_asking {
        return settle_unresumed_run(
            driver,
            completions,
            executor,
            authority_binding,
            &run_id,
            why,
        )
        .await;
    }
    let (lacks_controller, held, waits_for_destination) = {
        let d = driver.lock().await;
        (
            d.resumed_run_first_input_lacks_controller(&run_id),
            d.run_inputs_controller_held(&run_id),
            d.resumed_run_waits_for_destination(&run_id),
        )
    };
    if lacks_controller {
        return settle_refused_resumed_run(
            driver,
            completions,
            executor,
            authority_binding,
            &run_id,
            "its first input is kept governed work whose controller cannot be supplied again"
                .to_string(),
        )
        .await;
    }
    if held || waits_for_destination {
        return ResumedRunAdmissionLap::Exit(false);
    }
    // A kept run past its stop's max age is settled as expired before its
    // admission is asked: a run its admission could not decide, held across
    // laps, ends here once that age passes.
    if driver
        .lock()
        .await
        .resumable_run_stop_requeue_expired(&run_id, chrono::Utc::now())
    {
        return settle_unresumed_run(
            driver,
            completions,
            executor,
            authority_binding,
            &run_id,
            UnresumedRun::Expired,
        )
        .await;
    }
    let Some(machine) = authority_binding.machine.upgrade() else {
        return ResumedRunAdmissionLap::Exit(true);
    };
    let session_id = authority_binding.session_id.clone();
    let admission = machine.resumed_run_admission(&session_id).await;
    drop(machine);
    let Some(admission) = admission else {
        return ResumedRunAdmissionLap::Resume(run_id);
    };
    let request = {
        let d = driver.lock().await;
        let bound_input_ids = d.resumed_run_bound_input_ids(&run_id);
        let turn_tool_overlay = resumed_run_primitive(&d, &run_id, &bound_input_ids, true)
            .ok()
            .and_then(|primitive| {
                primitive
                    .turn_metadata()
                    .and_then(|metadata| metadata.turn_tool_overlay.clone())
            });
        crate::resumed_run_admission::ResumedRunAdmissionRequest::new(
            crate::identifiers::LogicalRuntimeId::for_session(&session_id),
            session_id.clone(),
            run_id.clone(),
            bound_input_ids,
        )
        .with_turn_tool_overlay(turn_tool_overlay)
    };
    match crate::resumed_run_admission::ask_resumed_run_admission(Some(&admission), &request).await
    {
        crate::resumed_run_admission::ResumedRunAdmissionVerdict::Continue => {
            // A run an earlier lap held because its admission could not
            // decide is released before it resumes.
            if let Err(error) = driver.lock().await.release_resumed_run_admission(&run_id) {
                tracing::error!(
                    session_id = %authority_binding.session_id,
                    %run_id,
                    %error,
                    "the resumed run's admission hold could not be released"
                );
                return ResumedRunAdmissionLap::Exit(true);
            }
            ResumedRunAdmissionLap::Resume(run_id)
        }
        crate::resumed_run_admission::ResumedRunAdmissionVerdict::Refused { detail } => {
            settle_refused_resumed_run(
                driver,
                completions,
                executor,
                authority_binding,
                &run_id,
                detail,
            )
            .await
        }
        crate::resumed_run_admission::ResumedRunAdmissionVerdict::Undecided { cause, detail } => {
            // Neither resumed nor settled: the run stays marked, its inputs
            // bound and none ended, and the machine holds it until a later
            // answer. The next wake of the loop, or the session's next
            // registration, asks again; nothing asks on a timer. The driver
            // notes the round, once the machine has accepted the hold, for a
            // host that reads the held run; the note keeps the reason cut at
            // its bound.
            let held = driver
                .lock()
                .await
                .hold_resumed_run_for_admission(&run_id, cause, &detail);
            match held {
                Ok(()) => {
                    tracing::warn!(
                        session_id = %authority_binding.session_id,
                        %run_id,
                        attempts = crate::resumed_run_admission::RESUMED_RUN_ADMISSION_ATTEMPTS,
                        %detail,
                        "the resumed run's admission could not decide; the run stays marked and \
                         is asked again at the next wake or registration"
                    );
                    ResumedRunAdmissionLap::Exit(false)
                }
                Err(error) => {
                    // The machine refuses the hold of a run no longer marked,
                    // or whose stop was asked meanwhile: the next lap settles
                    // or serves what it finds.
                    tracing::warn!(
                        session_id = %authority_binding.session_id,
                        %run_id,
                        %error,
                        "the resumed run's admission could not decide, and the run can no longer \
                         be held; the loop goes round again"
                    );
                    ResumedRunAdmissionLap::Again
                }
            }
        }
    }
}

/// Settle a resumed run its admission refused. The machine clears the run's
/// mark, records its terminal and abandons its bound inputs as refused
/// resumes; the loop fails their waiters, owes the runless terminal and
/// drains any directed terminal outbox the settlement staged. The run never
/// begins again.
async fn settle_refused_resumed_run(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    authority_binding: &RuntimeLoopAuthorityBinding,
    run_id: &RunId,
    detail: String,
) -> ResumedRunAdmissionLap {
    settle_unresumed_run(
        driver,
        completions,
        executor,
        authority_binding,
        run_id,
        UnresumedRun::Refused { detail },
    )
    .await
}

/// The fixed, host-neutral reason the cross-runtime terminal of a run marked
/// resumable that is settled because its stop was asked carries.
pub(crate) const STOPPED_RESUMABLE_RUN_TERMINATION_REASON: &str = "the suspended run was stopped";

/// Why a run marked resumable is settled without resuming.
enum UnresumedRun {
    /// Its resume was refused; `detail` says why.
    Refused { detail: String },
    /// Its stop was asked: a cancel it accepted before a store fence gap
    /// suspended it, a stop or an interrupt of it at the fence, or one of it
    /// while it was marked resumable (suspended by the gap, or left open by
    /// a restart).
    Stopped,
    /// The graceful stop that kept it open outlived its max age: checked
    /// before each admission ask, so a run its admission could not decide
    /// ends here once that age passes.
    Expired,
    /// No input is bound to it: nothing refused it and nothing stopped it,
    /// but there is nothing to resume. Its settlement is recorded with the
    /// refused resume's existing reason and cause; the log line says which
    /// of the two it was.
    NothingBound,
}

impl UnresumedRun {
    fn abandon_reason(&self) -> crate::input_state::InputAbandonReason {
        match self {
            Self::Refused { .. } | Self::NothingBound => {
                crate::input_state::InputAbandonReason::ResumeRefused
            }
            Self::Stopped => crate::input_state::InputAbandonReason::Cancelled,
            Self::Expired => crate::input_state::InputAbandonReason::RequeueExpired,
        }
    }

    /// The fixed, host-neutral reason the cross-runtime terminal carries; a
    /// refusal's detail is logged and stays out of it.
    fn termination_reason(&self) -> &'static str {
        match self {
            Self::Refused { .. } | Self::NothingBound => "the resumed run was refused",
            Self::Stopped => STOPPED_RESUMABLE_RUN_TERMINATION_REASON,
            Self::Expired => crate::meerkat_machine::EXPIRED_KEPT_RUN_TERMINATION_REASON,
        }
    }

    /// What the settled inputs' local waiters are told.
    fn waiter_reason(&self) -> String {
        match self {
            Self::Refused { detail } => format!("the resumed run was refused: {detail}"),
            Self::Stopped => "the suspended run was stopped before it resumed".to_string(),
            Self::Expired => {
                "the kept run outlived its stop's max age and was settled instead of resumed"
                    .to_string()
            }
            Self::NothingBound => {
                "the run marked resumable had no bound input and was settled".to_string()
            }
        }
    }
}

/// Settle a run marked resumable without resuming it, for `why`. The machine
/// clears the run's mark, records its terminal and abandons its bound inputs
/// (as refused resumes, or as cancelled); the loop fails their waiters, owes
/// the runless terminal and drains any directed terminal outbox the
/// settlement staged. The run never begins again.
async fn settle_unresumed_run(
    driver: &crate::meerkat_machine::SharedDriver,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    authority_binding: &RuntimeLoopAuthorityBinding,
    run_id: &RunId,
    why: UnresumedRun,
) -> ResumedRunAdmissionLap {
    // The settlement writes, so it needs the session store's fence: when
    // the fence reads closed (it closed again since the lap read it open, or
    // a controller re-ask settles a refused run during a gap), nothing is
    // changed, and a fence wait (`wait_out_store_fence_gap`, with no guard
    // held) comes before the next settlement: the controller re-ask waits
    // before it goes round, and after the resumable block the next lap waits
    // at the block's own fence check. So the settlement never meets the gap
    // and the loop never spins through it.
    if authority_binding.store_fence_gap() {
        return ResumedRunAdmissionLap::Again;
    }
    let mut runless_terminal = authority_binding.runless_terminal_announcement();
    let queue_authority_guard = match authority_binding
        .lock_current_queue_driver_authority(driver, "unresumed run settlement")
        .await
    {
        Ok(guard) => guard,
        Err(_) => return ResumedRunAdmissionLap::Exit(true),
    };
    // The facts the settlement stands on are read again here, and the
    // settlement is applied, under one hold of the driver lock: a stop's
    // terminalization settles a marked run under that lock alone, so a
    // separate hold for each step would leave the same gap open.
    let mut settling_driver = driver.lock().await;
    // Another party settled or released the run since the admission read it
    // marked. The machine refuses a settlement of a run that is not marked,
    // and a persistent driver answers that refusal by asking a cold reload
    // of the registration: nothing is attempted, and the lap goes round.
    if settling_driver.resumable_run_id().as_ref() != Some(run_id) {
        drop(settling_driver);
        drop(queue_authority_guard);
        tracing::info!(
            session_id = %authority_binding.session_id,
            %run_id,
            "the run is no longer the one marked resumable; nothing is settled"
        );
        return ResumedRunAdmissionLap::Again;
    }
    // A stop of the run is staged under the session mutation gate this
    // guard holds: one recorded since the admission read the run is read
    // here, and the run is settled as stopped, never as a refused resume
    // (the machine refuses that settlement of a stopped run) or as expired
    // (every settlement of a stopped run is a stop's).
    let stopped_since = matches!(
        why,
        UnresumedRun::Refused { .. } | UnresumedRun::Expired | UnresumedRun::NothingBound
    ) && settling_driver.resumable_run_stop_requested();
    // A run settled because nothing was bound to it is settled only while
    // that still holds: with an input bound since, the run is the
    // admission's to ask about again, and the lap goes round. A stop read
    // above comes first: a stopped run is settled as stopped whatever is
    // bound to it.
    if !stopped_since
        && matches!(why, UnresumedRun::NothingBound)
        && !settling_driver
            .resumed_run_bound_input_ids(run_id)
            .is_empty()
    {
        drop(settling_driver);
        drop(queue_authority_guard);
        tracing::info!(
            session_id = %authority_binding.session_id,
            %run_id,
            "the run marked resumable has an input bound to it again; nothing is settled"
        );
        return ResumedRunAdmissionLap::Again;
    }
    // The run is settled from here on: the reason the lap came with is
    // logged now, after the reads that can still send the lap round.
    match &why {
        UnresumedRun::Refused { detail } => tracing::warn!(
            session_id = %authority_binding.session_id,
            %run_id,
            %detail,
            "the resumed run was refused; it is settled without running"
        ),
        UnresumedRun::Stopped => tracing::info!(
            session_id = %authority_binding.session_id,
            %run_id,
            "the suspended run was stopped; it is settled without resuming"
        ),
        UnresumedRun::Expired => tracing::info!(
            session_id = %authority_binding.session_id,
            %run_id,
            "a run a graceful stop kept open outlived the stop's max age; it is settled instead \
             of resumed"
        ),
        UnresumedRun::NothingBound => tracing::warn!(
            session_id = %authority_binding.session_id,
            %run_id,
            "a resumable mark with no bound input; it is settled without resuming (nothing \
             refused the run: there was nothing to resume)"
        ),
    }
    let why = if stopped_since {
        tracing::info!(
            session_id = %authority_binding.session_id,
            %run_id,
            "the run was stopped before its settlement without a resume was made; it is settled \
             as stopped"
        );
        UnresumedRun::Stopped
    } else {
        why
    };
    // The kept inputs get the runtime-termination carrier in the same
    // commit; the drain below publishes a directed caller's terminal, and
    // the run's own terminal is published once the queue authority is
    // released.
    let settled = settling_driver
        .settle_resumable_run_with_terminals(run_id, why.abandon_reason(), why.termination_reason())
        .await;
    drop(settling_driver);
    let (abandoned, settled_terminal) = match settled {
        Ok(settled) => (settled.abandoned, settled.terminal),
        Err(error) => {
            drop(queue_authority_guard);
            // A settlement whose write met a new store fence gap goes round
            // again, and the lap waits for the fence. That settles it again
            // only where the failed write left the driver usable: a
            // persistent driver with durability health has marked the
            // registration for a reload, so the next lap's authority lock
            // refuses and the loop ends, and the reload loses the run's
            // in-memory stop intent (the accepted residual of a fence that
            // closes during this write).
            if authority_binding.store_fence_gap() {
                tracing::warn!(
                    %run_id,
                    %error,
                    "the settlement of a run marked resumable met a store fence gap; it is \
                     settled once the fence is back"
                );
                return ResumedRunAdmissionLap::Again;
            }
            tracing::error!(%run_id, %error, "failed to settle a run marked resumable");
            return ResumedRunAdmissionLap::Exit(true);
        }
    };
    if !abandoned.is_empty() {
        runless_terminal.owe();
    }
    if let Some(completions) = completions {
        let mut completions = completions.lock().await;
        fail_completion_waiters(&mut completions, &abandoned, why.waiter_reason());
    }
    authority_binding.release_ended_run_tool_markers(run_id);
    authority_binding.owe_ended_run_evidence(run_id).await;
    // The settled run never resumes, so its provisional tail is repaired as
    // an interrupted run, after the abandonment committed: its rows stay in
    // the transcript, and the session layer resynchronizes the seeded actor
    // from the repaired boundary at its next step. A tail the repair leaves
    // standing would refuse the next run's first round commit, so then the
    // session reloads at once, before any run, and the lap exits. The reload
    // is required before the gate is released: a host's settle waits for
    // this gate to read the settlement, and must find the registration
    // degraded, never the run settled while its tail stands.
    let reload = driver
        .lock()
        .await
        .repair_settled_run_tail(&authority_binding.session_id, run_id)
        .await;
    if reload {
        authority_binding
            .require_session_durability_reload(
                "settled_resumable_run_tail_repair",
                format!("settled run {run_id}'s provisional tail still stands"),
            )
            .await;
    }
    drop(queue_authority_guard);
    if let Some(terminal) = settled_terminal.as_ref() {
        crate::control_plane::publish_settled_run_terminal(
            executor.publication_handle().as_deref(),
            terminal,
        )
        .await;
    }
    if reload {
        return ResumedRunAdmissionLap::Exit(true);
    }
    if !abandoned.is_empty()
        && drain_recovered_interaction_terminal_outboxes_until_clear(
            driver,
            completions,
            executor,
            authority_binding,
            true,
            RuntimeProjectionRecoveryAuthority::RuntimeLoop,
        )
        .await
    {
        return ResumedRunAdmissionLap::Exit(true);
    }
    ResumedRunAdmissionLap::Again
}

/// How the loop realized an `apply` that answered with a suspended run.
enum SuspendedRunRealization {
    /// The machine marked the run resumable, for `cause`; nothing else is
    /// realized.
    Suspended {
        cause: crate::meerkat_machine::dsl::RunSuspensionCause,
    },
    /// The machine refused the suspension: the run is cancelled as before.
    Refused,
    /// The loop lost its driver authority.
    Exit,
}

/// Realize an `apply` the executor answered with a suspended run, with no
/// terminal and no closing write, for one of two causes the machine tells
/// apart (`SuspendRunForStop`):
///
/// - a graceful requeue stop (the registration drains for an unregister that
///   requeues): the machine marks the run resumable, under driver authority
///   and before the stop's first input classification, so the stop keeps the
///   run's inputs bound to it with its requeue mark and the next start
///   resumes the run from its last committed round;
/// - a store fence gap (the session store's writer stayed stopped through the
///   run's whole dispatch wait, or a round commit's, and no other writer was
///   found, outside any unregister, or a stop asked of the run while its
///   writer was stopped): the machine marks the run resumable and returns
///   its turn to `Ready`, its inputs keep their run and their stage attempts,
///   their waiters are answered `RequeuedAcrossStop`, and this loop resumes
///   the run once the store's fence is restored, or settles it then, when
///   its stop was asked (a cancel it accepted before the gap stands as that
///   stop).
///
/// Nothing else is realized: no terminal, no input change, and the
/// provisional tail stays.
///
/// The machine refuses outside a requeue stop or a fence gap (a draining
/// registration suspends only for its stop), for a session without durable
/// rounds, while a live-boundary join is still published, for a run whose
/// turn already ended, or for a run that is not current; a suspension of
/// another run than this loop's is refused here. A refused suspension is
/// cancelled by the caller, as a hard cancel is: the run's inputs end
/// cancelled and its waiters and directed terminals resolve through that
/// realization. The agent already ended the turn without a terminal event,
/// so the session's event stream carries no run terminal for it; a refusal
/// is rare, since a suspension is asked only under a requeue stop or for a
/// fence gap on a persistent session, and the agent answers suspended only
/// for a run that takes round commits.
async fn realize_suspended_run(
    driver: &crate::meerkat_machine::SharedDriver,
    authority_binding: &RuntimeLoopAuthorityBinding,
    run_id: &RunId,
    suspended_run_id: &RunId,
) -> SuspendedRunRealization {
    if suspended_run_id != run_id {
        tracing::error!(
            %run_id,
            %suspended_run_id,
            "the executor answered a suspension of another run; this run is cancelled"
        );
        return SuspendedRunRealization::Refused;
    }
    let _authority_guard = match authority_binding
        .lock_current_driver_authority(driver, "runtime loop run suspension")
        .await
    {
        Ok(guard) => guard,
        Err(_) => return SuspendedRunRealization::Exit,
    };
    let mut d = driver.lock().await;
    // The run commits every round: only an agent whose run takes round
    // commits answers a suspension (a run without them ends cancelled at the
    // session task and never reaches here), and the runtime keeps them
    // durably only with a persistent driver.
    let durable_session = matches!(
        &*d,
        crate::meerkat_machine::driver::DriverEntry::Persistent(_)
    );
    // The loop asks the session for a suspension only for a requeue stop,
    // which drains the registration; a suspension outside an unregister is
    // the session store's fence gap.
    let cause = if d.registration_draining() {
        crate::meerkat_machine::dsl::RunSuspensionCause::RequeueStop
    } else {
        crate::meerkat_machine::dsl::RunSuspensionCause::FenceGap
    };
    match crate::meerkat_machine::driver::machine_suspend_run_for_stop(
        &mut d,
        run_id,
        durable_session,
        cause,
    ) {
        Ok(true) => {
            match cause {
                crate::meerkat_machine::dsl::RunSuspensionCause::RequeueStop => tracing::info!(
                    %run_id,
                    "the requeue stop suspended the run; the next start resumes it"
                ),
                crate::meerkat_machine::dsl::RunSuspensionCause::FenceGap => tracing::warn!(
                    %run_id,
                    "a store fence gap suspended the run; it resumes once the store's fence is \
                     restored"
                ),
            }
            SuspendedRunRealization::Suspended { cause }
        }
        Ok(false) => {
            tracing::warn!(
                %run_id,
                durable_session,
                ?cause,
                "the machine refused to suspend the run; it is cancelled"
            );
            SuspendedRunRealization::Refused
        }
        Err(error) => {
            tracing::error!(
                %run_id,
                %error,
                ?cause,
                "failed to suspend the run; it is cancelled"
            );
            SuspendedRunRealization::Refused
        }
    }
}

/// What the loop can say of the stage attempt of a run it dispatches. The
/// executor is told only whether a first dispatch can be shown
/// ([`StageAttemptStatement::first_dispatch`]); the loop logs which of the
/// three it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageAttemptStatement {
    /// The highest count the machine holds among the run's inputs, read
    /// after the stage that counted it.
    Counted(u32),
    /// The run is resumed: it is dispatched again without a new stage, from
    /// its provisional tail or, with no tail, from its inputs. The count its
    /// inputs kept would read as a first dispatch of inputs an earlier
    /// dispatch already held, so none is stated.
    ResumedRun,
    /// The count could not be read for every input of the run. The highest
    /// of the readable ones could be lower than the true one, so none is
    /// stated.
    CountNotRead,
}

impl StageAttemptStatement {
    fn of(
        d: &crate::meerkat_machine::driver::DriverEntry,
        input_ids: &[InputId],
        resumed_run: bool,
    ) -> Self {
        if resumed_run {
            return Self::ResumedRun;
        }
        let counts = input_ids
            .iter()
            .map(|input_id| {
                d.as_driver()
                    .stored_input_state(input_id)
                    .map(|stored| stored.seed.attempt_count)
            })
            .collect::<Option<Vec<u32>>>();
        match counts.and_then(|counts| counts.into_iter().max()) {
            Some(count) => Self::Counted(count),
            None => Self::CountNotRead,
        }
    }

    /// What the executor is told of a dispatch: a first dispatch is shown
    /// only by a count of one, for a primitive the loop staged
    /// (`staged_primitive`).
    fn first_dispatch(self, staged_primitive: bool) -> meerkat_core::lifecycle::RunFirstDispatch {
        use meerkat_core::lifecycle::RunFirstDispatch;
        match self {
            Self::Counted(1) if staged_primitive => RunFirstDispatch::Shown,
            Self::Counted(_) | Self::ResumedRun | Self::CountNotRead => RunFirstDispatch::NotShown,
        }
    }
}

/// What became of the loop's request to keep a resumed run for the next
/// start.
enum KeptResumedRun {
    /// The machine marked the run resumable; nothing else is realized.
    Kept,
    /// The machine refused: the run takes the failed-run route.
    /// `stop_requeues_queued_work` is whether the stop that stands requeues
    /// queued work for the next start, read under the lock the refusal was
    /// given under: under such a stop the failed run's inputs must end with
    /// the run, because one handed back to its lane would be kept without
    /// its run and run again from its beginning. Under every other stop,
    /// one that keeps a never-served registration's recovered inputs
    /// included, the route is unchanged.
    Refused { stop_requeues_queued_work: bool },
    /// The loop lost its driver authority, so nothing was asked. The
    /// failed-run route finds the same and answers the inputs' waiters.
    NotAsked,
}

/// Keep the still-current resumed run `run_id` for the next start, once the
/// teardown's unregister has begun: the machine's suspension for a requeue
/// stop (`SuspendRunForStop`), asked by the loop itself for a run whose
/// executor answered that the session is unavailable. The run stops being
/// current and is marked resumable, with no terminal and no input change, so
/// the stop that follows keeps its inputs bound to it with the stop's
/// requeue mark, and the next start resumes it from its last committed
/// round. The run's tail is left as it stands.
///
/// The machine refuses unless the registration drains for an unregister that
/// requeues (an unregister already in progress keeps its own disposition,
/// and a runtime without a persistence store stops), for a session that is
/// not durable, while a live-boundary join is still published, for a
/// retiring runtime, and for a run whose turn terminal is already published.
/// The caller then realizes the failure, and ends the run's inputs with the
/// run where the stop that stands requeues queued work
/// ([`KeptResumedRun::Refused`]).
async fn keep_resumed_run_for_the_next_start(
    driver: &crate::meerkat_machine::SharedDriver,
    authority_binding: &RuntimeLoopAuthorityBinding,
    run_id: &RunId,
) -> KeptResumedRun {
    let _authority_guard = match authority_binding
        .lock_current_driver_authority(driver, "runtime loop keeps a resumed run")
        .await
    {
        Ok(guard) => guard,
        Err(_) => return KeptResumedRun::NotAsked,
    };
    let mut d = driver.lock().await;
    let durable_session = matches!(
        &*d,
        crate::meerkat_machine::driver::DriverEntry::Persistent(_)
    );
    match crate::meerkat_machine::driver::machine_suspend_run_for_stop(
        &mut d,
        run_id,
        durable_session,
        crate::meerkat_machine::dsl::RunSuspensionCause::RequeueStop,
    ) {
        Ok(true) => {
            tracing::warn!(
                %run_id,
                "the session is unavailable to the resumed run; the run is kept and the next \
                 start resumes it"
            );
            KeptResumedRun::Kept
        }
        Ok(false) => {
            let stop_requeues_queued_work = d.stop_requeues_queued_work();
            tracing::warn!(
                %run_id,
                durable_session,
                stop_requeues_queued_work,
                "the machine refused to keep the resumed run whose session is unavailable; the \
                 run ends with the teardown"
            );
            KeptResumedRun::Refused {
                stop_requeues_queued_work,
            }
        }
        Err(error) => {
            let stop_requeues_queued_work = d.stop_requeues_queued_work();
            tracing::error!(
                %run_id,
                %error,
                stop_requeues_queued_work,
                "failed to keep the resumed run whose session is unavailable; the run ends \
                 with the teardown"
            );
            KeptResumedRun::Refused {
                stop_requeues_queued_work,
            }
        }
    }
}

/// The run primitive of a resumed run: its bound inputs, hydrated from the
/// ledger and merged exactly as an ordinary run merges its batch, dispatched
/// under the run's original id.
///
/// A run that resumes from its provisional tail (`from_tail`) is dispatched
/// with the `ResumeRun` kind, stamped only on this dispatched primitive,
/// never on an input: the session layer then re-enters the run from its
/// cursor and appends none of the inputs again. A run without a tail (a
/// store fence gap suspended it before its first round commit) keeps its
/// batch's own kind: the session layer starts it again from its inputs, as
/// at its first start.
/// Append the request-only contexts the staged rows hold from their
/// admissions (a scheduled event's wake facts) to the turn's appended
/// request contexts: each distinct value once, after what the inputs
/// themselves project, in the order given. The appended slot accumulates, so
/// several contexts in one batch never conflict.
fn append_admitted_turn_contexts(
    metadata: &mut meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
    contexts: Vec<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
) {
    for context in contexts {
        if !metadata.transient_turn_context_appends.contains(&context) {
            metadata.transient_turn_context_appends.push(context);
        }
    }
}

fn resumed_run_primitive(
    d: &crate::meerkat_machine::driver::DriverEntry,
    run_id: &RunId,
    input_ids: &[InputId],
    from_tail: bool,
) -> Result<RunPrimitive, String> {
    let staged_inputs = d
        .hydrate_resumed_run_inputs(run_id, input_ids)
        .map_err(|error| format!("resumed run batch hydration failed: {error}"))?;
    let staged_ids: Vec<InputId> = staged_inputs.iter().map(|(id, _)| id.clone()).collect();
    // The inputs' own semantics, as an ordinary batch has them. One request
    // shape may differ from the run's original rounds: when the original run
    // was a fresh steer batch, its start appended the steer content as
    // conversation rows (the ordinary dequeue normalizes such a batch to
    // queue handling), and the resumed rounds also carry that content as
    // transient request context. Normalizing here instead would drop the
    // context of a run a steer pre-bound, whose rounds only ever saw it as
    // context, and nothing durable tells the two starts apart.
    let semantics = crate::meerkat_machine::machine_batch_runtime_semantics(d, &staged_ids)
        .ok_or_else(|| {
            "runtime-stamped execution kind missing for one or more resumed inputs".to_string()
        })?;
    let projections = crate::meerkat_machine::machine_batch_primitive_projections(
        d,
        &staged_inputs,
    )
    .ok_or_else(|| {
        "runtime-stamped primitive projection missing for one or more resumed inputs".to_string()
    })?;
    let boundary = semantics
        .first()
        .map(|semantics| semantics.boundary)
        .ok_or_else(|| "runtime-stamped boundary missing for the resumed inputs".to_string())?;
    let mut primitive = try_projected_inputs_to_primitive_with_boundary(
        &staged_inputs,
        &projections,
        boundary,
        &semantics,
    )
    .map_err(|conflict| format!("resumed run turn-metadata merge conflict: {conflict}"))?;
    let work_authorization = d
        .batch_work_authorization(run_id, &staged_ids)
        .map_err(|_| {
            "retained native work attribution is unavailable for the resumed run".to_string()
        })?;
    let RunPrimitive::StagedInput(staged) = &mut primitive else {
        return Err(
            "a resumed run's primitive carries no turn metadata to mark it resumed".to_string(),
        );
    };
    let metadata = staged.turn_metadata.get_or_insert_with(Default::default);
    metadata.work_authorization = work_authorization;
    // Request-only context lives only with the admission that carried it: a
    // resumed run carries none, even while this process still holds the
    // input, so it recalls nothing rather than replay a stale value.
    metadata.request_only_context.clear();
    // What an admission handed the runtime beside its input is the row's
    // own, kept while the input is not terminal: a resumed run reads it
    // again, as its first start did.
    append_admitted_turn_contexts(metadata, d.batch_admitted_turn_contexts(&staged_ids));
    if from_tail {
        mark_dispatch_resumed_from_tail(&mut primitive);
    }
    Ok(primitive)
}

/// Mark the primitive of a run that resumes from its provisional tail as the
/// run's resumed dispatch. `primitive` is built from the recorded semantics
/// of the run's bound inputs, so it still has the kind the run started with
/// and the apply intent of a terminal peer response among them.
///
/// The dispatch kind becomes `ResumeRun`.
///
/// A terminal peer response's apply intent, "append the notice and run", is
/// the content turn's that the response started: that turn appended the
/// notice, the run's tail holds it, and a resumed dispatch appends nothing.
/// So where the recorded kind is the content turn, the intent is carried out
/// and the resumed dispatch does not carry it. The intent's own check is a
/// first dispatch's (one notice, at a run start, as a content turn): a
/// resumed dispatch is no content turn, and it lists every input the run
/// bound since, a steer a committed round applied among them, so that check
/// would refuse the resumed run of every terminal peer response. A recorded
/// kind other than the content turn keeps the intent, and the turn-state
/// preparation refuses that resumed dispatch as it refuses a first dispatch
/// of that kind.
fn mark_dispatch_resumed_from_tail(primitive: &mut RunPrimitive) {
    let RunPrimitive::StagedInput(staged) = primitive else {
        return;
    };
    let metadata = staged.turn_metadata.get_or_insert_with(Default::default);
    if metadata.execution_kind == Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn) {
        metadata.peer_response_terminal_apply_intent = None;
    }
    metadata.execution_kind = Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun);
}

#[derive(Debug, thiserror::Error)]
enum InterruptedNoticeHold {
    #[error("attachment is handing its interrupted process notices to the loop")]
    Publishing,
    #[error(transparent)]
    Evidence(meerkat_core::tool_process::InterruptedToolEvidenceError),
    #[error("executor has no transcript notice writer")]
    MissingWriter,
    #[error("interrupted process notice could not be recorded: {0}")]
    Append(CoreExecutorError),
}

async fn process_queue(
    driver: &crate::meerkat_machine::SharedDriver,
    executor: &mut dyn meerkat_core::lifecycle::CoreExecutor,
    effect_rx: &mut tokio::sync::mpsc::Receiver<crate::effect::RuntimeEffect>,
    completions: Option<&crate::meerkat_machine::SharedCompletionRegistry>,
    authority_binding: &RuntimeLoopAuthorityBinding,
    teardown_slot: &std::sync::Arc<RuntimeLoopTeardownSlot>,
    handoff: &mut RuntimeLoopTerminalHandoff,
) -> bool {
    let post_commit_hooks = authority_binding.post_commit_hooks().await;
    let mut notice_retry = FEED_HOLD_REPOLL_BASE;
    'lap: loop {
        // Each run iteration ends with its run recorded (or never started).
        let _run_settlement = authority_binding.run_settlement_publication();
        let turn_finalization_guard = match executor.turn_finalization_boundary_handle() {
            Some(boundary) => match boundary.acquire().await {
                Ok(guard) => Some(guard),
                Err(error) => {
                    tracing::error!(
                        %error,
                        "failed to acquire runtime turn-finalization boundary"
                    );
                    return true;
                }
            },
            None => None,
        };
        let effect_authority_guard = match authority_binding
            .lock_current_driver_authority(driver, "runtime loop executor effects")
            .await
        {
            Ok(guard) => guard,
            Err(_) => return true,
        };
        match crate::control_plane::drain_ready_executor_effects(executor, effect_rx).await {
            Ok(crate::control_plane::EffectDrainOutcome::StopEffectPending(effect)) => {
                // The drain never applies stops: realize it here after the
                // authority guard is released. Required cleanup remains a
                // post-loop external handoff.
                drop(effect_authority_guard);
                return apply_runtime_loop_effect_and_record_handoff(
                    driver,
                    completions,
                    executor,
                    effect,
                    handoff,
                    turn_finalization_guard,
                )
                .await;
            }
            Ok(crate::control_plane::EffectDrainOutcome::Empty) => {}
            Ok(crate::control_plane::EffectDrainOutcome::ChannelClosed) => {
                // The effect sender was dropped: the control plane is gone.
                // Closure is NOT an applied stop — route through the canonical
                // stop/terminalize path so the DSL executor-exit, durable
                // stopped truth, and completion waiters cannot split before the
                // loop exits.
                drop(effect_authority_guard);
                return stop_runtime_loop_executor_from_dsl_effect(
                    driver,
                    completions,
                    executor,
                    "runtime effect channel closed".to_string(),
                    handoff,
                    turn_finalization_guard,
                )
                .await;
            }
            Err(error) => {
                tracing::error!(
                    error = %error,
                    "failed to drain runtime executor effect"
                );
                return true;
            }
        }
        drop(effect_authority_guard);

        // Stop ownership is installed before its worker enqueues the executor
        // effect. If that coordinator is already active, yield to the outer
        // biased select instead of admitting queued ordinary work in the gap
        // between the two operations.
        match authority_binding
            .runtime_stop_cleanup_in_progress(driver)
            .await
        {
            Ok(true) => return false,
            Ok(false) => {}
            Err(_) => return true,
        }

        // A kept resume of retained work lost its controller client in the
        // store. Ask its host for it again before anything else this lap
        // plans: a row the machine does not hold yet at once, the held rows
        // once per pause. A definite refusal, or a held row out of budget,
        // ends the row as a refused resume (or settles the run marked
        // resumable that it is bound to); a row the host cannot answer for
        // yet is held, with its attempts, and later work goes first. A
        // registration that drains for its unregister asks nothing: what it
        // keeps, the next registration asks about again. It holds each such
        // row the machine does not hold yet instead, without asking, so no
        // batch selects one.
        let (draining, ask_due) = {
            let d = driver.lock().await;
            if d.registration_draining() {
                (true, d.has_unheld_kept_resume_without_client())
            } else {
                (
                    false,
                    d.kept_resume_controller_ask_due(meerkat_core::time_compat::Instant::now()),
                )
            }
        };
        if draining && ask_due {
            let queue_authority_guard = match authority_binding
                .lock_current_queue_driver_authority(driver, "kept resume controller hold")
                .await
            {
                Ok(guard) => guard,
                Err(_) => return true,
            };
            let held = driver
                .lock()
                .await
                .hold_kept_resumes_without_client(meerkat_core::time_compat::Instant::now());
            drop(queue_authority_guard);
            match held {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => {
                    let reason = format!(
                        "a draining registration could not hold its kept retained-work resumes: \
                         {error}"
                    );
                    tracing::error!(%error, "failed closed holding kept resumes while draining");
                    return stop_runtime_loop_executor_from_dsl_effect(
                        driver,
                        completions,
                        executor,
                        reason,
                        handoff,
                        turn_finalization_guard,
                    )
                    .await;
                }
            }
        } else if ask_due {
            let mut refused_terminals = authority_binding.runless_terminal_announcement();
            let queue_authority_guard = match authority_binding
                .lock_current_queue_driver_authority(driver, "kept resume controller re-ask")
                .await
            {
                Ok(guard) => guard,
                Err(_) => return true,
            };
            match authority_binding
                .runtime_stop_cleanup_in_progress(driver)
                .await
            {
                Ok(true) => {
                    drop(queue_authority_guard);
                    return false;
                }
                Ok(false) => {}
                Err(_) => return true,
            }
            let asked = driver
                .lock()
                .await
                .ask_kept_resume_controllers(meerkat_core::time_compat::Instant::now());
            let asks = match asked {
                Ok(asks) => asks,
                Err(error) => {
                    drop(queue_authority_guard);
                    let reason = format!(
                        "the controller re-ask of kept retained-work resumes failed: {error}"
                    );
                    tracing::error!(%error, "failed closed asking for kept resume controllers");
                    return stop_runtime_loop_executor_from_dsl_effect(
                        driver,
                        completions,
                        executor,
                        reason,
                        handoff,
                        turn_finalization_guard,
                    )
                    .await;
                }
            };
            // Ended under the queue authority, each in its own durable
            // commit; published once that authority is released.
            let ended = if asks.refused.is_empty() {
                crate::meerkat_machine::SettledRefusedResumes::default()
            } else {
                driver
                    .lock()
                    .await
                    .settle_refused_queued_resumes(
                        &asks.refused,
                        REFUSED_RETAINED_RESUME_REASON,
                        || refused_terminals.owe(),
                    )
                    .await
            };
            // Kept governed work whose host supplies no controller client
            // again ends as before the host was asked: with the kept-governed
            // termination reason.
            let ended_kept = if asks.refused_kept.is_empty() {
                crate::meerkat_machine::SettledRefusedResumes::default()
            } else {
                driver
                    .lock()
                    .await
                    .settle_refused_queued_resumes(
                        &asks.refused_kept,
                        crate::meerkat_machine::KEPT_GOVERNED_INPUT_TERMINATION_REASON,
                        || refused_terminals.owe(),
                    )
                    .await
            };
            drop(queue_authority_guard);
            let published = publish_refused_retained_resumes(
                driver,
                completions,
                &*executor,
                &ended.settled,
                REFUSED_RETAINED_RESUME_REASON,
            )
            .await;
            let published_kept = publish_refused_retained_resumes(
                driver,
                completions,
                &*executor,
                &ended_kept.settled,
                crate::meerkat_machine::KEPT_GOVERNED_INPUT_TERMINATION_REASON,
            )
            .await;
            refused_terminals.release();
            if let Some(error) = ended
                .failure
                .or(published.err())
                .or(ended_kept.failure)
                .or(published_kept.err())
            {
                let reason = format!("refused kept inputs could not be settled: {error}");
                tracing::error!(%error, "failed closed settling refused kept inputs");
                if let Some(completions) = completions {
                    let mut completions = completions.lock().await;
                    fail_completion_waiters(&mut completions, &asks.refused, reason.clone());
                    fail_completion_waiters(&mut completions, &asks.refused_kept, reason.clone());
                }
                return stop_runtime_loop_executor_from_dsl_effect(
                    driver,
                    completions,
                    executor,
                    reason,
                    handoff,
                    turn_finalization_guard,
                )
                .await;
            }
            let refused_run = match (asks.refused_run.clone(), asks.refused_kept_run.clone()) {
                (Some(run_id), _) => Some((
                    run_id,
                    "its host supplied no controller for the retained work an input of the run \
                     resumes",
                )),
                (None, Some(run_id)) => Some((
                    run_id,
                    "its first input is kept governed work whose controller cannot be supplied \
                     again",
                )),
                (None, None) => None,
            };
            if let Some((run_id, detail)) = refused_run {
                match settle_refused_resumed_run(
                    driver,
                    completions,
                    executor,
                    authority_binding,
                    &run_id,
                    detail.to_string(),
                )
                .await
                {
                    ResumedRunAdmissionLap::Again | ResumedRunAdmissionLap::Resume(_) => {
                        // A settlement that met a store fence gap answered
                        // `Again` with nothing changed, and this branch asks
                        // the refused row again at the next lap: wait for the
                        // fence first, with no guard held, as the resumable
                        // block below does, so the re-ask does not spin
                        // through the gap.
                        if let Some(fence) = authority_binding.store_self_fence()
                            && !fence.lost()
                            && !fence.window().is_open()
                        {
                            drop(turn_finalization_guard);
                            wait_out_store_fence_gap(fence.as_ref()).await;
                        }
                        continue;
                    }
                    ResumedRunAdmissionLap::Exit(wake) => return wake,
                }
            }
            if asks.changed_plan(ended.settled.len() + ended_kept.settled.len()) {
                continue;
            }
        }

        // A run the durable session left open resumes ahead of everything
        // else this lap would do. While it is marked no other run can start,
        // and nothing may be appended to the transcript its actor was seeded
        // from before the run re-enters: the notices below wait for it.
        let (resumable_run_id, draining) = {
            let d = driver.lock().await;
            (d.resumable_run_id(), d.registration_draining())
        };
        // A run marked while the registration drains (a requeue stop that
        // suspended it, or kept it) is the next start's to resume, never this
        // stopping loop's: yield to the stop.
        if resumable_run_id.is_some() && draining {
            return false;
        }
        // A marked run resumes only on a writer whose store fence is open: a
        // run a store fence gap suspended waits here, one bounded wait at a
        // time, until the fence is restored. No guard is held while it waits,
        // and each wait ends with a new lap, so stops and effects are seen
        // between waits. A realm that lost its fence to another writer ends
        // the session here, as a takeover met at a dispatch does: nothing of
        // the run starts again in this process, the store keeps the session's
        // inputs for the new owner, every local waiter of one is told it
        // stays queued, and the loop hands the session over to its teardown.
        if resumable_run_id.is_some()
            && let Some(fence) = authority_binding.store_self_fence()
        {
            if fence.lost() {
                tracing::warn!(
                    session_id = %authority_binding.session_id,
                    "another writer holds the session store's fence; the suspended run does not \
                     resume in this process, the session's waiters are told their inputs stay \
                     queued for the new owner, and the session is torn down"
                );
                answer_waiters_for_store_kept_inputs(driver, completions).await;
                handoff.disposition = RuntimeLoopTeardownDisposition::UnregisterRequired;
                // As a teardown-required apply does: returning exits the
                // loop, and the watcher starts the canonical unregister.
                if let Err(error) = authority_binding
                    .begin_durable_unregister_for_teardown(driver)
                    .await
                {
                    tracing::error!(
                        session_id = %authority_binding.session_id,
                        %error,
                        "the lost store fence's teardown could not persist BeginUnregister before \
                         loop handoff"
                    );
                }
                return true;
            }
            if !fence.window().is_open() {
                drop(turn_finalization_guard);
                wait_out_store_fence_gap(fence.as_ref()).await;
                continue 'lap;
            }
        }
        let resumed_run_id = match resumable_run_id {
            Some(run_id) => {
                match admit_resumed_run(driver, completions, executor, authority_binding, run_id)
                    .await
                {
                    ResumedRunAdmissionLap::Resume(run_id) => Some(run_id),
                    ResumedRunAdmissionLap::Again => continue,
                    ResumedRunAdmissionLap::Exit(wake) => return wake,
                }
            }
            None => None,
        };
        // A resumed run continues from its last round commit, the cursor of
        // its provisional tail; a run a store fence gap suspended before its
        // first round commit has no tail, and starts again from its bound
        // inputs under its own run, which spends no stage attempt.
        let resumed_from_tail = match resumed_run_id.as_ref() {
            Some(run_id) => authority_binding.run_holds_provisional_tail(run_id).await,
            None => true,
        };

        // Record interrupted-run notices owed to the model while the
        // turn-finalization boundary is held and the actor is idle, whether or
        // not input is queued: they join the transcript the next real turn
        // sees (an idle session gets them at attach), with no turn of their
        // own.
        if resumed_run_id.is_none() {
            if let Err(error) = authority_binding
                .record_interrupted_tool_notices(&*executor)
                .await
            {
                if matches!(error, InterruptedNoticeHold::Publishing) {
                    // The handoff always wakes this loop once it is complete.
                    return false;
                }
                if matches!(error, InterruptedNoticeHold::MissingWriter) {
                    tracing::error!(session_id = %authority_binding.session_id, %error,
                        "leaving input unattempted for an attachment that can record notices");
                    return true;
                }
                if notice_retry == FEED_HOLD_REPOLL_BASE {
                    tracing::warn!(session_id = %authority_binding.session_id, %error,
                        "holding input until interrupted process notices are recorded");
                }
                drop(turn_finalization_guard);
                tokio::time::sleep(notice_retry).await;
                notice_retry = notice_retry.saturating_mul(2).min(FEED_HOLD_REPOLL_CAP);
                continue 'lap;
            }
            notice_retry = FEED_HOLD_REPOLL_BASE;
        }

        if resumed_run_id.is_none() && post_commit_hooks.has_ready_background_completions() {
            // B is held and the actor is idle. Retain exact driver authority
            // through the writer await; no original work or new-run authority
            // is borrowed to append these closed runtime-owned facts.
            let hook_authority = match authority_binding
                .lock_current_driver_authority(driver, "background hook transcript notices")
                .await
            {
                Ok(guard) => guard,
                Err(_) => return true,
            };
            if let Some(writer) = executor.transcript_notice_handle() {
                if let Err(error) = post_commit_hooks
                    .flush_background_completions_under_turn_finalization_boundary(writer.as_ref())
                    .await
                {
                    tracing::warn!(session_id = %authority_binding.session_id, %error,
                        "background hook transcript append failed; fixed facts remain retained for retry");
                }
            } else {
                post_commit_hooks.retain_ready_background_completions();
                tracing::warn!(session_id = %authority_binding.session_id,
                    "executor cannot persist background hook facts; they remain retained");
            }
            drop(hook_authority);
        }

        // A handoff is defined to move the next admitted input, not to mutate
        // an otherwise idle attachment. Returning to the outer wake loop when
        // no queue entry exists also closes the observation race: an input
        // admitted after this read carries its own wake and re-enters this path
        // before any dequeue can occur.
        if resumed_run_id.is_none() && !driver.lock().await.has_queued_input_in_any_lane() {
            return false;
        }

        // Realize any committed cross-run handoff now. A resumed run is not
        // served under a new identity: it continues the run that committed
        // its own handoffs, which its run cursor carries.
        //
        // Position is the contract: the turn-finalization boundary is already
        // held and queue authority has NOT been claimed, so the session actor
        // is provably idle and no input has been selected yet. Doing this after
        // dequeue would serve the pending input with the identity the handoff
        // was committed to replace, which is the exact off-by-one-turn bug this
        // seam exists to prevent.
        if resumed_run_id.is_none()
            && let Some(pre_dequeue) = executor.pre_dequeue_handle()
            && let Err(error) = pre_dequeue
                .realize_committed_handoffs_under_turn_finalization_boundary()
                .await
        {
            // Fail closed and leave the loop rather than admitting work under
            // an identity assumption the durable log contradicts. The input
            // stays unattempted and the request stays pending, so a later
            // attachment converges instead of losing the request.
            tracing::error!(
                %error,
                "failed to realize committed handoffs before input admission"
            );
            return true;
        }

        #[cfg(any(test, feature = "test-support"))]
        authority_binding
            .run_before_queue_authority_test_hook()
            .await;

        // The runless terminals of the kept retained-work resumes this lap
        // ends as refused. Taken before the queue authority below, so that it
        // is told only once that authority is released.
        let mut refused_resume_terminals = authority_binding.runless_terminal_announcement();
        let queue_authority_guard = match authority_binding
            .lock_current_queue_driver_authority(driver, "runtime loop queue processing")
            .await
        {
            Ok(guard) => guard,
            Err(_) => return true,
        };

        // Stop coordinator insertion takes this same mutation gate. Recheck
        // after claiming it so coordinator ownership and ordinary dequeue have
        // one total order; a stop installed after the earlier fast-path check
        // can no longer lose one queued batch in the gap.
        match authority_binding
            .runtime_stop_cleanup_in_progress(driver)
            .await
        {
            Ok(true) => {
                drop(queue_authority_guard);
                return false;
            }
            Ok(false) => {}
            Err(_) => return true,
        }

        // Effect publication also commits under this exact mutation gate. A
        // cancel can become ready after the first drain but before queue
        // authority is acquired. Keep this consumed wake inside process_queue:
        // the next lap drains the effect and then resumes the same queued work.
        if !effect_rx.is_empty() {
            drop(queue_authority_guard);
            continue;
        }

        enum RuntimeLoopDequeueOutcome {
            Ready {
                input_ids: Vec<InputId>,
                run_id: RunId,
                primitive: Box<
                    Result<
                        RunPrimitive,
                        meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict,
                    >,
                >,
                /// `None` for a resumed run, which the machine began without
                /// staging: its inputs are already bound to it.
                batch: Option<crate::meerkat_machine::driver::AuthorizedRuntimeLoopBatch>,
            },
            AuthorityMismatch {
                input_ids: Vec<InputId>,
                reason: String,
            },
            /// Kept retained-resume rows of the selected batch whose
            /// destination their session has since superseded: nothing was
            /// staged, and they end as refused resumes.
            RetainedResumesRefused { input_ids: Vec<InputId> },
        }

        // Dequeue and prepare under the driver lock.
        let dequeued = 'dequeue: {
            let mut d = driver.lock().await;

            // The admitted resumed run begins here, under queue authority and
            // ahead of any queued batch. A stop or settlement that cleared its
            // mark while the admission was asked leaves nothing to resume.
            if let Some(run_id) = resumed_run_id.clone() {
                match crate::meerkat_machine::driver::machine_begin_resumed_run(&mut d, &run_id) {
                    Ok(crate::meerkat_machine::driver::ResumedRunStart::Started { input_ids }) => {
                        // The run runs now: the marks a requeue stop left on
                        // its inputs go, durably, before it is dispatched, so
                        // a later crash of the run is never read as an
                        // expired stop.
                        if let Err(error) = d.clear_resumed_run_stop_marks(&input_ids).await {
                            tracing::error!(
                                %run_id,
                                %error,
                                "failed closed clearing a resumed run's stop marks"
                            );
                            break 'dequeue RuntimeLoopDequeueOutcome::AuthorityMismatch {
                                input_ids,
                                reason: format!(
                                    "the resumed run's stop marks could not be cleared: {error}"
                                ),
                            };
                        }
                        // A resumed run that cannot be described is stopped
                        // through the mismatch path, never replayed while its
                        // provisional tail stands.
                        break 'dequeue match resumed_run_primitive(
                            &d,
                            &run_id,
                            &input_ids,
                            resumed_from_tail,
                        ) {
                            Ok(primitive) => RuntimeLoopDequeueOutcome::Ready {
                                input_ids,
                                run_id,
                                primitive: Box::new(Ok(primitive)),
                                batch: None,
                            },
                            Err(reason) => {
                                tracing::error!(%run_id, %reason, "resumed run batch refused");
                                RuntimeLoopDequeueOutcome::AuthorityMismatch { input_ids, reason }
                            }
                        };
                    }
                    Ok(crate::meerkat_machine::driver::ResumedRunStart::RunStartsHeld) => {
                        tracing::debug!(%run_id, "run starts are held; the resumed run waits");
                        #[cfg(any(test, feature = "test-support"))]
                        authority_binding.note_run_start_held();
                        drop(d);
                        drop(queue_authority_guard);
                        return false;
                    }
                    Ok(crate::meerkat_machine::driver::ResumedRunStart::NotResumable) => {
                        tracing::debug!(
                            %run_id,
                            "the resumed run's mark ended before it began; nothing resumes"
                        );
                        drop(d);
                        drop(queue_authority_guard);
                        continue 'lap;
                    }
                    Err(error) => {
                        // Parking here would leave the run marked, and every
                        // later wake would ask the admission again and fail
                        // the same way: the loop stops instead, as for a lost
                        // queue authority.
                        tracing::error!(
                            %run_id,
                            %error,
                            "failed closed while beginning a resumed run"
                        );
                        return true;
                    }
                }
            }

            // Immediate attached steer can pre-bind the DSL run before waking
            // the loop. The generated classifier owns whether that binding
            // admits queue processing and whether the loop must reuse it.
            let current_run_id = d.current_run_id();
            let queue_plan = match d.runtime_loop_queue_admission(current_run_id.is_some()) {
                Ok(queue_plan) => queue_plan,
                Err(error) => {
                    tracing::error!(
                        error = %error,
                        "failed closed while classifying runtime queue admission"
                    );
                    return false;
                }
            };
            if !queue_plan.can_process_queue() {
                return false;
            }
            let prebound_run_id = if queue_plan.uses_prebound_run() {
                current_run_id
            } else {
                None
            };

            // Ask the ingress authority for the next batch of input IDs.
            // The authority implements steer-first priority and same-boundary
            // batching for steer inputs; queue inputs follow the prompt-aware
            // batching policy.
            let Some(batch) = crate::meerkat_machine::machine_authorize_runtime_loop_batch(&d)
            else {
                return false;
            };
            let fresh_steer_batch = prebound_run_id.is_none()
                && batch.source() == crate::meerkat_machine::driver::RuntimeLoopBatchSource::Steer;

            // An input of this batch that the store already ended outside this
            // driver (a store-owned recovery's consumption: an observation's
            // settle of a hosted session, or a materialization's recovery) is
            // adopted, never staged again from this driver's row: no run may
            // write over a terminal row or run its content a second time. The
            // lap then plans again without it.
            match d
                .adopt_durable_terminals_of(batch.input_ids(), completions)
                .await
            {
                Ok(adopted) if adopted.is_empty() => {}
                Ok(adopted) => {
                    tracing::info!(
                        session_id = %authority_binding.session_id,
                        inputs = adopted.len(),
                        "adopted the store's terminals of a batch's inputs instead of staging them"
                    );
                    continue 'lap;
                }
                Err(error) => {
                    break 'dequeue RuntimeLoopDequeueOutcome::AuthorityMismatch {
                        input_ids: batch.input_ids().to_vec(),
                        reason: format!(
                            "the runtime loop could not read its batch's durable rows: {error}"
                        ),
                    };
                }
            }

            // Validate the machine-selected lane prefix and hydrate its payloads
            // from the ledger. Staging below is the only operation that removes
            // machine-owned lane membership.
            let staged_inputs = match d.hydrate_authorized_batch(&batch) {
                Ok(staged_inputs) => staged_inputs,
                Err(error) => {
                    let reason =
                        format!("runtime loop batch authority conformance failed: {error}");
                    tracing::error!(
                        error = %error,
                        "runtime loop batch authority conformance failed"
                    );
                    break 'dequeue RuntimeLoopDequeueOutcome::AuthorityMismatch {
                        input_ids: batch.input_ids().to_vec(),
                        reason,
                    };
                }
            };

            // A kept resume of retained work whose destination its session
            // has since superseded can never be admitted again, whether or
            // not its host supplied its controller client again (one pinned
            // at recovery included): it ends as a refused resume and never
            // stages. A kept resume still without its client is not selected
            // here: this lap's controller re-ask either pinned it or held it,
            // and a held input is never selected.
            let mut superseded = Vec::new();
            for input_id in batch.input_ids() {
                match d.kept_retained_resume_destination_superseded(input_id) {
                    Ok(true) => superseded.push(input_id.clone()),
                    Ok(false) => {}
                    Err(error) => {
                        break 'dequeue RuntimeLoopDequeueOutcome::AuthorityMismatch {
                            input_ids: batch.input_ids().to_vec(),
                            reason: format!(
                                "a kept retained-work resume's destination could not be read: \
                                 {error}"
                            ),
                        };
                    }
                }
            }
            if !superseded.is_empty() {
                break 'dequeue RuntimeLoopDequeueOutcome::RetainedResumesRefused {
                    input_ids: superseded,
                };
            }
            // No batch can select a kept input (a resume of retained work, or
            // governed work admitted under its own association) still
            // without its client, by construction: this lap's first step
            // asked every such row the machine did not hold (a client pins
            // it, a definite answer ends it, any other answer holds it), or,
            // while the registration drains for its unregister, held each
            // through the machine without asking; a released resumable run
            // holds its requeued kept inputs again; and the machine's batch
            // filter never selects a held input. One here means the shell
            // and the machine disagree: fail closed instead of staging it
            // without its client.
            if let Some(unpinned) = batch
                .input_ids()
                .iter()
                .find(|input_id| d.kept_input_without_client(input_id))
            {
                break 'dequeue RuntimeLoopDequeueOutcome::AuthorityMismatch {
                    input_ids: batch.input_ids().to_vec(),
                    reason: format!(
                        "the selected batch names kept input {unpinned} without its controller \
                         client"
                    ),
                };
            }

            let run_id = prebound_run_id.unwrap_or_else(RunId::new);

            // The checked-in Meerkat machine owns the coarse "this dequeued
            // batch has now become a run" transition, including unwind on
            // staging failure.
            let staged_ids: Vec<_> = staged_inputs.iter().map(|(id, _)| id.clone()).collect();

            let contributing_input_ids = staged_inputs
                .iter()
                .map(|(staged_input_id, _)| staged_input_id.clone())
                .collect::<Vec<_>>();
            let semantics =
                crate::meerkat_machine::machine_batch_runtime_semantics(&d, &staged_ids).map(
                    |mut semantics| {
                        if fresh_steer_batch {
                            // Steer is an admission lane, not the execution mode of
                            // a fresh turn. Normalize the already authorized whole
                            // same-boundary batch only for its run primitive. This
                            // preserves batching and makes every durable input a
                            // conversation append; an active prebound run still
                            // projects Steer as transient request context.
                            for semantics in &mut semantics {
                                semantics.execution_handling_mode =
                                    Some(meerkat_core::types::HandlingMode::Queue);
                                semantics.live_interrupt_required = false;
                            }
                        }
                        semantics
                    },
                );
            let projections =
                crate::meerkat_machine::machine_batch_primitive_projections(&d, &staged_inputs);
            let primitive = match (semantics, projections) {
                (Some(semantics), Some(projections)) => {
                    let boundary = semantics.first().map(|semantics| semantics.boundary).ok_or(
                        meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                            field: "runtime_boundary",
                            reason: "runtime-stamped boundary missing for staged inputs",
                        },
                    );
                    match boundary {
                        Ok(boundary) => try_projected_inputs_to_primitive_with_boundary(
                            &staged_inputs,
                            &projections,
                            boundary,
                            &semantics,
                        ),
                        Err(error) => Err(error),
                    }
                }
                (None, _) => Err(
                    meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                        field: "execution_kind",
                        reason: "runtime-stamped execution kind missing for one or more inputs",
                    },
                ),
                // Fail closed alongside semantics: a missing primitive projection
                // (co-recorded with runtime semantics) must reject the batch, not
                // construct a run primitive from a defaulted projection.
                (Some(_), None) => Err(
                    meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                        field: "primitive_projection",
                        reason: "runtime-stamped primitive projection missing for one or more inputs",
                    },
                ),
            };
            let primitive = primitive.and_then(|mut primitive| {
                let context = d
                    .batch_work_authorization(&run_id, &contributing_input_ids)
                    .map_err(|_| {
                        meerkat_core::lifecycle::run_primitive::TurnMetadataMergeConflict {
                            field: "work_authorization",
                            reason: "retained native work attribution is unavailable",
                        }
                    })?;
                if let RunPrimitive::StagedInput(staged) = &mut primitive {
                    let metadata = staged.turn_metadata.get_or_insert_with(Default::default);
                    metadata.work_authorization = context;
                    // The rows' own request-only contexts, read where the
                    // batch is staged: the driver holds the rows here.
                    append_admitted_turn_contexts(
                        metadata,
                        d.batch_admitted_turn_contexts(&contributing_input_ids),
                    );
                }
                Ok(primitive)
            });
            RuntimeLoopDequeueOutcome::Ready {
                input_ids: contributing_input_ids,
                run_id,
                primitive: Box::new(primitive),
                batch: Some(batch),
            }
        };

        match dequeued {
            RuntimeLoopDequeueOutcome::Ready {
                input_ids,
                run_id,
                primitive,
                batch,
            } => {
                // A resumed run was begun at dequeue, without staging; an
                // ordinary batch starts and stages here.
                if let Some(batch) = batch {
                    #[cfg(any(test, feature = "test-support"))]
                    authority_binding.run_before_batch_staging_test_hook().await;
                    match crate::meerkat_machine::prepare_runtime_loop_batch_start(
                        driver,
                        run_id.clone(),
                        batch,
                        authority_binding.runless_terminal_announcement(),
                    )
                    .await
                    {
                        Ok(crate::meerkat_machine::driver::RuntimeLoopBatchStart::Started) => {}
                        Ok(
                            crate::meerkat_machine::driver::RuntimeLoopBatchStart::RunStartsHeld,
                        ) => {
                            // The member's mob is stopped (#1500). Nothing was
                            // staged; the input waits in its lane. Releasing the
                            // hold wakes this loop.
                            tracing::debug!(%run_id, "run starts are held; runtime loop parks");
                            #[cfg(any(test, feature = "test-support"))]
                            authority_binding.note_run_start_held();
                            drop(queue_authority_guard);
                            return false;
                        }
                        Ok(
                            crate::meerkat_machine::driver::RuntimeLoopBatchStart::StageRefused {
                                reason,
                                abandoned_input_ids,
                            },
                        ) => {
                            // The machine refused to stage an accepted batch. Its
                            // members are already resolved (another attempt at the
                            // back of the backlog, or terminalized at the retry
                            // cap), so this wake keeps draining: returning here
                            // dropped the wake and, under fifo, starved every input
                            // behind the refused head indefinitely (field 0.8.22).
                            tracing::warn!(
                                %run_id,
                                reason = %reason,
                                abandoned = abandoned_input_ids.len(),
                                "generated staging authority refused an accepted input batch; resolved through machine authority"
                            );
                            drop(queue_authority_guard);
                            if !abandoned_input_ids.is_empty()
                                && drain_recovered_interaction_terminal_outboxes_until_clear(
                                    driver,
                                    completions,
                                    executor,
                                    authority_binding,
                                    true,
                                    RuntimeProjectionRecoveryAuthority::RuntimeLoop,
                                )
                                .await
                            {
                                return true;
                            }
                            continue;
                        }
                        Err(err) => {
                            tracing::error!(%run_id, error = %err, "failed to prepare runtime loop batch");
                            if let Some(completions) = completions.as_ref() {
                                let mut completions = completions.lock().await;
                                fail_completion_waiters(
                                    &mut completions,
                                    &input_ids,
                                    format!("runtime batch preparation failed: {err}"),
                                );
                            }
                            return false;
                        }
                    }
                }
                // The input is durably `Staged` from here: it has left its work
                // lane and is owned by exactly one consumer. Everything below
                // is inside the staged -> executing window, so the window's
                // clock and its watchdog start here rather than at `apply`.
                let staged_at = crate::run_progress::Instant::now();
                let turn_start_signal = crate::run_progress::TurnStartSignalCell::default();
                let (
                    staged_directed_interaction_ids,
                    shared_dsl_authority,
                    run_start_window,
                    stage_attempt,
                ) = {
                    let driver_guard = driver.lock().await;
                    // The machine's stage attempt of this run's inputs, read
                    // after the stage that counted it. Where a first dispatch
                    // cannot be shown the executor is told so, and the loop
                    // says here which it knew: an executor that refuses the
                    // run for it cannot tell the cases apart.
                    let stage_attempt = StageAttemptStatement::of(
                        &driver_guard,
                        &input_ids,
                        resumed_run_id.is_some(),
                    );
                    match stage_attempt {
                        StageAttemptStatement::Counted(1) => {}
                        StageAttemptStatement::Counted(stage_attempt) => tracing::info!(
                            %run_id,
                            stage_attempt,
                            "the run's inputs were staged before: its executor is told that a first dispatch cannot be shown"
                        ),
                        StageAttemptStatement::ResumedRun => tracing::info!(
                            %run_id,
                            "the run is resumed: its executor is told that a first dispatch cannot be shown"
                        ),
                        StageAttemptStatement::CountNotRead => tracing::warn!(
                            %run_id,
                            "the stage attempt of an input of the run could not be read: its executor is told that a first dispatch cannot be shown"
                        ),
                    }
                    let shared_dsl_authority = driver_guard.shared_dsl_authority();
                    let run_start_window = driver_guard.run_start_window_handle();
                    match crate::meerkat_machine::driver::machine_staged_directed_interaction_ids(
                        &driver_guard,
                    ) {
                        Ok(interaction_ids) => (
                            interaction_ids,
                            shared_dsl_authority,
                            run_start_window,
                            stage_attempt,
                        ),
                        Err(error) => {
                            drop(driver_guard);
                            drop(queue_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime staged directed-interaction projection failed: {error}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                    }
                };
                // Session-scoped mechanical record of this window for the
                // runtime host health census. The census recomputes the
                // verdict from machine truth on every read, so this cell is
                // never cleared: a stale window degrades to Clear through
                // `run_is_current` / `applying_primitive`, never to a false
                // Overdue. See the void condition on
                // `SharedRunStartWindowCell` before adding any other reader.
                run_start_window.arm(run_id.clone(), staged_at, turn_start_signal.clone());
                // Read seam for the machine-owned "this run began executing"
                // fact. Captured without the async driver lock - which the
                // wedged party may itself be holding - so both supervisors can
                // observe progress without joining the queue behind it.
                let execution_progress =
                    std::sync::Arc::new(crate::run_progress::AuthorityRunExecutionProgress::new(
                        shared_dsl_authority,
                        turn_start_signal.clone(),
                    ));
                // Reports, never terminalizes, and lives in its own task so a
                // wedge anywhere in the window - including the blocking machine
                // authority lock below, which no `select!` in this task could
                // survive - still names the run and its inputs in the log. The
                // guard retires it on every path out of this window.
                let start_watchdog = crate::run_progress::StagedRunStartWatchdog::spawn(
                    std::sync::Arc::clone(&execution_progress)
                        as std::sync::Arc<dyn crate::run_progress::RunExecutionProgressSource>,
                    run_id.clone(),
                    input_ids.clone(),
                    staged_at,
                    crate::run_progress::RUN_EXECUTION_START_NOTICE,
                );
                let primitive = match *primitive {
                    Ok(primitive) => primitive,
                    Err(conflict) => {
                        tracing::error!(
                            %run_id,
                            field = conflict.field,
                            reason = conflict.reason,
                            "batch turn-metadata merge conflict"
                        );
                        let failure =
                            CoreApplyFailureCause::primitive_rejected(conflict.to_string());
                        let completion_reason =
                            RunFailureCompletionDetail::of_apply_failure(&failure);
                        let nondirected_input_ids = nondirected_completion_input_ids(
                            &input_ids,
                            &staged_directed_interaction_ids,
                        );
                        let (queue_authority_guard, terminalization_outcome) =
                            match realize_runtime_loop_terminal_owned(
                                queue_authority_guard,
                                std::sync::Arc::clone(teardown_slot),
                                std::sync::Arc::clone(driver),
                                run_id.clone(),
                                nondirected_input_ids.clone(),
                                !staged_directed_interaction_ids.is_empty(),
                                OwnedRuntimeLoopTerminalization::Failed {
                                    failure,
                                    // The executor was never called, so nothing
                                    // is in flight and replay repeats nothing.
                                    contributor_disposition:
                                        crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
                                },
                                authority_binding.commit_deadline(),
                            )
                            .await
                            {
                                Ok(OwnedRuntimeLoopChildWait::Settled(guard, outcome)) => {
                                    (guard, outcome)
                                }
                                Ok(OwnedRuntimeLoopChildWait::PastDeadline) => {
                                    tracing::error!(
                                        %run_id,
                                        "primitive-rejection terminalization passed its durable outcome deadline; the session needs a reload"
                                    );
                                    fail_durable_outcome_unknown_waiters(
                                        completions,
                                        &input_ids,
                                        &run_id,
                                    )
                                    .await;
                                    return true;
                                }
                                Err(error) => {
                                    tracing::error!(
                                        %run_id,
                                        %error,
                                        "owned primitive-rejection terminalization ended without an outcome"
                                    );
                                    return true;
                                }
                            };
                        match terminalization_outcome {
                            OwnedRuntimeLoopTerminalizationOutcome::Persisted => {
                                authority_binding.release_ended_run_tool_markers(&run_id);
                                if resumed_run_id.is_some() {
                                    authority_binding.owe_ended_run_evidence(&run_id).await;
                                }
                            }
                            OwnedRuntimeLoopTerminalizationOutcome::Rejected(error) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "failed to persist primitive-rejection terminalization"
                                );
                                drop(queue_authority_guard);
                                return stop_runtime_loop_executor_from_dsl_effect(
                                    driver,
                                    completions,
                                    executor,
                                    format!("runtime primitive rejection snapshot failed: {error}"),
                                    handoff,
                                    turn_finalization_guard,
                                )
                                .await;
                            }
                            OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(
                                error,
                            ) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "primitive-rejection recovery carrier became corrupt"
                                );
                                drop(queue_authority_guard);
                                return true;
                            }
                        }
                        if !staged_directed_interaction_ids.is_empty() {
                            if let Err(error) =
                                drain_recovered_interaction_terminal_outboxes_under_authority(
                                    driver,
                                    &post_commit_hooks,
                                    completions,
                                    executor,
                                    &queue_authority_guard,
                                )
                                .await
                            {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "primitive-rejection directed terminal drain remains pending"
                                );
                                drop(queue_authority_guard);
                                return true;
                            }
                            if let Err(error) =
                                teardown_slot.clear_owned_terminalization_directed_drain(&run_id)
                            {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "primitive-rejection directed drain lost its recovery carrier"
                                );
                                drop(queue_authority_guard);
                                return true;
                            }
                        }
                        if let Err(error) = resolve_machine_terminal_completion_waiters(
                            driver,
                            completions,
                            queue_authority_guard,
                            teardown_slot,
                            &nondirected_input_ids,
                            &run_id,
                            completion_reason,
                        )
                        .await
                        {
                            tracing::error!(%run_id, %error, "failed completion remains pending for recovery");
                            return true;
                        }
                        // Same backlog semantics as a failed apply: other
                        // queued work must not strand behind the rolled-back
                        // batch until an unrelated external wake.
                        match resolve_failed_batch_backlog(
                            driver,
                            completions,
                            executor,
                            &input_ids,
                            None,
                            handoff,
                            turn_finalization_guard,
                        )
                        .await
                        {
                            FailedBatchBacklogOutcome::ContinueProcessing => continue,
                            FailedBatchBacklogOutcome::Park => return false,
                            FailedBatchBacklogOutcome::Stopped(should_stop) => {
                                return should_stop;
                            }
                        }
                    }
                };
                // A fence gap can suspend a run after an unstaged tool
                // call. Keep the batch's own kind, but protect a run with
                // process evidence against ordinary failed-input replay.
                let input_resume = if resumed_from_tail {
                    None
                } else {
                    match authority_binding
                        .input_resume_dispatch(&run_id, &*executor)
                        .await
                    {
                        Ok(dispatch) => dispatch,
                        Err(error) => {
                            drop(queue_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!("cannot resume run {run_id} from inputs: {error}"),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                    }
                };
                let dispatched_as_resumed_run =
                    RuntimeApplyRoute::for_dispatch(&primitive, input_resume.is_some())
                        == RuntimeApplyRoute::NativeResume;
                let turn_start =
                    prepare_turn_state_for_primitive(driver, &run_id, &primitive).await;
                if let Ok(crate::run_progress::TurnStartSignal::Signalled) = turn_start {
                    // Only now does the shared `TurnPhase` describe this run,
                    // so only now may either supervisor read it as evidence.
                    turn_start_signal.mark_signalled();
                }
                if let Err(error) = turn_start {
                    tracing::error!(%run_id, error = %error, "failed to start runtime turn state");
                    let failure = CoreApplyFailureCause::executor_internal(error.to_string());
                    let completion_reason = RunFailureCompletionDetail::of_apply_failure(&failure);
                    let nondirected_input_ids = nondirected_completion_input_ids(
                        &input_ids,
                        &staged_directed_interaction_ids,
                    );
                    let (queue_authority_guard, terminalization_outcome) =
                        match realize_runtime_loop_terminal_owned(
                            queue_authority_guard,
                            std::sync::Arc::clone(teardown_slot),
                            std::sync::Arc::clone(driver),
                            run_id.clone(),
                            nondirected_input_ids.clone(),
                            !staged_directed_interaction_ids.is_empty(),
                            OwnedRuntimeLoopTerminalization::Failed {
                                failure,
                                // Turn-state preparation failed before the
                                // executor was called, so nothing is in flight.
                                // A resumed run's inputs are still not queued
                                // again over its provisional tail: they end
                                // with the run, and the tail is closed below.
                                contributor_disposition: if dispatched_as_resumed_run {
                                    crate::meerkat_machine::FailedRunContributorDisposition::EndedWithResumedRun
                                } else {
                                    crate::meerkat_machine::FailedRunContributorDisposition::Replayed
                                },
                            },
                            authority_binding.commit_deadline(),
                        )
                        .await
                        {
                            Ok(OwnedRuntimeLoopChildWait::Settled(guard, outcome)) => {
                                (guard, outcome)
                            }
                            Ok(OwnedRuntimeLoopChildWait::PastDeadline) => {
                                tracing::error!(
                                    %run_id,
                                    "turn-state failure terminalization passed its durable outcome deadline; the session needs a reload"
                                );
                                fail_durable_outcome_unknown_waiters(
                                    completions,
                                    &input_ids,
                                    &run_id,
                                )
                                .await;
                                return true;
                            }
                            Err(terminalization_error) => {
                                tracing::error!(
                                    %run_id,
                                    error = %terminalization_error,
                                    "owned turn-state failure terminalization ended without an outcome"
                                );
                                return true;
                            }
                        };
                    match terminalization_outcome {
                        OwnedRuntimeLoopTerminalizationOutcome::Persisted => {
                            authority_binding.release_ended_run_tool_markers(&run_id);
                            if dispatched_as_resumed_run {
                                authority_binding.owe_ended_run_evidence(&run_id).await;
                            }
                            if dispatched_as_resumed_run
                                && close_failed_resumed_run_tail(
                                    driver,
                                    completions,
                                    authority_binding,
                                    &run_id,
                                    None,
                                    "failed_resumed_run_tail_close",
                                )
                                .await
                            {
                                answer_failed_run_waiters_process_locally(
                                    driver,
                                    completions,
                                    &input_ids,
                                    &run_id,
                                    completion_reason,
                                )
                                .await;
                                drop(queue_authority_guard);
                                return true;
                            }
                        }
                        OwnedRuntimeLoopTerminalizationOutcome::Rejected(terminalization_error) => {
                            tracing::error!(
                                %run_id,
                                error = %terminalization_error,
                                "failed to persist turn-state preparation terminalization"
                            );
                            drop(queue_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime turn-state preparation snapshot failed: {terminalization_error}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                        OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(
                            terminalization_error,
                        ) => {
                            tracing::error!(
                                %run_id,
                                error = %terminalization_error,
                                "turn-state failure recovery carrier became corrupt"
                            );
                            drop(queue_authority_guard);
                            return true;
                        }
                    }
                    if !staged_directed_interaction_ids.is_empty() {
                        if let Err(terminalization_error) =
                            drain_recovered_interaction_terminal_outboxes_under_authority(
                                driver,
                                &post_commit_hooks,
                                completions,
                                executor,
                                &queue_authority_guard,
                            )
                            .await
                        {
                            tracing::error!(
                                %run_id,
                                error = %terminalization_error,
                                "turn-state failure directed terminal drain remains pending"
                            );
                            drop(queue_authority_guard);
                            return true;
                        }
                        if let Err(terminalization_error) =
                            teardown_slot.clear_owned_terminalization_directed_drain(&run_id)
                        {
                            tracing::error!(
                                %run_id,
                                error = %terminalization_error,
                                "turn-state failure directed drain lost its recovery carrier"
                            );
                            drop(queue_authority_guard);
                            return true;
                        }
                    }
                    if let Err(error) = resolve_machine_terminal_completion_waiters(
                        driver,
                        completions,
                        queue_authority_guard,
                        teardown_slot,
                        &nondirected_input_ids,
                        &run_id,
                        completion_reason,
                    )
                    .await
                    {
                        tracing::error!(%run_id, %error, "failed completion remains pending for recovery");
                        return true;
                    }
                    // Same backlog semantics as a failed apply: other queued
                    // work must not strand behind the rolled-back batch until
                    // an unrelated external wake. A failed resumed run's
                    // batch ended with the run: none of it is in a lane, so
                    // nothing is deferred and the lanes alone decide.
                    let rolled_back_input_ids: &[InputId] = if dispatched_as_resumed_run {
                        &[]
                    } else {
                        &input_ids
                    };
                    match resolve_failed_batch_backlog(
                        driver,
                        completions,
                        executor,
                        rolled_back_input_ids,
                        None,
                        handoff,
                        turn_finalization_guard,
                    )
                    .await
                    {
                        FailedBatchBacklogOutcome::ContinueProcessing => continue,
                        FailedBatchBacklogOutcome::Park => return false,
                        FailedBatchBacklogOutcome::Stopped(should_stop) => return should_stop,
                    }
                }
                // A durable steer that was waiting for this run's boundary
                // when the run stopped running has no work left to register
                // it there. Start that work under queue authority, before the
                // resumed run is dispatched.
                if resumed_run_id.is_some() {
                    authority_binding
                        .start_waiting_steer_boundary_work(driver, &run_id, &queue_authority_guard)
                        .await;
                }
                drop(queue_authority_guard);

                let directed_interaction_ids = staged_directed_interaction_ids;

                #[cfg(any(test, feature = "test-support"))]
                authority_binding
                    .run_before_executor_apply_test_hook()
                    .await;

                // The executor is told, before the apply, whether the loop can
                // show that this is the first dispatch of the run's inputs.
                executor.state_first_dispatch(
                    &run_id,
                    stage_attempt.first_dispatch(matches!(primitive, RunPrimitive::StagedInput(_))),
                );

                // Execute outside the driver lock (this calls start_turn, which is slow).
                // The staged -> executing transition is bounded and typed: a
                // consumer that never begins executing this run yields a typed
                // ExecutorNotProgressing teardown instead of holding the staged
                // input, and its caller, forever. The deadline runs from the
                // staging instant, so the pre-apply segment counts against the
                // same window instead of extending it.
                let apply = crate::run_progress::apply_with_execution_start_bound(
                    executor,
                    execution_progress.as_ref(),
                    run_id.clone(),
                    primitive,
                    staged_at,
                    crate::run_progress::run_execution_start_bound_for_session(
                        &authority_binding.session_id,
                    ),
                );
                let result = match input_resume.as_ref() {
                    Some(dispatch) => dispatch.apply(apply).await,
                    None => apply.await,
                };
                drop(input_resume);
                // The window is closed: `apply` returned an outcome, whatever
                // it is. Retire the watchdog before the terminal paths below.
                drop(start_watchdog);

                // Lock again to update driver state
                let d = driver.lock().await;
                match result {
                    Ok(output) => {
                        drop(d);
                        // Timing of the run's finalization, from the
                        // executor's return to the terminal receipt: each step
                        // at DEBUG, one INFO summary once the receipt lands.
                        // Diagnostics only; nothing decides on it.
                        let finalization_started = crate::run_progress::Instant::now();
                        let finalization_elapsed_ms = || {
                            u64::try_from(finalization_started.elapsed().as_millis())
                                .unwrap_or(u64::MAX)
                        };
                        tracing::debug!(%run_id, "runtime run finalization started");
                        let terminal_authority_guard = match authority_binding
                            .lock_current_driver_authority(driver, "runtime loop terminal commit")
                            .await
                        {
                            Ok(guard) => guard,
                            Err(_) => {
                                if let Some(completions) = completions.as_ref() {
                                    let mut completions = completions.lock().await;
                                    fail_completion_waiters(
                                        &mut completions,
                                        &input_ids,
                                        "runtime session unregistered before terminal commit",
                                    );
                                }
                                return true;
                            }
                        };
                        // The committed document stays sealed across this
                        // handoff: the bytes were serialized from the typed
                        // session inside `with_session`, so the witness
                        // validator and the store commit cannot be handed
                        // different documents.
                        let (mut receipt, committed, terminal) = output.into_parts();
                        // Durable Steer inputs that joined this run: the
                        // retained ones are consumed atomically with this
                        // commit (they are receipt contributors, like the
                        // batch); the others are already back in their lane.
                        let join_resolution = match resolve_live_boundary_joins_for_terminal(
                            driver,
                            executor,
                            &authority_binding.session_id,
                            &run_id,
                        )
                        .await
                        {
                            Ok(resolution) => resolution,
                            Err(error) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "failed closed resolving durable live-boundary joins before the run commit"
                                );
                                if let Some(completions) = completions.as_ref() {
                                    let mut completions = completions.lock().await;
                                    fail_completion_waiters(
                                        &mut completions,
                                        &input_ids,
                                        format!(
                                            "runtime durable live-boundary join resolution failed: {error}"
                                        ),
                                    );
                                }
                                drop(terminal_authority_guard);
                                return stop_runtime_loop_executor_from_dsl_effect(
                                        driver,
                                        completions,
                                        executor,
                                        format!(
                                            "runtime durable live-boundary join resolution failed for run {run_id}: {error}"
                                        ),
                                        handoff,
                                        turn_finalization_guard,
                                    )
                                    .await;
                            }
                        };
                        if let Err(error) = cancel_stopped_live_boundary_joins(
                            driver,
                            completions,
                            &run_id,
                            &join_resolution.stopped,
                        )
                        .await
                        {
                            tracing::error!(
                                %run_id,
                                %error,
                                "failed closed cancelling durable live-boundary joins of a stopped run before its commit"
                            );
                            if let Some(completions) = completions.as_ref() {
                                let mut completions = completions.lock().await;
                                let waiter_ids = input_ids
                                    .iter()
                                    .chain(join_resolution.stopped.iter())
                                    .cloned()
                                    .collect::<Vec<_>>();
                                fail_completion_waiters(
                                    &mut completions,
                                    &waiter_ids,
                                    format!(
                                        "runtime stopped-run durable join cancellation failed: {error}"
                                    ),
                                );
                            }
                            drop(terminal_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime stopped-run durable join cancellation failed for run {run_id}: {error}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                        receipt
                            .contributing_input_ids
                            .extend(join_resolution.retained.iter().cloned());
                        let input_ids: Vec<InputId> = input_ids
                            .iter()
                            .cloned()
                            .chain(join_resolution.retained.iter().cloned())
                            .collect();
                        // A resume against a session that has no pending
                        // boundary (an empty resume, for example an idle
                        // detached-op completion wake) is a successful
                        // terminal observation. Commit and resolve this batch
                        // first; then MeerkatMachine decides whether the
                        // registration retires (`ResolveEmptyResumeRetirement`,
                        // asked under the session mutation gate). `Retire` (a
                        // session-owned registration with nothing queued)
                        // exits so the loop guard publishes the exact
                        // executor to the machine-owned unregister saga.
                        // `KeepServing` keeps the materialized actor attached:
                        // admitted input queued behind the wake (for example a
                        // `turn/start` prompt) is applied by the next batch
                        // instead of resolving `RuntimeTerminated`, and a
                        // composition-owned registration (a mob member) stays
                        // loaded, its other operations still running.
                        let empty_resume_after_commit = matches!(
                            terminal.as_ref(),
                            Some(CoreApplyTerminal::NoPendingBoundary)
                        );
                        // Keep one cheap clone of the sealed carrier for
                        // post-commit publication. WholeBlob clones share the
                        // lazy byte cell; HeadCanonical clones only an Arc to
                        // the bounded mutation and can never materialize a
                        // Session or whole blob.
                        let committed_session_boundary = committed.clone();
                        let machine_terminal_error = match terminal.as_ref() {
                            Some(CoreApplyTerminal::MachineTerminalFailure { error }) => {
                                Some(error.clone())
                            }
                            _ => None,
                        };
                        #[cfg(any(test, feature = "test-support"))]
                        authority_binding
                            .run_before_terminal_commit_test_hook()
                            .await;
                        let (terminal_authority_guard, commit_outcome) =
                            match commit_runtime_loop_output_owned(
                                terminal_authority_guard,
                                std::sync::Arc::clone(teardown_slot),
                                std::sync::Arc::clone(driver),
                                run_id.clone(),
                                input_ids.clone(),
                                receipt,
                                committed,
                                directed_interaction_ids.clone(),
                                terminal.clone(),
                                machine_terminal_error.clone(),
                                directed_interaction_ids.is_empty() && completions.is_some(),
                                authority_binding.commit_deadline(),
                                authority_binding.completion_carry(),
                            )
                            .await
                            {
                                Ok(OwnedRuntimeLoopChildWait::Settled(guard, outcome)) => {
                                    (guard, outcome)
                                }
                                Ok(OwnedRuntimeLoopChildWait::PastDeadline) => {
                                    tracing::error!(
                                        %run_id,
                                        "runtime commit passed its durable outcome deadline; the session needs a reload"
                                    );
                                    fail_durable_outcome_unknown_waiters(
                                        completions,
                                        &input_ids,
                                        &run_id,
                                    )
                                    .await;
                                    // Fail closed without stopping the
                                    // executor: its stop takes the post-stop
                                    // fence through M, which the past-deadline
                                    // child still holds. The reload-required
                                    // discard runs that stop once the carrier
                                    // has settled.
                                    return true;
                                }
                                Err(error) => {
                                    tracing::error!(
                                        %run_id,
                                        %error,
                                        "owned runtime-loop commit task failed closed"
                                    );
                                    return true;
                                }
                            };
                        let commit_result = match commit_outcome {
                            OwnedRuntimeLoopCommitOutcome::Committed(authority) => Ok(authority),
                            OwnedRuntimeLoopCommitOutcome::Rejected(error) => Err(error),
                            OwnedRuntimeLoopCommitOutcome::CleanupCarrierCorrupt(error) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "committed non-directed run lost its exact recovery carrier"
                                );
                                // Do not publish a competing runless terminal.
                                // The retained PreparingPersistence carrier makes
                                // teardown fail closed rather than discard an
                                // ambiguously committed waiter payload.
                                drop(terminal_authority_guard);
                                return true;
                            }
                        };
                        let committed_authority = match commit_result {
                            Ok(authority) => authority,
                            Err(err) => {
                                tracing::error!(%run_id, error = %err, "failed to commit runtime loop run");
                                let projection_cleanup_error =
                                    abort_rejected_run_projections_after_commit_failure(executor)
                                        .await
                                        .err();
                                if let Some(cleanup_error) = projection_cleanup_error.as_ref() {
                                    tracing::error!(
                                        %run_id,
                                        error = %cleanup_error,
                                        "failed to abort rejected runtime run projections after commit failure"
                                    );
                                }
                                if projection_cleanup_error.is_none() {
                                    teardown_slot.complete_rejected_commit_abort(&run_id);
                                }
                                let failure_detail = match projection_cleanup_error {
                                    Some(cleanup_error) => format!(
                                        "runtime loop commit failed: {err}; rejected run projection cleanup also failed: {cleanup_error}"
                                    ),
                                    None => format!("runtime loop commit failed: {err}"),
                                };
                                // The rejected boundary transaction rolled back
                                // both terminal input state and its exact receipt.
                                // The live persistent shell has nevertheless
                                // crossed its fail-stop terminal checkpoint, so
                                // its contributors are no longer in the active
                                // set used by runless stop terminalization. Fail
                                // the exact process-local waiters while their
                                // input identities are still owned here; waiting
                                // for the stop path would strand them forever.
                                // This is a typed delivery failure only: do
                                // not mint an ephemeral terminal outcome while a
                                // registration-authorized reload is required.
                                if let Some(completions) = completions.as_ref() {
                                    completions.lock().await.fail_inputs(
                                        input_ids.iter().cloned(),
                                        crate::completion::CompletionWaitError::BoundaryRolledBack {
                                            run_id: run_id.clone(),
                                            detail: failure_detail.clone(),
                                        },
                                    );
                                }
                                drop(terminal_authority_guard);
                                let should_stop = stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime loop commit failed for run {run_id}: {failure_detail}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                                return should_stop;
                            }
                        };

                        let commit_ms = finalization_elapsed_ms();
                        tracing::debug!(
                            %run_id,
                            elapsed_ms = commit_ms,
                            "runtime run commit persisted"
                        );
                        // The run's inputs can no longer be replayed: the
                        // host may drop its completed-tool markers for it.
                        authority_binding.release_ended_run_tool_markers(&run_id);
                        if dispatched_as_resumed_run {
                            authority_binding.owe_ended_run_evidence(&run_id).await;
                        }

                        // From here to the end of this run's finalization the
                        // session starts nothing further, and none of the
                        // steps is bounded. This reports, in its own task,
                        // for as long as the run's terminal work stays
                        // unsettled: while a step below does not return, and
                        // after this loop left with the work unsettled, which
                        // is why dropping the handle does not end it. It
                        // never acts. See `RunSettlementWatchdog`.
                        let settlement_watchdog = crate::run_progress::RunSettlementWatchdog::spawn(
                            std::sync::Arc::new(crate::run_progress::LedgerRunSettlement::new(
                                driver,
                                run_id.clone(),
                            )),
                            authority_binding.session_id.clone(),
                            run_id.clone(),
                            input_ids.clone(),
                            crate::run_progress::Instant::now(),
                            crate::run_progress::RUN_SETTLEMENT_NOTICE,
                        );

                        // Acknowledge the exact store commit before any
                        // derived compaction projection advances that same
                        // store-owned authority (HeadCanonical intent cleanup
                        // is a metadata-only head mutation). Otherwise the
                        // executor re-reads a newer cleaned head and rejects
                        // the just-committed token as stale.
                        #[cfg(any(test, feature = "test-support"))]
                        authority_binding
                            .run_before_boundary_acknowledgement_test_hook()
                            .await;
                        let checkpoint_result = publish_committed_session_boundary(
                            executor,
                            None,
                            committed_authority.as_ref(),
                            committed_session_boundary.as_ref(),
                        )
                        .await;
                        if let Err(err) = checkpoint_result {
                            tracing::error!(
                                %run_id,
                                error = %err,
                                "failed to checkpoint committed runtime session snapshot"
                            );
                            let completion_error =
                                meerkat_core::TurnErrorMetadata::runtime_apply_failure(format!(
                                    "runtime session checkpoint failed after commit: {err}"
                                ));
                            let publication_error =
                                finalize_publish_and_resolve_runtime_terminals(
                                    driver,
                                    &post_commit_hooks,
                                    completions,
                                    terminal_authority_guard,
                                    teardown_slot,
                                    executor,
                                    &input_ids,
                                    &directed_interaction_ids,
                                    &run_id,
                                    completion_terminal_observation(terminal.as_ref()),
                                    terminal.as_ref(),
                                    crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
                                    Some(completion_error.clone()),
                                )
                                .await
                                .err();
                            if let Some(publication_error) = publication_error.as_ref() {
                                tracing::error!(
                                    %run_id,
                                    error = %publication_error,
                                    "failed to durably publish directed terminal after checkpoint failure"
                                );
                            }
                            if publication_error.is_some() && directed_interaction_ids.is_empty() {
                                return true;
                            }
                            if publication_error.is_some()
                                && drain_recovered_interaction_terminal_outboxes_until_clear(
                                    driver,
                                    completions,
                                    executor,
                                    authority_binding,
                                    true,
                                    RuntimeProjectionRecoveryAuthority::RuntimeLoop,
                                )
                                .await
                            {
                                return true;
                            }
                            let should_stop = stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime session checkpoint failed after commit for run {run_id}: {err}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                            return should_stop;
                        }

                        let _authoritative_checkpoint =
                            match reconcile_compaction_projection_outbox(
                                driver,
                                executor,
                                EmptyOutboxCheckpoint::SkipIdentityRefresh,
                            )
                            .await
                            {
                                Ok(checkpoint) => checkpoint,
                                Err(err) => {
                                    tracing::error!(
                                        %run_id,
                                        error = %err,
                                        "failed to finalize committed compaction projection outbox"
                                    );
                                    let completion_error =
                                        meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                                            format!(
                                                "runtime compaction projection finalization failed after commit: {err}"
                                            ),
                                        );
                                    let publication_error =
                                    finalize_publish_and_resolve_runtime_terminals(
                                        driver,
                                        &post_commit_hooks,
                                        completions,
                                        terminal_authority_guard,
                                        teardown_slot,
                                        executor,
                                        &input_ids,
                                        &directed_interaction_ids,
                                        &run_id,
                                        completion_terminal_observation(terminal.as_ref()),
                                        terminal.as_ref(),
                                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
                                        Some(completion_error.clone()),
                                    )
                                    .await
                                    .err();
                                    if let Some(publication_error) = publication_error.as_ref() {
                                        tracing::error!(
                                            %run_id,
                                            error = %publication_error,
                                            "failed to durably publish directed terminal after compaction finalization failure"
                                        );
                                    }
                                    if publication_error.is_some()
                                        && directed_interaction_ids.is_empty()
                                    {
                                        // No durable interaction outbox can retry
                                        // this batch. Exit through the abnormal
                                        // handoff so teardown consumes the retained
                                        // non-directed carrier before any runless
                                        // stop terminal is minted.
                                        return true;
                                    }
                                    if publication_error.is_some()
                                    && drain_recovered_interaction_terminal_outboxes_until_clear(
                                        driver,
                                        completions,
                                        executor,
                                        authority_binding,
                                        true,
                                        RuntimeProjectionRecoveryAuthority::RuntimeLoop,
                                    )
                                    .await
                                {
                                    return true;
                                }
                                    return stop_runtime_loop_executor_from_dsl_effect(
                                        driver,
                                        completions,
                                        executor,
                                        format!(
                                            "runtime compaction projection finalization failed after commit for run {run_id}: {err}"
                                        ),
                                        handoff,
                                        turn_finalization_guard,
                                    )
                                    .await;
                                }
                            };

                        let receipt_started_ms = finalization_elapsed_ms();
                        let terminal_publication = finalize_publish_and_resolve_runtime_terminals(
                            driver,
                            &post_commit_hooks,
                            completions,
                            terminal_authority_guard,
                            teardown_slot,
                            executor,
                            &input_ids,
                            &directed_interaction_ids,
                            &run_id,
                            completion_terminal_observation(terminal.as_ref()),
                            terminal.as_ref(),
                            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                            machine_terminal_error,
                        )
                        .await;
                        if terminal_publication.is_ok() {
                            // This loop settled the run's terminal work
                            // itself: nothing is left to report.
                            settlement_watchdog.settled();
                            let total_ms = finalization_elapsed_ms();
                            tracing::debug!(
                                %run_id,
                                elapsed_ms = total_ms,
                                "runtime run terminal receipt persisted"
                            );
                            tracing::info!(
                                session_id = %authority_binding.session_id,
                                %run_id,
                                commit_ms,
                                receipt_ms = total_ms.saturating_sub(receipt_started_ms),
                                total_ms,
                                "runtime run finalization ended"
                            );
                        }
                        if let Err(err) = terminal_publication {
                            tracing::error!(
                                %run_id,
                                error = %err,
                                "failed to durably publish directed interaction terminal"
                            );
                            if directed_interaction_ids.is_empty() {
                                return true;
                            }
                            if drain_recovered_interaction_terminal_outboxes_until_clear(
                                driver,
                                completions,
                                executor,
                                authority_binding,
                                true,
                                RuntimeProjectionRecoveryAuthority::RuntimeLoop,
                            )
                            .await
                            {
                                return true;
                            }
                            continue;
                        }
                        if empty_resume_after_commit {
                            let prior_disposition = std::mem::replace(
                                &mut handoff.disposition,
                                RuntimeLoopTeardownDisposition::UnregisterRequired,
                            );
                            match authority_binding
                                .begin_durable_unregister_for_empty_resume(driver)
                                .await
                            {
                                Ok(RuntimeLoopTeardownUnregisterAdmission::Began) => {}
                                Ok(RuntimeLoopTeardownUnregisterAdmission::KeepServing) => {
                                    // The machine kept the registration
                                    // serving: input is queued, or the
                                    // composition owns its residency. Nothing
                                    // has been staged, so keep serving and let
                                    // the next batch apply any queued input.
                                    handoff.disposition = prior_disposition;
                                    tracing::debug!(
                                        session_id = %authority_binding.session_id,
                                        %run_id,
                                        "empty resume kept the registration serving"
                                    );
                                    continue;
                                }
                                Err(error) => {
                                    // The typed handoff disposition is the
                                    // fail-closed fallback. Its watcher starts
                                    // the unregister saga, which must persist
                                    // Draining before taking the exact
                                    // executor.
                                    tracing::error!(
                                        session_id = %authority_binding.session_id,
                                        %error,
                                        "no-pending runtime apply could not persist BeginUnregister before loop handoff"
                                    );
                                }
                            }
                            return true;
                        }
                    }
                    Err(e) => {
                        // A run a graceful requeue stop or a store fence gap
                        // suspended is realized as nothing: the machine marks
                        // it resumable (for a stop, before the stop classifies
                        // any input), and its inputs stay bound to it. It
                        // never reaches the failed-run disposition below,
                        // whose replay would requeue the inputs over the run's
                        // provisional tail. A suspension the machine refuses
                        // is cancelled.
                        let (e, d) = match &e {
                            CoreExecutorError::Suspended {
                                run_id: suspended_run_id,
                            } => {
                                let suspended_run_id = suspended_run_id.clone();
                                drop(d);
                                match realize_suspended_run(
                                    driver,
                                    authority_binding,
                                    &run_id,
                                    &suspended_run_id,
                                )
                                .await
                                {
                                    SuspendedRunRealization::Suspended {
                                        cause:
                                            crate::meerkat_machine::dsl::RunSuspensionCause::FenceGap,
                                    } => {
                                        // The run's inputs stay bound to it.
                                        // Their waiters are told now, within the
                                        // run's one dispatch wait, that their
                                        // inputs stay queued, instead of waiting
                                        // out the gap, whatever its length. A
                                        // run whose stop was asked (a cancel it
                                        // accepted before the gap, or a stop or
                                        // interrupt at the fence) is answered
                                        // the same way: it never resumes, and
                                        // its inputs end cancelled once the
                                        // fence is back; until then the store
                                        // keeps them, so a process that ends
                                        // first, or another writer that takes
                                        // the session over, runs them instead.
                                        if let Some(completions) = completions {
                                            completions.lock().await.fail_inputs(
                                                input_ids.iter().cloned(),
                                                crate::completion::CompletionWaitError::RequeuedAcrossStop {
                                                    stopped_at: chrono::Utc::now(),
                                                },
                                            );
                                        }
                                        continue 'lap;
                                    }
                                    SuspendedRunRealization::Suspended { .. } => continue 'lap,
                                    SuspendedRunRealization::Exit => return true,
                                    SuspendedRunRealization::Refused => {
                                        (CoreExecutorError::cancelled(), driver.lock().await)
                                    }
                                }
                            }
                            _ => (e, d),
                        };
                        let cancelled = e.is_cancelled();
                        // Post-mutation failures must not re-enter the retry
                        // lane. `failed_run_contributor_disposition` classifies
                        // from the typed error alone, and every failure that is
                        // not the never-started class is `Replayed`; the
                        // catch-all in `apply_failed_from_session_error` puts an
                        // ordinary run-boundary persistence failure there too.
                        // For a run that already reached its completed terminal
                        // that release is unsafe: the model call and the tools
                        // already ran, so the backlog resolution below would
                        // restage the same content and execute the turn again
                        // inside this process. Route it to the same fail-closed
                        // teardown handoff the typed
                        // `SessionDurableProjectionAuthorityUnknown` class uses,
                        // so the terminal publishes, the waiters resolve, and
                        // the shell is retired instead of being handed the work
                        // a second time.
                        //
                        // ORDERING CONSTRAINT - READ THIS BEFORE MOVING THE
                        // LINE BELOW. This witness must be captured here, ahead
                        // of `realize_runtime_loop_terminal_owned`, which fires
                        // the generated `RunFailed` update. That update sets
                        // `turn_terminal_run_id = Some(run_id)` unconditionally
                        // while preserving a pre-existing `Completed` outcome,
                        // so after it the exact-run half of the witness is true
                        // by construction and the conjunction collapses into a
                        // bare "outcome is Completed" - which the skipped
                        // turn-start classes can leave stale. Read after the
                        // realization, or read a second time downstream, and
                        // every failed run holding a preserved or stale
                        // `Completed` outcome is classified post-mutation and
                        // torn down: an ordinary transient failure would retire
                        // a live session instead of retrying it. The correctness
                        // of the whole arming rests on this ordering, so the
                        // capture consumes the driver guard rather than
                        // borrowing it; a later read has to take a fresh lock,
                        // and the realization cannot run while this one is held.
                        let completed_terminal_before_failure =
                            completed_terminal_witness_before_failure_realization(
                                d, cancelled, &run_id,
                            );
                        // Another writer holds the session store's fence,
                        // whatever class the failure has (a takeover first met
                        // at a commit fails it as an ordinary store error):
                        // the store refuses every write of this process from
                        // here on, so the session is torn down, nothing this
                        // teardown realizes for the session's inputs lands,
                        // and the store keeps them as last committed, pending,
                        // for the new owner to run. Every local waiter of an
                        // input the store keeps is told it stays queued, not
                        // that it ended, so no caller resubmits work the new
                        // owner runs.
                        let store_fence_lost = authority_binding.store_fence_lost();
                        // A run torn down because its store could not settle
                        // one of its writes (a round commit whose outcome
                        // stayed unknown: the teardown class) leaves the
                        // session's scope refusing every write until the realm
                        // is reopened. Nothing this teardown realizes for the
                        // session's inputs lands either, and the store keeps
                        // them as last committed, pending, for the next start:
                        // their waiters are told so, as at a lost fence.
                        let store_refuses_session = !store_fence_lost
                            && e.requires_runtime_teardown()
                            && authority_binding.store_refuses_session_until_reopen();
                        let teardown_required = e.requires_runtime_teardown()
                            || completed_terminal_before_failure
                            || store_fence_lost;
                        if teardown_required {
                            handoff.disposition =
                                RuntimeLoopTeardownDisposition::UnregisterRequired;
                        }
                        if store_fence_lost {
                            tracing::warn!(
                                session_id = %authority_binding.session_id,
                                %run_id,
                                "another writer holds the session store's fence; the session's \
                                 waiters are told their inputs stay queued for the new owner, and \
                                 the session is torn down"
                            );
                            answer_waiters_for_store_kept_inputs(driver, completions).await;
                        } else if store_refuses_session {
                            tracing::warn!(
                                session_id = %authority_binding.session_id,
                                %run_id,
                                "the session store refuses the session's writes until its realm \
                                 is reopened; the session's waiters are told their inputs stay \
                                 queued for the next start, and the session is torn down"
                            );
                            answer_waiters_for_store_kept_inputs(driver, completions).await;
                        }
                        // A resumed run whose executor answers that the
                        // session is unavailable is kept for the next start,
                        // as a graceful stop that requeues keeps a run it
                        // interrupts. The teardown's unregister begins with a
                        // graceful shutdown's default disposition, and the
                        // machine marks the run resumable under it, before
                        // the stop classifies any input: the stop then keeps
                        // the run's inputs bound to it and every eligible
                        // queued prompt queued, each with the stop's mark,
                        // and tells their waiters so. Nothing of the run is
                        // realized: no terminal, no input change, and its
                        // tail stays, so the failed-run route below never
                        // queues its inputs again over that tail. The
                        // suspension can only be asked once the registration
                        // drains for an unregister that requeues, so one the
                        // machine refuses takes the failed-run route under
                        // the unregister that stands. Where that unregister
                        // requeues, the route below ends the run's
                        // inputs with the run instead of handing them back:
                        // the stop would keep a prompt handed back to its
                        // lane, without its run, and the next start would
                        // run it from its beginning over rounds the run
                        // already committed.
                        let mut refused_keep_ends_inputs_with_the_run = false;
                        if dispatched_as_resumed_run
                            && session_unavailable_teardown(&e)
                            && !completed_terminal_before_failure
                            && !store_fence_lost
                            && !store_refuses_session
                        {
                            match authority_binding
                                .begin_durable_unregister_keeping_work(driver)
                                .await
                            {
                                Ok(()) => match keep_resumed_run_for_the_next_start(
                                    driver,
                                    authority_binding,
                                    &run_id,
                                )
                                .await
                                {
                                    KeptResumedRun::Kept => return true,
                                    KeptResumedRun::Refused {
                                        stop_requeues_queued_work,
                                    } => {
                                        refused_keep_ends_inputs_with_the_run =
                                            stop_requeues_queued_work;
                                    }
                                    KeptResumedRun::NotAsked => {}
                                },
                                Err(error) => tracing::error!(
                                    session_id = %authority_binding.session_id,
                                    %run_id,
                                    %error,
                                    "the teardown of a resumed run whose session is unavailable \
                                     could not begin an unregister that keeps the run; the run \
                                     ends with the teardown"
                                ),
                            }
                        }
                        let terminal_authority_guard = match authority_binding
                            .lock_current_driver_authority(driver, "runtime loop terminal failure")
                            .await
                        {
                            Ok(guard) => guard,
                            Err(_) => {
                                if let Some(completions) = completions.as_ref() {
                                    let mut completions = completions.lock().await;
                                    fail_completion_waiters(
                                        &mut completions,
                                        &input_ids,
                                        "runtime session unregistered before terminal failure",
                                    );
                                }
                                return true;
                            }
                        };
                        let contributor_disposition = failed_run_contributor_disposition(&e);
                        let executor_stopped = matches!(&e, CoreExecutorError::Stopped);
                        let legacy_machine_terminal =
                            matches!(&e, CoreExecutorError::TerminalFailure { .. });
                        let error_msg = e.to_string();
                        // The completion detail must be byte-identical to the
                        // one the failed-run realization stages on the input
                        // terminal-completion batch
                        // (`TurnErrorMetadata::runtime_apply_failure` over the
                        // apply-failure cause message, with the cause's typed
                        // reason). The completion authority refuses to deliver
                        // a payload whose digest differs from the staged
                        // candidate, so a second wording here would resolve the
                        // caller with `AuthorityUnavailable` instead of the
                        // typed reason the run terminal carries.
                        let completion_detail =
                            RunFailureCompletionDetail::of_apply_failure(&e.apply_failure_cause());
                        if executor_stopped || legacy_machine_terminal {
                            // `Stopped` and the legacy error-shaped terminal
                            // are fail-closed executor exits. Neither carries
                            // the required receipt/session witness, so neither
                            // may enter RunFailed/retry or consume an applied
                            // terminal. The sole failed-but-applied route is
                            // the successful `CoreApplyOutput` carrier above.
                            drop(terminal_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime executor stopped during run {run_id}: {error_msg}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                        // A run dispatched as a resumed run never takes the
                        // replay an ordinary run's failure takes: a call of
                        // its committed rounds may already have run, and its
                        // provisional tail stands. Where the loop would hand
                        // the failure over as replayable, the run is settled
                        // in the process instead: its inputs end with it in
                        // the commit of its terminal, its tail is closed as
                        // an interrupted run, and the loop goes on with the
                        // work queued beside it. A `Stopped` answer (the
                        // session service's own, above), a cancellation, a
                        // teardown and a registration that must reload keep
                        // their own routes.
                        //
                        // An ordinary run whose provisional tail holds
                        // committed work of the run takes the same
                        // settlement, for the same reason: the session layer
                        // kept that tail, and a replay would ask the model
                        // afresh from the committed body, without the rounds
                        // that may have carried a call out. The store is
                        // asked under this loop's driver lock, and only where
                        // the failure would otherwise be handed over as
                        // replayable. A store that cannot answer leaves the
                        // question open, so nothing of the run is settled:
                        // the session reloads, and the next start finds the
                        // run, its inputs and its tail as a crash at this
                        // point leaves them.
                        let replayable = !cancelled
                            && !teardown_required
                            && contributor_disposition
                                == crate::meerkat_machine::FailedRunContributorDisposition::Replayed;
                        let keeps_committed_work = if replayable && !dispatched_as_resumed_run {
                            match failed_run_tail_holds_committed_work(
                                driver,
                                &authority_binding.session_id,
                                &run_id,
                            )
                            .await
                            {
                                Ok(holds) => holds,
                                Err(error) => {
                                    tracing::error!(
                                        session_id = %authority_binding.session_id,
                                        %run_id,
                                        %error,
                                        "the provisional tail of a failed run could not be read; \
                                         the run is not settled in the process and the session \
                                         reloads"
                                    );
                                    // Marked while this loop still holds its
                                    // authority, through its own driver.
                                    mark_own_registration_for_reload(
                                        &*driver.lock().await,
                                        "failed_run_tail_read",
                                        format!(
                                            "the provisional tail of failed run {run_id} could \
                                             not be read: {error}"
                                        ),
                                    );
                                    fail_durable_outcome_unknown_waiters(
                                        completions,
                                        &input_ids,
                                        &run_id,
                                    )
                                    .await;
                                    drop(terminal_authority_guard);
                                    return true;
                                }
                            }
                        } else {
                            false
                        };
                        let settles_run_in_process =
                            replayable && (dispatched_as_resumed_run || keeps_committed_work);
                        // A resumed run whose keep the machine refused under
                        // a stop that requeues queued work is not settled here
                        // (the teardown goes on and the run's tail stands for
                        // the next start to close), but its inputs end with
                        // it for the same reason: none of them returns to a
                        // lane.
                        let contributor_disposition = if settles_run_in_process
                            || (refused_keep_ends_inputs_with_the_run
                                && contributor_disposition
                                    == crate::meerkat_machine::FailedRunContributorDisposition::Replayed)
                        {
                            crate::meerkat_machine::FailedRunContributorDisposition::EndedWithResumedRun
                        } else {
                            contributor_disposition
                        };
                        // Durable Steer inputs that joined this run: an
                        // unapplied or discarded append returns to its lane;
                        // a retained one is consumed now, because this run
                        // commits no boundary but its image keeps the append.
                        let join_resolution = match resolve_live_boundary_joins_for_terminal(
                            driver,
                            executor,
                            &authority_binding.session_id,
                            &run_id,
                        )
                        .await
                        {
                            // A steer that joined the settled run after
                            // its last round commit and that the core
                            // witnesses as applied is in the live image but
                            // not in the tail the close below commits, and
                            // the session continues from that commit: ending
                            // the steer as consumed, as below for a run whose
                            // image survives, would lose it. Its closure
                            // cannot be proved here, so nothing of the run is
                            // settled: the session reloads, and the next
                            // start finds the run, its inputs and the steer
                            // as a crash at this point leaves them. That
                            // holds for a resumed run and for an ordinary
                            // run whose tail holds committed work alike. An
                            // executor that reports a failed turn's image as
                            // not surviving (the persistent session service
                            // does) retains no join: its applied joins come
                            // back as discarded, and the close below is told
                            // them.
                            Ok(resolution)
                                if settles_run_in_process && !resolution.retained.is_empty() =>
                            {
                                tracing::error!(
                                    %run_id,
                                    retained = resolution.retained.len(),
                                    "a failed run that is settled in the process holds a steer \
                                     applied after its last round commit; the run is not settled \
                                     and the session reloads"
                                );
                                // Marked while this loop still holds its
                                // authority, through its own driver.
                                mark_own_registration_for_reload(
                                    &*driver.lock().await,
                                    if keeps_committed_work {
                                        "failed_run_applied_join"
                                    } else {
                                        "failed_resumed_run_applied_join"
                                    },
                                    format!(
                                        "failed run {run_id} holds a steer applied after its last \
                                         round commit"
                                    ),
                                );
                                fail_durable_outcome_unknown_waiters(
                                    completions,
                                    &input_ids,
                                    &run_id,
                                )
                                .await;
                                fail_durable_outcome_unknown_waiters(
                                    completions,
                                    &resolution.retained,
                                    &run_id,
                                )
                                .await;
                                drop(terminal_authority_guard);
                                return true;
                            }
                            Ok(resolution) => resolution,
                            Err(error) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "failed closed resolving durable live-boundary joins of a failed run"
                                );
                                drop(terminal_authority_guard);
                                return stop_runtime_loop_executor_from_dsl_effect(
                                        driver,
                                        completions,
                                        executor,
                                        format!(
                                            "runtime durable live-boundary join resolution failed for run {run_id}: {error}"
                                        ),
                                        handoff,
                                        turn_finalization_guard,
                                    )
                                    .await;
                            }
                        };
                        if let Err(error) = consume_retained_live_boundary_joins_without_commit(
                            driver,
                            completions,
                            &run_id,
                            &join_resolution.retained,
                            &authority_binding.session_id,
                        )
                        .await
                        {
                            tracing::error!(
                                %run_id,
                                %error,
                                "failed closed consuming retained durable live-boundary joins of a failed run"
                            );
                            drop(terminal_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime retained durable live-boundary consumption failed for run {run_id}: {error}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                        if let Err(error) = cancel_stopped_live_boundary_joins(
                            driver,
                            completions,
                            &run_id,
                            &join_resolution.stopped,
                        )
                        .await
                        {
                            tracing::error!(
                                %run_id,
                                %error,
                                "failed closed cancelling durable live-boundary joins of a stopped run"
                            );
                            // The stopped joins are not batch contributors, so
                            // no teardown path resolves their waiters: fail
                            // them now so a waiting stop sees a typed error.
                            if let Some(completions) = completions.as_ref() {
                                let mut completions = completions.lock().await;
                                fail_completion_waiters(
                                    &mut completions,
                                    &join_resolution.stopped,
                                    format!(
                                        "runtime stopped-run durable join cancellation failed: {error}"
                                    ),
                                );
                            }
                            drop(terminal_authority_guard);
                            return stop_runtime_loop_executor_from_dsl_effect(
                                driver,
                                completions,
                                executor,
                                format!(
                                    "runtime stopped-run durable join cancellation failed for run {run_id}: {error}"
                                ),
                                handoff,
                                turn_finalization_guard,
                            )
                            .await;
                        }
                        let has_directed_inputs = !directed_interaction_ids.is_empty();
                        let nondirected_input_ids = if cancelled && has_directed_inputs {
                            Vec::new()
                        } else {
                            nondirected_completion_input_ids(&input_ids, &directed_interaction_ids)
                        };
                        let terminalization = if cancelled {
                            OwnedRuntimeLoopTerminalization::Cancelled
                        } else {
                            OwnedRuntimeLoopTerminalization::Failed {
                                failure: e.apply_failure_cause(),
                                contributor_disposition,
                            }
                        };
                        let (terminal_authority_guard, terminalization_outcome) =
                            match realize_runtime_loop_terminal_owned(
                                terminal_authority_guard,
                                std::sync::Arc::clone(teardown_slot),
                                std::sync::Arc::clone(driver),
                                run_id.clone(),
                                nondirected_input_ids.clone(),
                                has_directed_inputs,
                                terminalization,
                                authority_binding.commit_deadline(),
                            )
                            .await
                            {
                                Ok(OwnedRuntimeLoopChildWait::Settled(guard, outcome)) => {
                                    (guard, outcome)
                                }
                                Ok(OwnedRuntimeLoopChildWait::PastDeadline) => {
                                    tracing::error!(
                                        %run_id,
                                        "runtime failure terminalization passed its durable outcome deadline; the session needs a reload"
                                    );
                                    fail_durable_outcome_unknown_waiters(
                                        completions,
                                        &input_ids,
                                        &run_id,
                                    )
                                    .await;
                                    return true;
                                }
                                Err(error) => {
                                    tracing::error!(
                                        %run_id,
                                        %error,
                                        "owned runtime failure terminalization ended without an outcome"
                                    );
                                    return true;
                                }
                            };
                        match terminalization_outcome {
                            OwnedRuntimeLoopTerminalizationOutcome::Persisted => {
                                authority_binding.release_ended_run_tool_markers(&run_id);
                                if dispatched_as_resumed_run {
                                    authority_binding.owe_ended_run_evidence(&run_id).await;
                                }
                                // A failed run settled in the process (a
                                // resumed run, or an ordinary run whose tail
                                // holds committed work): its failure is
                                // committed now with its inputs ended, so its
                                // tail is closed as an interrupted run before
                                // anything else runs. A run's exit writes its
                                // closing save without a cursor, so its tail
                                // may no longer name its inputs: the close is
                                // told the inputs that ended with the run,
                                // its batch and the steers that joined it and
                                // that the core witnesses as applied to the
                                // image that did not survive. That closing
                                // save holds such a steer's content, and the
                                // join resolution above put the steer back in
                                // its lane; told of it, the close consumes it
                                // with the run and this driver adopts that
                                // terminal, so its content is in the history
                                // once and never runs again. A tail that
                                // still carries its cursor is judged by the
                                // cursor, which lists no such steer: it then
                                // takes a turn of its own. A close that
                                // leaves the tail standing ends the loop for
                                // a reload.
                                let ended_with_the_run = settles_run_in_process.then(|| {
                                    input_ids
                                        .iter()
                                        .chain(join_resolution.discarded.iter())
                                        .cloned()
                                        .collect::<Vec<_>>()
                                });
                                if settles_run_in_process
                                    && close_failed_resumed_run_tail(
                                        driver,
                                        completions,
                                        authority_binding,
                                        &run_id,
                                        ended_with_the_run.as_deref(),
                                        if dispatched_as_resumed_run {
                                            "failed_resumed_run_tail_close"
                                        } else {
                                            "failed_run_tail_close"
                                        },
                                    )
                                    .await
                                {
                                    // The run's terminal is committed and its
                                    // inputs ended; the session reloads before
                                    // anything else runs.
                                    answer_failed_run_waiters_process_locally(
                                        driver,
                                        completions,
                                        &input_ids,
                                        &run_id,
                                        completion_detail.clone(),
                                    )
                                    .await;
                                    drop(terminal_authority_guard);
                                    return true;
                                }
                                // The cancel dropped the run future, so the
                                // run's last round commit is still the store's
                                // provisional tail. The cancellation is
                                // committed now (no current run, the run's
                                // inputs abandoned): close that tail as an
                                // interrupted run before anything else runs,
                                // so the session's next save and next run do
                                // not meet it. A suspension never reaches this
                                // arm.
                                if cancelled {
                                    let mut driver = driver.lock().await;
                                    driver
                                        .settle_cancelled_run_tail(
                                            &authority_binding.session_id,
                                            &run_id,
                                        )
                                        .await;
                                    // A committed settle consumed the inputs
                                    // the tail's cursor lists. The cancel may
                                    // have requeued one of them (a join whose
                                    // live image it dropped); adopt it, so the
                                    // loop never runs that content again.
                                    if let Err(error) = driver
                                        .adopt_settled_cancelled_run_inputs(&run_id, completions)
                                        .await
                                    {
                                        tracing::warn!(
                                            %run_id,
                                            %error,
                                            "the cancelled run's settled inputs were not adopted"
                                        );
                                    }
                                }
                            }
                            OwnedRuntimeLoopTerminalizationOutcome::Rejected(error) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "failed to persist runtime terminalization"
                                );
                                // Nothing else answers the run's waiters on this
                                // path: the stop below tears the session down,
                                // and the unregister that would answer them waits
                                // on a gate the degraded session keeps. Answer them
                                // now with the run's failure, through the
                                // machine's process-local completion authority,
                                // which writes nothing; the inputs stay as the
                                // store holds them, for the reload.
                                if let Some(completions) = completions {
                                    let driver_guard = driver.lock().await;
                                    let mut registry = completions.lock().await;
                                    if let Err(wait_error) =
                                        resolve_process_local_failed_run_waiters(
                                            &driver_guard,
                                            &mut registry,
                                            input_ids.clone(),
                                            &run_id,
                                            completion_detail.clone(),
                                        )
                                    {
                                        fail_completion_waiters(
                                            &mut registry,
                                            &input_ids,
                                            wait_error.to_string(),
                                        );
                                    }
                                }
                                drop(terminal_authority_guard);
                                return stop_runtime_loop_executor_from_dsl_effect(
                                    driver,
                                    completions,
                                    executor,
                                    format!("runtime failure snapshot failed: {error}"),
                                    handoff,
                                    turn_finalization_guard,
                                )
                                .await;
                            }
                            OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt(
                                error,
                            ) => {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "runtime terminalization recovery carrier became corrupt"
                                );
                                drop(terminal_authority_guard);
                                return true;
                            }
                        }
                        let mut terminal_authority_guard = Some(terminal_authority_guard);
                        if cancelled {
                            let Some(publication_authority_guard) = terminal_authority_guard.take()
                            else {
                                tracing::error!(
                                    %run_id,
                                    "cancelled completion lost its terminal authority guard"
                                );
                                return true;
                            };
                            if let Err(error) =
                                finalize_publish_and_resolve_runtime_terminals(
                                    driver,
                                    &post_commit_hooks,
                                    completions,
                                    publication_authority_guard,
                                    teardown_slot,
                                    executor,
                                    &input_ids,
                                    &directed_interaction_ids,
                                    &run_id,
                                    crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
                                    None,
                                    crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                                    None,
                                )
                                .await
                            {
                                tracing::error!(
                                    %run_id,
                                    error = %error,
                                    "failed to durably publish directed cancellation terminal"
                                );
                                if !has_directed_inputs {
                                    return true;
                                }
                                if drain_recovered_interaction_terminal_outboxes_until_clear(
                                    driver,
                                    completions,
                                    executor,
                                    authority_binding,
                                    true,
                                    RuntimeProjectionRecoveryAuthority::RuntimeLoop,
                                )
                                .await
                                {
                                    return true;
                                }
                            }
                            if has_directed_inputs
                                && let Err(error) = teardown_slot
                                    .clear_owned_terminalization_directed_drain(&run_id)
                            {
                                tracing::error!(
                                    %run_id,
                                    %error,
                                    "cancelled directed drain lost its recovery carrier"
                                );
                                return true;
                            }
                        } else {
                            if has_directed_inputs {
                                let Some(drain_authority_guard) = terminal_authority_guard.as_ref()
                                else {
                                    tracing::error!(
                                        %run_id,
                                        "runtime failure lost authority before directed drain"
                                    );
                                    return true;
                                };
                                if let Err(error) =
                                    drain_recovered_interaction_terminal_outboxes_under_authority(
                                        driver,
                                        &post_commit_hooks,
                                        completions,
                                        executor,
                                        drain_authority_guard,
                                    )
                                    .await
                                {
                                    tracing::error!(
                                        %run_id,
                                        %error,
                                        "runtime failure directed terminal drain remains pending"
                                    );
                                    drop(terminal_authority_guard.take());
                                    if drain_recovered_interaction_terminal_outboxes_until_clear(
                                        driver,
                                        completions,
                                        executor,
                                        authority_binding,
                                        true,
                                        RuntimeProjectionRecoveryAuthority::RuntimeLoop,
                                    )
                                    .await
                                    {
                                        return true;
                                    }
                                }
                                if let Err(error) = teardown_slot
                                    .clear_owned_terminalization_directed_drain(&run_id)
                                {
                                    tracing::error!(
                                        %run_id,
                                        %error,
                                        "runtime failure directed drain lost its recovery carrier"
                                    );
                                    return true;
                                }
                            }
                            if !nondirected_input_ids.is_empty() {
                                if terminal_authority_guard.is_none() {
                                    terminal_authority_guard = match authority_binding
                                        .lock_current_driver_authority(
                                            driver,
                                            "runtime failure non-directed completion recovery",
                                        )
                                        .await
                                    {
                                        Ok(guard) => Some(guard),
                                        Err(_) => return true,
                                    };
                                }
                                let Some(completion_authority_guard) =
                                    terminal_authority_guard.take()
                                else {
                                    tracing::error!(
                                        %run_id,
                                        "runtime failure completion lost its terminal authority guard"
                                    );
                                    return true;
                                };
                                if let Err(error) = resolve_machine_terminal_completion_waiters(
                                    driver,
                                    completions,
                                    completion_authority_guard,
                                    teardown_slot,
                                    &nondirected_input_ids,
                                    &run_id,
                                    completion_detail.clone(),
                                )
                                .await
                                {
                                    tracing::error!(%run_id, %error, "failed completion remains pending for recovery");
                                    return true;
                                }
                            }
                        }
                        if teardown_required {
                            // This is an ownership handoff, not a retryable
                            // failed batch. Returning exits the loop; its RAII
                            // guard publishes the exact executor before the
                            // watcher starts canonical unregister. Calling
                            // unregister from inside CoreExecutor::apply would
                            // self-join this loop.
                            drop(terminal_authority_guard);
                            if let Err(error) = authority_binding
                                .begin_durable_unregister_for_teardown(driver)
                                .await
                            {
                                tracing::error!(
                                    session_id = %authority_binding.session_id,
                                    %error,
                                    "teardown-required apply could not persist BeginUnregister before loop handoff"
                                );
                            }
                            return true;
                        }
                        // The stop path inside the backlog resolution can
                        // re-enter the machine — never call it under the
                        // authority guard (ask 21c deadlock pattern).
                        drop(terminal_authority_guard);
                        // A settled resumed run's batch ended with the run:
                        // none of it is in a lane, so nothing is deferred and
                        // the lanes alone decide whether the loop goes on.
                        let rolled_back_input_ids: &[InputId] = if settles_run_in_process {
                            &[]
                        } else {
                            &input_ids
                        };
                        match resolve_failed_batch_backlog(
                            driver,
                            completions,
                            executor,
                            rolled_back_input_ids,
                            cancelled.then_some(&run_id),
                            handoff,
                            turn_finalization_guard,
                        )
                        .await
                        {
                            FailedBatchBacklogOutcome::ContinueProcessing => continue,
                            FailedBatchBacklogOutcome::Park => return false,
                            FailedBatchBacklogOutcome::Stopped(should_stop) => {
                                return should_stop;
                            }
                        }
                    }
                }
            }
            RuntimeLoopDequeueOutcome::AuthorityMismatch { input_ids, reason } => {
                if let Some(completions) = completions.as_ref() {
                    let mut completions = completions.lock().await;
                    fail_completion_waiters(&mut completions, &input_ids, reason.clone());
                }
                drop(queue_authority_guard);
                return stop_runtime_loop_executor_from_dsl_effect(
                    driver,
                    completions,
                    executor,
                    reason,
                    handoff,
                    turn_finalization_guard,
                )
                .await;
            }
            RuntimeLoopDequeueOutcome::RetainedResumesRefused { input_ids } => {
                // Ended under the queue authority, each in its own durable
                // commit and owed as it commits, before anything else is
                // planned; published once that authority is released.
                let ended = driver
                    .lock()
                    .await
                    .settle_refused_queued_resumes(
                        &input_ids,
                        REFUSED_RETAINED_RESUME_REASON,
                        || refused_resume_terminals.owe(),
                    )
                    .await;
                drop(queue_authority_guard);
                let published = publish_refused_retained_resumes(
                    driver,
                    completions,
                    &*executor,
                    &ended.settled,
                    REFUSED_RETAINED_RESUME_REASON,
                )
                .await;
                refused_resume_terminals.release();
                if let Some(error) = ended.failure.or(published.err()) {
                    let reason =
                        format!("refused retained-work resumes could not be settled: {error}");
                    tracing::error!(%error, "failed closed settling refused retained-work resumes");
                    if let Some(completions) = completions.as_ref() {
                        let mut completions = completions.lock().await;
                        fail_completion_waiters(&mut completions, &input_ids, reason.clone());
                    }
                    return stop_runtime_loop_executor_from_dsl_effect(
                        driver,
                        completions,
                        executor,
                        reason,
                        handoff,
                        turn_finalization_guard,
                    )
                    .await;
                }
                continue;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::input::*;
    use chrono::Utc;
    use meerkat_core::lifecycle::run_primitive::{
        ConversationAppend, ConversationAppendRole, CoreRenderable, PeerResponseTerminalApplyIntent,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::Duration;

    use meerkat_core::ops_lifecycle::{
        OperationKind, OperationResult, OperationSource, OperationSpec, OpsLifecycleRegistry,
    };
    use meerkat_core::types::SessionId;

    const TEST_PEER_RESPONSE_ROUTE_ID: &str = "11111111-1111-4111-8111-111111111111";
    const TEST_PEER_RESPONSE_REQUEST_ID: &str = "22222222-2222-4222-8222-222222222222";
    const TEST_PEER_RESPONSE_REQUEST_ID_2: &str = "33333333-3333-4333-8333-333333333333";

    /// Test-only supported-floor encoder. Full-body materialization is
    /// deliberate here: it constructs exact released 0.8.10 ingress bytes,
    /// never a current runtime persistence path.
    fn encode_as_released_0810_compaction_fixture(
        session: &meerkat_core::Session,
    ) -> serde_json::Value {
        let history = session
            .validated_transcript_history_state()
            .unwrap()
            .expect("fixture rewrite graph exists");
        assert_eq!(
            history.digest_format(),
            3,
            "fixture source must exercise the current transcript format"
        );
        assert_eq!(history.commit_count(), 1, "fixture has one rewrite");
        let commit = history.last_commit().expect("fixture rewrite commit");
        let (start, end) = commit.selection.bounds();
        let mut released_commit = serde_json::to_value(commit).unwrap();
        released_commit
            .as_object_mut()
            .unwrap()
            .remove("rewrite_generation");
        released_commit["selection"] = serde_json::json!({
            "type": "compaction_message_range",
            "range": { "start": start, "end": end }
        });
        let released_graph = serde_json::json!({
            "head": history.head(),
            "commits": [released_commit],
            "revisions": [
                history.materialize_revision(&commit.parent_revision).unwrap(),
                history.materialize_revision(&commit.revision).unwrap(),
            ],
            "digest_format": 2,
        });
        let mut encoded = serde_json::to_value(session).unwrap();
        encoded["version"] = serde_json::json!(2);
        encoded["metadata"][meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY] = released_graph;
        encoded["metadata"]
            .as_object_mut()
            .unwrap()
            .remove(meerkat_core::SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
        encoded
    }

    #[test]
    fn compatibility_checkpoint_clears_exact_finalized_compaction_intent() {
        let mut session = meerkat_core::Session::new();
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("verbose context one"),
        ));
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("verbose context two"),
        ));
        let parent = session.transcript_revision().unwrap();
        session
            .commit_transcript_rewrite(
                meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![meerkat_core::types::Message::User(
                    meerkat_core::types::UserMessage::compaction_summary("compacted context"),
                )],
                meerkat_core::TranscriptRewriteReason::new("compaction"),
                Some("runtime-loop-checkpoint-test".to_string()),
                Some(parent),
            )
            .unwrap();
        let encoded = encode_as_released_0810_compaction_fixture(&session);
        let encoded = serde_json::to_vec(&encoded).unwrap();
        let imported = meerkat_core::import_released_0810_session(&encoded).unwrap();
        let (mut session, _import_receipt) = imported.into_parts();
        let commit = session
            .validated_transcript_history_state()
            .unwrap()
            .unwrap()
            .last_commit()
            .unwrap()
            .clone();
        let intent = meerkat_core::CompactionProjectionIntent {
            projection: serde_json::from_value(serde_json::json!({
                "session_id": session.id(),
                "parent_revision": &commit.parent_revision,
                "revision": &commit.revision,
                "commit_fingerprint": "sha256:bc151128bd2f8e459c3b111114ca86f1a6270b048a971fffb6d86a032d61eaa7",
            }))
            .unwrap(),
            summary_tokens: 1,
            messages_before: 2,
            messages_after: 1,
            summary_source: None,
            estimated_history_tokens_after: None,
            instruction_snapshot: None,
        };
        session
            .add_compaction_projection_intent(intent.clone())
            .unwrap();
        let stale_pre_finalize = serde_json::to_vec(&session).unwrap();

        let cleaned = compatibility_checkpoint_after_compaction_finalize(
            Arc::new(stale_pre_finalize),
            &[intent],
        )
        .unwrap();
        let recovered: meerkat_core::Session = serde_json::from_slice(&cleaned).unwrap();
        assert!(
            recovered
                .compaction_projection_intents()
                .unwrap()
                .is_empty(),
            "compatibility checkpoint bytes must not reintroduce a finalized intent on cold resume"
        );
    }

    #[test]
    fn terminal_recovery_classifies_stale_and_corrupt_authority_as_non_retryable() {
        assert!(matches!(
            InteractionTerminalPublicationError::from_driver(
                "reload",
                crate::RuntimeDriverError::MaterializationRegistrationNotCurrent {
                    session_id: meerkat_core::SessionId::new(),
                },
            ),
            InteractionTerminalPublicationError::StaleAuthority(_)
        ));
        assert!(matches!(
            InteractionTerminalPublicationError::from_driver(
                "reload",
                crate::RuntimeDriverError::MaterializationRegistrationOwned {
                    session_id: meerkat_core::SessionId::new(),
                },
            ),
            InteractionTerminalPublicationError::Retryable(_)
        ));
        let stale = InteractionTerminalPublicationError::from_driver(
            "phase CAS",
            crate::RuntimeDriverError::StaleAuthority {
                reason: "superseded".to_string(),
            },
        );
        assert!(matches!(
            stale,
            InteractionTerminalPublicationError::StaleAuthority(_)
        ));

        let corrupt = InteractionTerminalPublicationError::from_generated_authority(
            "generated result",
            crate::RuntimeDriverError::Internal("impossible result class".to_string()),
        );
        assert!(matches!(
            corrupt,
            InteractionTerminalPublicationError::Corrupt(_)
        ));
    }

    fn background_spec(name: &str) -> OperationSpec {
        OperationSpec {
            id: meerkat_core::ops_lifecycle::OperationId::new(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: SessionId::new(),
            display_name: name.into(),
            source_label: "runtime-loop-test".into(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        }
    }

    fn mob_child_spec(name: &str) -> OperationSpec {
        let child_session_id = SessionId::new();
        OperationSpec {
            id: meerkat_core::ops_lifecycle::OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: name.into(),
            source_label: "runtime-loop-test".into(),
            operation_source: Some(OperationSource::session_child(child_session_id.clone())),
            child_session_id: Some(child_session_id),
            expect_peer_channel: true,
        }
    }

    fn op_result(id: &meerkat_core::ops_lifecycle::OperationId, content: &str) -> OperationResult {
        OperationResult {
            id: id.clone(),
            content: content.into(),
            is_error: false,
            duration_ms: 42,
            tokens_used: 7,
        }
    }

    fn make_shared_ephemeral_driver(runtime_id: &str) -> crate::meerkat_machine::SharedDriver {
        Arc::new(crate::tokio::sync::Mutex::new(
            crate::meerkat_machine::DriverEntry::Ephemeral(
                crate::driver::ephemeral::EphemeralRuntimeDriver::new(
                    crate::identifiers::LogicalRuntimeId::new(runtime_id),
                ),
            ),
        ))
    }

    fn stop_runtime_executor_effect(reason: &str) -> crate::effect::RuntimeEffect {
        crate::effect::runtime_effect_for_test(
            crate::meerkat_machine::dsl::RuntimeEffectKind::StopRuntimeExecutor,
            reason,
        )
    }

    struct WholeBlobFinalizationProbe {
        snapshot_calls: Arc<AtomicUsize>,
        authority_ack: Option<(u64, String)>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for WholeBlobFinalizationProbe {
        async fn apply(
            &mut self,
            _run_id: meerkat_core::lifecycle::RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::CoreExecutorError,
        > {
            unreachable!("WholeBlob finalization regression does not apply queued work")
        }

        async fn checkpoint_committed_session_snapshot(
            &mut self,
            _session_snapshot: Arc<Vec<u8>>,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.snapshot_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn acknowledge_committed_session_boundary(
            &mut self,
            authority: &meerkat_core::CommittedSessionBoundaryAuthority,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            match authority {
                meerkat_core::CommittedSessionBoundaryAuthority::WholeBlob {
                    committed_store_revision,
                    committed_blob_sha256,
                    ..
                } => {
                    self.authority_ack =
                        Some((*committed_store_revision, committed_blob_sha256.clone()));
                    Ok(())
                }
                other => Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                    format!("WholeBlob finalization probe received {other:?}"),
                )),
            }
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn ordinary_whole_blob_finalization_uses_exact_authority_not_document_checkpoint() {
        let session = Arc::new(meerkat_core::Session::new());
        let boundary = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(
            Arc::clone(&session),
        )
        .expect("seal typed WholeBlob boundary");
        let prepared_digest = boundary
            .whole_blob_artifact()
            .expect("materialize exact prepared artifact")
            .row_sha256_token()
            .to_string();
        let authority = crate::store::WholeBlobStoreAuthority::issued(
            session.id().clone(),
            7,
            prepared_digest.clone(),
        )
        .expect("issue matching store authority");
        let result = crate::store::PreparedRuntimeSessionCommitResult::committed(
            crate::store::RuntimeSessionAuthority::WholeBlob(authority),
        );
        let snapshot_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = WholeBlobFinalizationProbe {
            snapshot_calls: Arc::clone(&snapshot_calls),
            authority_ack: None,
        };

        publish_committed_session_boundary(&mut executor, None, Some(&result), Some(&boundary))
            .await
            .expect("matching store authority finalizes");

        assert_eq!(
            snapshot_calls.load(Ordering::SeqCst),
            0,
            "ordinary finalization must not hand the O(document) body to the executor"
        );
        assert_eq!(
            executor.authority_ack,
            Some((7, prepared_digest.clone())),
            "executor must receive the exact store-issued revision/digest"
        );

        let mismatched = crate::store::PreparedRuntimeSessionCommitResult::committed(
            crate::store::RuntimeSessionAuthority::WholeBlob(
                crate::store::WholeBlobStoreAuthority::issued(
                    session.id().clone(),
                    8,
                    format!("row-sha256:{}", "0".repeat(64)),
                )
                .expect("issue mismatched authority"),
            ),
        );
        executor.authority_ack = None;
        let error = publish_committed_session_boundary(
            &mut executor,
            None,
            Some(&mismatched),
            Some(&boundary),
        )
        .await
        .expect_err("mismatched store authority must fail before executor acknowledgement");
        assert!(
            error
                .to_string()
                .contains("differed from the exact prepared artifact")
        );
        assert_eq!(executor.authority_ack, None);
        assert_eq!(snapshot_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn ephemeral_whole_blob_finalization_requires_no_store_authority() {
        let session = Arc::new(meerkat_core::Session::new());
        let boundary = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(session)
            .expect("seal ephemeral session boundary");
        let snapshot_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = WholeBlobFinalizationProbe {
            snapshot_calls: Arc::clone(&snapshot_calls),
            authority_ack: None,
        };

        publish_committed_session_boundary(&mut executor, None, None, Some(&boundary))
            .await
            .expect("ephemeral driver has no store-issued session authority");

        assert_eq!(executor.authority_ack, None);
        assert_eq!(snapshot_calls.load(Ordering::SeqCst), 0);
    }

    struct BoundaryCancelFailingExecutor {
        cancel_calls: Arc<AtomicUsize>,
        stop_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for BoundaryCancelFailingExecutor {
        async fn apply(
            &mut self,
            _run_id: meerkat_core::lifecycle::RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::CoreExecutorError,
        > {
            unreachable!("effect handoff regression does not apply queued work")
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.cancel_calls.fetch_add(1, Ordering::SeqCst);
            Err(
                meerkat_core::lifecycle::CoreExecutorError::control_failed_runtime(
                    "synthetic missing session actor",
                ),
            )
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct RejectedAbortTeardownProjectionProbe {
        abort_calls: Arc<AtomicUsize>,
        reconcile_calls: Arc<AtomicUsize>,
        discarded: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for RejectedAbortTeardownProjectionProbe {
        async fn apply(
            &mut self,
            _run_id: meerkat_core::lifecycle::RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::CoreExecutorError,
        > {
            unreachable!("teardown projection recovery does not apply queued work")
        }

        async fn reconcile_committed_compaction_projections(
            &mut self,
            _intents: &[meerkat_core::CompactionProjectionIntent],
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.reconcile_calls.fetch_add(1, Ordering::SeqCst);
            if self.discarded.load(Ordering::SeqCst) {
                return Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                    "post-discard compaction reconciliation must not run".to_string(),
                ));
            }
            Ok(())
        }

        async fn abort_rejected_run_projections(
            &mut self,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.abort_calls.fetch_add(1, Ordering::SeqCst);
            self.discarded.store(true, Ordering::SeqCst);
            Ok(())
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn rejected_abort_teardown_skips_post_discard_empty_reconciliation() {
        let driver = make_shared_ephemeral_driver("rejected-abort-teardown-projections");
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let run_id = RunId::new();
        teardown_slot
            .stage_owned_commit_in_flight(&run_id)
            .expect("stage rejected commit cleanup carrier");
        teardown_slot
            .mark_owned_commit_rejected_abort_pending(&run_id)
            .expect("publish rejected-abort cleanup phase");

        let abort_calls = Arc::new(AtomicUsize::new(0));
        let reconcile_calls = Arc::new(AtomicUsize::new(0));
        let discarded = Arc::new(AtomicBool::new(false));
        let mut executor = RejectedAbortTeardownProjectionProbe {
            abort_calls: Arc::clone(&abort_calls),
            reconcile_calls: Arc::clone(&reconcile_calls),
            discarded: Arc::clone(&discarded),
        };
        let recovery = RuntimeLoopRecoveryContext {
            authority_binding: RuntimeLoopAuthorityBinding::detached_for_test(),
            completions: None,
        };

        recover_committed_runtime_projections_before_teardown(
            &driver,
            &mut executor,
            &teardown_slot,
            &recovery,
        )
        .await
        .expect("rejected projection cleanup must converge without an actorless reconcile");

        assert!(discarded.load(Ordering::SeqCst));
        assert_eq!(abort_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            reconcile_calls.load(Ordering::SeqCst),
            0,
            "whole-run abort already settled the authoritative empty outbox"
        );
        assert!(
            teardown_slot.owned_commit_cleanup_state().is_none(),
            "successful cleanup must clear the exact rejected-commit carrier"
        );
    }

    #[tokio::test]
    async fn teardown_publication_notify_race_does_not_miss_wakeups() {
        for _ in 0..256 {
            let slot = RuntimeLoopTeardownSlot::pending();
            let stop_calls = Arc::new(AtomicUsize::new(0));
            let apply_calls = Arc::new(AtomicUsize::new(0));
            let guard = RuntimeLoopHandoffGuard::new(
                Arc::clone(&slot),
                Box::new(
                    crate::control_plane::test_support::StopFailingExecutor::new(
                        stop_calls,
                        apply_calls,
                    ),
                ),
            );
            let waiter = {
                let slot = Arc::clone(&slot);
                tokio::spawn(async move { slot.wait_until_published().await })
            };
            tokio::task::yield_now().await;
            drop(guard);
            tokio::time::timeout(Duration::from_secs(1), waiter)
                .await
                .expect("teardown publication waiter must not miss notify_waiters")
                .expect("teardown publication waiter task must not panic");
        }
    }

    #[tokio::test]
    async fn startup_guard_fails_waiter_on_pre_ready_exit() {
        let startup = RuntimeLoopStartupSlot::pending();
        drop(RuntimeLoopStartupGuard::new(Arc::clone(&startup)));

        let error = tokio::time::timeout(Duration::from_secs(1), startup.wait())
            .await
            .expect("pre-ready exit must publish startup failure")
            .expect_err("pre-ready exit cannot be reported as ready");
        assert!(
            error
                .to_string()
                .contains("exited before startup reconciliation completed")
        );
    }

    #[tokio::test]
    async fn startup_guard_fails_waiter_when_task_is_aborted_before_ready() {
        let startup = RuntimeLoopStartupSlot::pending();
        let startup_guard = RuntimeLoopStartupGuard::new(Arc::clone(&startup));
        let task = tokio::spawn(async move {
            let _startup_guard = startup_guard;
            std::future::pending::<()>().await;
        });
        task.abort();
        let _ = task.await;

        let error = tokio::time::timeout(Duration::from_secs(1), startup.wait())
            .await
            .expect("aborted pre-ready task must publish startup failure")
            .expect_err("aborted pre-ready task cannot be reported as ready");
        assert!(
            error
                .to_string()
                .contains("exited before startup reconciliation completed")
        );
    }

    #[test]
    fn handoff_guard_is_unserved_even_when_loop_future_is_never_polled() {
        let slot = RuntimeLoopTeardownSlot::pending();
        let guard = RuntimeLoopHandoffGuard::new(
            Arc::clone(&slot),
            Box::new(
                crate::control_plane::test_support::StopFailingExecutor::new(
                    Arc::new(AtomicUsize::new(0)),
                    Arc::new(AtomicUsize::new(0)),
                ),
            ),
        );
        let never_polled = async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        };

        // Dropping an unpolled spawned future drops its captures without ever
        // executing the async body.  The handoff must still report that its
        // serving gate never opened.
        drop(never_polled);
        assert_eq!(
            slot.disposition(),
            RuntimeLoopTeardownDisposition::UnservedAttachment
        );
        assert!(
            !slot.disposition().requires_unregister(),
            "the exact startup/pending owner must choose boundary-aware cleanup"
        );
    }

    #[tokio::test]
    async fn unregister_error_before_loop_publication_replays_stop_receipt_and_keeps_retry() {
        let slot = RuntimeLoopTeardownSlot::pending();
        let (stop_completion, stop_result) = tokio::sync::oneshot::channel();
        let retained_error = crate::RuntimeDriverError::Internal(
            "synthetic BeginUnregister persistence failure".into(),
        );

        // The unregister supervisor can publish this result before a blocked
        // loop returns from apply and deposits its executor.
        slot.acknowledge_unregister_result(Err(retained_error.clone()));
        slot.publish(RuntimeLoopExitHandoff {
            executor: Box::new(
                crate::control_plane::test_support::StopFailingExecutor::new(
                    Arc::new(AtomicUsize::new(0)),
                    Arc::new(AtomicUsize::new(0)),
                ),
            ),
            terminal: RuntimeLoopTerminalHandoff {
                stop_completion: Some(stop_completion).into(),
                ..RuntimeLoopTerminalHandoff::default()
            },
        });

        let observed = tokio::time::timeout(Duration::from_secs(1), stop_result)
            .await
            .expect("late-published stop receipt must not hang")
            .expect("stop receipt sender must remain owned until replay")
            .expect_err("the retained unregister failure must be replayed exactly");
        assert_eq!(observed.to_string(), retained_error.to_string());

        let state = slot
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let RuntimeLoopTeardownState::Ready(handoff) = &*state else {
            panic!("failed pre-publication unregister must retain the exact executor for retry");
        };
        assert!(handoff.terminal.stop_completion.is_empty());
        assert!(
            handoff.terminal.executor_stop_retry_reason.is_some(),
            "replaying the caller acknowledgement must not erase the stop-hook obligation"
        );
    }

    #[tokio::test]
    async fn handoff_guard_drop_on_early_return_executes_required_stop_hook() {
        let slot = RuntimeLoopTeardownSlot::pending();
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let guard = RuntimeLoopHandoffGuard::new(
            Arc::clone(&slot),
            Box::new(
                crate::control_plane::test_support::ApplyFailingExecutor::new(
                    Arc::new(AtomicUsize::new(0)),
                    Arc::clone(&stop_calls),
                ),
            ),
        );
        drop(guard); // models an early cursor-authority error return

        {
            let state = slot
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let RuntimeLoopTeardownState::Ready(handoff) = &*state else {
                panic!("early return must publish the exact executor");
            };
            assert!(handoff.terminal.executor_stop_retry_reason.is_some());
        }

        slot.cleanup_once(&make_shared_ephemeral_driver("early-return-stop-hook"))
            .await
            .expect("unregister cleanup must realize the retained stop obligation");
        assert_eq!(stop_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failed_boundary_cancel_retains_canonical_stop_before_cleanup() {
        let driver = make_shared_ephemeral_driver("boundary-cancel-stop-handoff");
        let cancel_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = BoundaryCancelFailingExecutor {
            cancel_calls: Arc::clone(&cancel_calls),
            stop_calls: Arc::clone(&stop_calls),
        };
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let should_stop = apply_runtime_loop_effect_and_record_handoff(
            &driver,
            None,
            &mut executor,
            crate::effect::runtime_effect_for_test(
                crate::meerkat_machine::dsl::RuntimeEffectKind::CancelAfterBoundary,
                "boundary cancel",
            ),
            &mut terminal_handoff,
            None,
        )
        .await;

        assert!(should_stop, "failed boundary cancel must stop the loop");
        assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);
        assert!(
            terminal_handoff
                .executor_stop_retry_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("failed before canonical stop")),
            "non-stop effect failure must retain the canonical stop obligation"
        );
        assert!(
            terminal_handoff.deferred_executor_stop_error.is_none(),
            "the abnormal-exit stop hook should run on the first cleanup attempt"
        );

        let slot = RuntimeLoopTeardownSlot::pending();
        slot.publish(RuntimeLoopExitHandoff {
            executor: Box::new(executor),
            terminal: terminal_handoff,
        });
        slot.cleanup_once(&driver)
            .await
            .expect("cleanup must realize the retained canonical stop first");
        assert_eq!(stop_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_stop_terminalization_does_not_rearm_the_stop_hook() {
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();
        record_runtime_loop_effect_failure_handoff(
            &mut terminal_handoff,
            None,
            true,
            crate::control_plane::RuntimeLoopEffectFailure {
                error: crate::RuntimeDriverError::Internal(
                    "synthetic post-stop terminalization failure".to_string(),
                ),
                executor_stop_retry_reason: None,
            },
        );

        assert!(
            terminal_handoff.executor_stop_retry_reason.is_none(),
            "a successful stop hook must not be repeated after terminalization fails"
        );
        assert!(
            terminal_handoff.deferred_executor_stop_error.is_none(),
            "the retained handoff must retry terminalization immediately"
        );
    }

    #[tokio::test]
    async fn handoff_guard_drop_during_panic_executes_required_stop_hook() {
        let slot = RuntimeLoopTeardownSlot::pending();
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let panic_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe({
            let slot = Arc::clone(&slot);
            let stop_calls = Arc::clone(&stop_calls);
            move || {
                let _guard = RuntimeLoopHandoffGuard::new(
                    slot,
                    Box::new(
                        crate::control_plane::test_support::ApplyFailingExecutor::new(
                            Arc::new(AtomicUsize::new(0)),
                            stop_calls,
                        ),
                    ),
                );
                panic!("synthetic runtime-loop panic");
            }
        }));
        assert!(panic_result.is_err());

        {
            let state = slot
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let RuntimeLoopTeardownState::Ready(handoff) = &*state else {
                panic!("panic unwinding must publish the exact executor");
            };
            assert!(handoff.terminal.executor_stop_retry_reason.is_some());
        }

        slot.cleanup_once(&make_shared_ephemeral_driver("panic-stop-hook"))
            .await
            .expect("panic handoff cleanup must realize the retained stop obligation");
        assert_eq!(stop_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn runtime_loop_stop_effect_failure_is_fail_closed_from_helper() {
        let driver = make_shared_ephemeral_driver("stop-helper-fail-closed");
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let should_stop = stop_runtime_loop_executor_from_dsl_effect(
            &driver,
            None,
            &mut executor,
            "snapshot failure should stop the runtime loop".to_string(),
            &mut terminal_handoff,
            None,
        )
        .await;

        assert!(
            should_stop,
            "stop-effect failures must fail closed by stopping the runtime loop"
        );
        assert_eq!(stop_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            0,
            "stop-effect failure must not fall through to queued work"
        );
    }

    #[tokio::test]
    async fn runtime_loop_drain_effect_failure_is_fail_closed() {
        let driver = make_shared_ephemeral_driver("drain-effect-fail-closed");
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        let (effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        effect_tx
            .send(stop_runtime_executor_effect("drain failure should stop"))
            .await
            .expect("test effect should enqueue");

        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();
        let should_stop = process_queue(
            &driver,
            &mut executor,
            &mut effect_rx,
            None,
            &authority_binding,
            &teardown_slot,
            &mut terminal_handoff,
        )
        .await;

        assert!(
            should_stop,
            "drained executor-effect failures must stop the runtime loop"
        );
        assert_eq!(stop_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            0,
            "failed stop effect must not be followed by ordinary queue processing"
        );
    }

    /// Regression for #287: dropping the effect sender mid-run must drive the
    /// loop through the canonical stop/terminalize path (StopRuntimeExecutor),
    /// NOT exit bare as if a stop effect had already been applied. Before the
    /// fix, channel closure returned `Ok(true)` directly and `stop_calls`
    /// stayed at 0 — the executor stop was never invoked.
    #[tokio::test]
    async fn runtime_loop_effect_channel_closure_routes_through_stop_path() {
        let driver = make_shared_ephemeral_driver("effect-channel-closed-stop");
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        // Drop the effect sender so the drain observes a disconnected channel
        // without any stop effect ever being delivered.
        let (effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        drop(effect_tx);

        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();
        let should_stop = process_queue(
            &driver,
            &mut executor,
            &mut effect_rx,
            None,
            &authority_binding,
            &teardown_slot,
            &mut terminal_handoff,
        )
        .await;

        assert!(
            should_stop,
            "a closed effect channel must stop the runtime loop"
        );
        assert_eq!(
            stop_calls.load(Ordering::SeqCst),
            1,
            "channel closure must route through StopRuntimeExecutor, not exit bare"
        );
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            0,
            "channel closure must not fall through to ordinary queue processing"
        );
    }

    #[tokio::test]
    async fn runtime_loop_direct_effect_failure_exits_loop_with_channels_open() {
        let driver = make_shared_ephemeral_driver("direct-effect-fail-closed");
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        let (wake_tx, wake_rx) = tokio::sync::mpsc::channel(1);
        let (effect_tx, effect_rx) = tokio::sync::mpsc::channel(1);
        let handle = spawn_runtime_loop_with_completions(
            RuntimeLoopTaskSpawner::ambient_for_test(),
            driver,
            Box::new(executor),
            wake_rx,
            effect_rx,
            None,
            None,
            None,
            None,
            std::sync::Weak::<crate::meerkat_machine::MeerkatMachine>::new(),
            SessionId::new(),
            false,
            None,
        );

        effect_tx
            .send(stop_runtime_executor_effect(
                "direct effect failure should stop",
            ))
            .await
            .expect("test effect should enqueue");

        tokio::time::timeout(Duration::from_secs(1), handle.loop_handle)
            .await
            .expect("runtime loop must exit after executor-effect failure")
            .expect("runtime loop task should not panic");
        assert_eq!(stop_calls.load(Ordering::SeqCst), 1);
        assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
        drop((wake_tx, effect_tx));
    }

    /// Row #58 residual gate: dropping the effect sender while the loop is
    /// blocked in its main `select!` (NOT inside the ready-effect drain) must
    /// also route through the canonical StopRuntimeExecutor terminalize path —
    /// never exit the loop bare.
    #[tokio::test]
    async fn runtime_loop_direct_effect_channel_closure_routes_through_stop_path() {
        let driver = make_shared_ephemeral_driver("direct-effect-channel-closed");
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        let (wake_tx, wake_rx) = tokio::sync::mpsc::channel(1);
        let (effect_tx, effect_rx) = tokio::sync::mpsc::channel(1);
        let handle = spawn_runtime_loop_with_completions(
            RuntimeLoopTaskSpawner::ambient_for_test(),
            driver,
            Box::new(executor),
            wake_rx,
            effect_rx,
            None,
            None,
            None,
            None,
            std::sync::Weak::<crate::meerkat_machine::MeerkatMachine>::new(),
            SessionId::new(),
            false,
            None,
        );

        drop(effect_tx);

        tokio::time::timeout(Duration::from_secs(1), handle.loop_handle)
            .await
            .expect("runtime loop must exit after effect channel closure")
            .expect("runtime loop task should not panic");
        assert_eq!(
            stop_calls.load(Ordering::SeqCst),
            1,
            "effect channel closure must route through StopRuntimeExecutor, not exit bare"
        );
        assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
        drop(wake_tx);
    }

    /// Row #58 residual gate (sibling): dropping the wake sender must also
    /// terminalize through the canonical StopRuntimeExecutor path.
    #[tokio::test]
    async fn runtime_loop_wake_channel_closure_routes_through_stop_path() {
        let driver = make_shared_ephemeral_driver("wake-channel-closed");
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        let (wake_tx, wake_rx) = tokio::sync::mpsc::channel(1);
        let (effect_tx, effect_rx) = tokio::sync::mpsc::channel(1);
        let handle = spawn_runtime_loop_with_completions(
            RuntimeLoopTaskSpawner::ambient_for_test(),
            driver,
            Box::new(executor),
            wake_rx,
            effect_rx,
            None,
            None,
            None,
            None,
            std::sync::Weak::<crate::meerkat_machine::MeerkatMachine>::new(),
            SessionId::new(),
            false,
            None,
        );

        drop(wake_tx);

        tokio::time::timeout(Duration::from_secs(1), handle.loop_handle)
            .await
            .expect("runtime loop must exit after wake channel closure")
            .expect("runtime loop task should not panic");
        assert_eq!(
            stop_calls.load(Ordering::SeqCst),
            1,
            "wake channel closure must route through StopRuntimeExecutor, not exit bare"
        );
        assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
        drop(effect_tx);
    }

    fn make_prompt(text: &str) -> Input {
        Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Operator,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: text.into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        })
    }

    #[test]
    fn input_to_prompt_extracts_text() {
        let input = make_prompt("hello world");
        assert_eq!(input_to_prompt(&input), "hello world");
    }

    #[test]
    fn input_to_prompt_peer() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "p".into(),
                    display_identity: Some("Peer P".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: None,
            content: "peer message".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        assert_eq!(input_to_prompt(&input), "peer message");
    }

    #[test]
    fn input_to_prompt_peer_message_uses_body_when_projection_text_is_empty() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "peer-1".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::Message),
            content: "plain body payload".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });

        assert_eq!(input_to_prompt(&input), "plain body payload");
    }

    #[test]
    fn input_to_prompt_peer_request_is_runtime_owned_and_ignores_bogus_body() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "11111111-1111-4111-8111-111111111111".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::Request {
                request_id: "req-123".into(),
                intent: "checksum_token".into(),
            }),
            content: "stale helper-local comms prose".into(),
            payload: Some(serde_json::json!({"subject": "alpha beta gamma"})),
            handling_mode: None,
            in_reply_to: None,
        });

        let prompt = input_to_prompt(&input);
        assert!(
            prompt.starts_with("Peer request from peer_id 11111111-1111-4111-8111-111111111111")
        );
        assert!(prompt.contains("\"peer_id\":\"11111111-1111-4111-8111-111111111111\""));
        assert!(prompt.contains("\"in_reply_to\":\"req-123\""));
        assert!(prompt.contains("\"status\":\"completed\""));
        assert!(!prompt.contains("to=\""));
        assert!(prompt.contains("Do not use send_message for this reply."));
    }

    #[test]
    fn machine_batch_projection_peer_response_terminal_is_runtime_owned_from_typed_payload() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("Analyst".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: "018f6f79-7a82-7c4e-a552-a3b86f9630f1".into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: "stale helper-local comms prose".into(),
            payload: Some(serde_json::json!({
                "request_intent": "checksum_token",
                "request_subject": "alpha beta gamma",
                "token": "birch seventeen"
            })),
            handling_mode: None,
            in_reply_to: None,
        });

        let projection = runtime_input_projection_for_machine_batch(&input);
        let CoreRenderable::SystemNotice { blocks, .. } =
            projection.append.expect("durable terminal notice").content
        else {
            panic!("expected typed terminal notice");
        };
        assert!(matches!(
            blocks.first(),
            Some(meerkat_core::types::SystemNoticeBlock::Comms { peer, request_id, status, .. })
                if peer.as_ref().and_then(|peer| peer.display_name.as_deref()) == Some("Analyst")
                    && request_id.as_deref() == Some("018f6f79-7a82-7c4e-a552-a3b86f9630f1")
                    && status.as_deref() == Some("completed")
        ));
    }

    #[test]
    fn machine_batch_projection_peer_response_terminal_omits_payload_key_extraction() {
        // Regression: runtime must not reach into the peer response payload
        // to extract ad-hoc fields (request_intent, token, etc.) and bake
        // them into prompt text. The canonical projection is the typed
        // convention + the Result JSON verbatim; any per-fixture semantics
        // belong to the peer application, not the runtime.
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("Analyst".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: "018f6f79-7a82-7c4e-a552-a3b86f9630f1".into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: "stale helper-local comms prose".into(),
            payload: Some(serde_json::json!({
                "request_intent": "checksum_token",
                "request_subject": "alpha beta gamma",
                "token": "birch seventeen"
            })),
            handling_mode: None,
            in_reply_to: None,
        });

        let projection = runtime_input_projection_for_machine_batch(&input);
        let CoreRenderable::SystemNotice { blocks, .. } =
            projection.append.expect("durable terminal notice").content
        else {
            panic!("expected typed terminal notice");
        };
        let rendered = blocks
            .first()
            .and_then(|block| match block {
                meerkat_core::types::SystemNoticeBlock::Comms { payload, .. } => {
                    payload.as_ref().map(ToString::to_string)
                }
                _ => None,
            })
            .unwrap_or_default();
        assert!(
            !rendered.contains("Authoritative result fields:"),
            "runtime must not emit scenario-specific authoritative-field hints: {rendered}"
        );
        assert!(
            !rendered.contains("the exact token answer is"),
            "runtime must not coach the model about specific payload values: {rendered}"
        );
        assert!(
            !rendered.contains("request_intent=checksum_token"),
            "runtime must not re-flatten payload keys into prompt text: {rendered}"
        );
    }

    #[test]
    fn input_to_primitive_creates_staged() -> Result<(), String> {
        let input = make_prompt("test prompt");
        let input_id = input.id().clone();
        let primitive = input_to_primitive(&input, input_id.clone())
            .expect("single input metadata cannot conflict");

        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(staged.boundary, RunApplyBoundary::RunStart);
        assert_eq!(staged.contributing_input_ids, vec![input_id]);
        assert_eq!(staged.appends.len(), 1);
        assert_eq!(staged.appends[0].role, ConversationAppendRole::User);
        match &staged.appends[0].content {
            CoreRenderable::Text { text } => assert_eq!(text, "test prompt"),
            other => return Err(format!("expected text content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn input_to_primitive_preserves_typed_prompt_appends_without_user_text() -> Result<(), String> {
        let mut typed_append = ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::SystemNotice {
                kind: meerkat_core::types::SystemNoticeKind::Comms,
                body: Some("Peer message".to_string()),
                blocks: vec![meerkat_core::types::SystemNoticeBlock::Comms {
                    sender_taint: None,
                    kind: meerkat_core::types::CommsNoticeKind::Message,
                    direction: meerkat_core::types::SystemNoticeDirection::Incoming,
                    peer: None,
                    request_id: None,
                    intent: None,
                    status: None,
                    summary: Some("Peer message".to_string()),
                    payload: None,
                    content: Vec::new(),
                    delivery_id: None,
                    in_reply_to: None,
                }],
            },
            identity: None,
        };
        let mut input = make_prompt("");
        let Input::Prompt(prompt) = &mut input else {
            return Err("expected prompt".to_string());
        };
        prompt.typed_turn_appends = vec![typed_append.clone()];
        let input_id = input.id().clone();

        let primitive = input_to_primitive(&input, input_id.clone())
            .expect("single input metadata cannot conflict");
        let RunPrimitive::StagedInput(staged) = primitive else {
            return Err("expected staged input".to_string());
        };
        assert_eq!(staged.contributing_input_ids, vec![input_id.clone()]);
        typed_append.runtime_source = Some(
            meerkat_core::lifecycle::run_primitive::RuntimeAppendSource {
                input_id,
                append_ordinal: 0,
            },
        );
        assert_eq!(staged.appends, vec![typed_append]);
        Ok(())
    }

    /// The quiescence counter at S8 (`prepare_turn_state_for_primitive`): the
    /// turn start of a run the driver began is applied directly on the
    /// driver's shared authority and bumps once. A retired runtime is not
    /// signalled, and nothing is counted.
    #[tokio::test]
    async fn the_quiescence_counter_moves_at_s8_the_turn_start() {
        let input = make_prompt("a turn the row starts");
        let input_id = input.id().clone();
        let primitive =
            input_to_primitive(&input, input_id).expect("single input metadata cannot conflict");

        let started_driver = |name: &str| {
            let mut shell = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
                crate::identifiers::LogicalRuntimeId::new(name),
            );
            shell
                .ensure_contract_session_authority()
                .expect("contract session authority");
            crate::meerkat_machine::DriverEntry::Ephemeral(shell)
        };

        let run_id = RunId::new();
        let mut entry = started_driver("quiescence-s8-turn-start");
        let begun = crate::meerkat_machine::driver::machine_begin_run(&mut entry, run_id.clone())
            .expect("the idle runtime starts the run");
        assert!(matches!(
            begun,
            crate::meerkat_machine::driver::BeginRunOutcome::Started
        ));
        let counter = entry.quiescence_counter();
        let driver: crate::meerkat_machine::SharedDriver =
            Arc::new(crate::tokio::sync::Mutex::new(entry));
        let before = counter.load();
        let signal = prepare_turn_state_for_primitive(&driver, &run_id, &primitive)
            .await
            .expect("the run's turn starts");
        assert!(matches!(
            signal,
            crate::run_progress::TurnStartSignal::Signalled
        ));
        assert_eq!(
            counter.load(),
            before + 1,
            "S8: the turn start's apply bumps once"
        );

        // A retired runtime: the function returns before the door.
        let retired = started_driver("quiescence-s8-retired");
        {
            let authority = retired.shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let session_id = authority
                .state()
                .session_id
                .clone()
                .expect("the contract authority has a session");
            crate::session_quiescence::doors::counted_apply(
                &mut authority,
                &retired.quiescence_counter(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire { session_id },
            )
            .expect("the idle runtime retires");
        }
        let retired_counter = retired.quiescence_counter();
        let retired: crate::meerkat_machine::SharedDriver =
            Arc::new(crate::tokio::sync::Mutex::new(retired));
        let before = retired_counter.load();
        let signal = prepare_turn_state_for_primitive(&retired, &RunId::new(), &primitive)
            .await
            .expect("a retired runtime is a skip, not a failure");
        assert!(matches!(
            signal,
            crate::run_progress::TurnStartSignal::NotSignalled
        ));
        assert_eq!(
            retired_counter.load(),
            before,
            "no door is reached: nothing is counted"
        );
    }

    #[test]
    fn staged_conversation_input_starts_conversation_turn_state() -> Result<(), String> {
        let input = make_prompt("test prompt");
        let input_id = input.id().clone();
        let primitive =
            input_to_primitive(&input, input_id).expect("single input metadata cannot conflict");
        let run_id = RunId::new();

        let start_input = primitive_turn_start_input(&run_id, &primitive)
            .ok_or_else(|| "expected staged content input to start turn state".to_string())?;

        match start_input {
            crate::meerkat_machine::dsl::MeerkatMachineInput::StartConversationRun {
                run_id: got_run_id,
                primitive_kind,
                admitted_content_shape,
                ..
            } => {
                assert_eq!(
                    got_run_id,
                    crate::meerkat_machine::dsl::RunId::from_domain(&run_id)
                );
                assert_eq!(
                    primitive_kind,
                    crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn
                );
                assert_eq!(
                    admitted_content_shape,
                    crate::meerkat_machine::dsl::ContentShape::Conversation
                );
                Ok(())
            }
            other => Err(format!("expected StartConversationRun, got {other:?}")),
        }
    }

    /// #1772: an ordinary continuation carries no appends but resumes a real
    /// turn from the pending boundary, so it starts this exact run. Any other
    /// appends-empty staged primitive still starts no turn.
    #[test]
    fn resume_pending_continuation_starts_its_own_conversation_turn() -> Result<(), String> {
        let input = Input::Continuation(ContinuationInput::detached_background_op_completed());
        let input_id = input.id().clone();
        let primitive =
            input_to_primitive(&input, input_id).expect("single input metadata cannot conflict");
        let RunPrimitive::StagedInput(staged) = &primitive else {
            return Err(format!("expected a staged primitive, got {primitive:?}"));
        };
        assert!(
            staged.appends.is_empty(),
            "an ordinary continuation without a turn append carries no appends"
        );
        let run_id = RunId::new();

        match primitive_turn_start_input(&run_id, &primitive) {
            Some(crate::meerkat_machine::dsl::MeerkatMachineInput::StartConversationRun {
                run_id: got_run_id,
                primitive_kind,
                admitted_content_shape,
                ..
            }) => {
                assert_eq!(
                    got_run_id,
                    crate::meerkat_machine::dsl::RunId::from_domain(&run_id)
                );
                assert_eq!(
                    primitive_kind,
                    crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn
                );
                assert_eq!(
                    admitted_content_shape,
                    crate::meerkat_machine::dsl::ContentShape::Empty
                );
            }
            other => return Err(format!("expected StartConversationRun, got {other:?}")),
        }

        let mut content_turn_metadata = staged.turn_metadata.clone().unwrap_or_default();
        content_turn_metadata.execution_kind =
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn);
        let appends_empty_content = RunPrimitive::StagedInput(StagedRunInput {
            turn_metadata: Some(content_turn_metadata),
            ..staged.clone()
        });
        assert!(
            primitive_turn_start_input(&run_id, &appends_empty_content).is_none(),
            "an appends-empty staged primitive that is not a resume starts no turn"
        );
        Ok(())
    }

    #[test]
    fn peer_response_terminal_forced_immediate_boundary_is_invalid_apply_intent()
    -> Result<(), String> {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("Analyst".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: "018f6f79-7a82-7c4e-a552-a3b86f9630f1".into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: "stale helper-local comms prose".into(),
            payload: Some(serde_json::json!({
                "request_intent": "checksum_token",
                "request_subject": "alpha beta gamma",
                "token": "birch seventeen"
            })),
            handling_mode: None,
            in_reply_to: None,
        });
        let input_id = input.id().clone();

        let primitive = inputs_to_primitive_with_boundary(
            &[(input_id.clone(), input)],
            RunApplyBoundary::Immediate,
        )
        .expect("single input metadata cannot conflict");
        assert!(
            primitive
                .peer_response_terminal_apply_intent_violation()
                .is_some(),
            "terminal peer response with an immediate boundary must fail the typed apply invariant"
        );
        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(staged.boundary, RunApplyBoundary::Immediate);
        assert_eq!(staged.contributing_input_ids, vec![input_id]);
        assert_eq!(staged.appends.len(), 1);
        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks, .. } => {
                assert!(matches!(
                    blocks.first(),
                    Some(meerkat_core::types::SystemNoticeBlock::Comms { payload, .. })
                        if payload.as_ref().is_some_and(|payload| payload.to_string().contains("birch seventeen"))
                ));
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn peer_response_terminal_input_boundary_matches_machine_boundary() -> Result<(), String> {
        // Row 12 unification: `input_boundary` (typed Input view) and
        // `machine_input_boundary` (ingress handling_mode view) must agree
        // on ResponseTerminal inputs. Canonical answer is RunStart, since
        // ResponseTerminal is forbidden from carrying a handling_mode
        // override and the runtime-loop batch path already stages it as
        // RunStart.
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("Analyst".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: "018f6f79-7a82-7c4e-a552-a3b86f9630f1".into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: "done".into(),
            payload: Some(serde_json::json!({
                "request_intent": "checksum_token",
                "request_subject": "alpha beta gamma",
                "token": "birch seventeen"
            })),
            handling_mode: None,
            in_reply_to: None,
        });

        let primitive = inputs_to_primitive(&[(input.id().clone(), input)])
            .expect("single input metadata cannot conflict");
        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(staged.boundary, RunApplyBoundary::RunStart);
        // The typed comms notice is both the durable fact and the
        // model-visible content of the mandatory requester reaction turn.
        assert_eq!(staged.appends.len(), 1);
        Ok(())
    }

    #[test]
    fn queued_peer_response_terminal_reaction_turn_has_model_visible_content() -> Result<(), String>
    {
        // Regression lock for the live mob bug where a block-less terminal
        // peer response staged a context-only primitive: the mandatory
        // `AppendContentAndRun` reaction turn then ran with a fabricated
        // empty user prompt, which Anthropic rejects with HTTP 400
        // ("user messages must have non-empty content"). The terminal
        // LlmFailure tore down the member's live session (and its comms
        // runtime), which later surfaced as
        // "wire requires comms runtime for '<peer>'" during respawn.
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("analyst-rt".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: TEST_PEER_RESPONSE_REQUEST_ID.into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: String::new().into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let primitive = inputs_to_primitive(&[(input.id().clone(), input)])
            .expect("single input metadata cannot conflict");
        assert!(primitive.is_peer_response_terminal_notice_and_run());
        let staged = match &primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(
            staged.appends.len(),
            1,
            "block-less terminal response must carry its typed comms notice append"
        );
        let provider_prompt =
            meerkat_core::lifecycle::run_primitive::model_projection_content_input_from_conversation_appends(
                &staged.appends,
            );
        assert!(
            !provider_prompt.text_content().trim().is_empty(),
            "the mandatory requester reaction turn must have non-empty model-visible content"
        );
        Ok(())
    }

    #[test]
    fn queued_peer_response_terminal_starts_requester_reaction_turn() -> Result<(), String> {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("analyst-rt".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: TEST_PEER_RESPONSE_REQUEST_ID.into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: String::new().into(),
            payload: Some(serde_json::json!({
                "request_intent": "checksum_token",
                "request_subject": "alpha beta gamma",
                "token": "birch seventeen"
            })),
            handling_mode: None,
            in_reply_to: None,
        });
        let primitive = inputs_to_primitive(&[(input.id().clone(), input)])
            .expect("single input metadata cannot conflict");
        let run_id = RunId::new();

        let start_input = primitive_turn_start_input(&run_id, &primitive).ok_or_else(|| {
            "terminal response should start a requester reaction turn".to_string()
        })?;

        match start_input {
            crate::meerkat_machine::dsl::MeerkatMachineInput::StartConversationRun {
                run_id: got_run_id,
                primitive_kind,
                admitted_content_shape,
                ..
            } => {
                assert_eq!(
                    got_run_id,
                    crate::meerkat_machine::dsl::RunId::from_domain(&run_id)
                );
                assert_eq!(
                    primitive_kind,
                    crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn
                );
                assert_eq!(
                    admitted_content_shape,
                    crate::meerkat_machine::dsl::ContentShape::Conversation
                );
                Ok(())
            }
            other => Err(format!("expected StartConversationRun, got {other:?}")),
        }
    }

    #[test]
    fn peer_response_terminal_apply_intent_is_policy_runtime_and_executor_consistent()
    -> Result<(), String> {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: TEST_PEER_RESPONSE_ROUTE_ID.into(),
                    display_identity: Some("analyst-rt".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::ResponseTerminal {
                request_id: TEST_PEER_RESPONSE_REQUEST_ID.into(),
                status: crate::input::ResponseTerminalStatus::Completed,
            }),
            content: String::new().into(),
            payload: Some(serde_json::json!({
                "request_intent": "checksum_token",
                "request_subject": "alpha beta gamma",
                "token": "birch seventeen"
            })),
            handling_mode: None,
            in_reply_to: None,
        });

        let policy = crate::policy_table::DefaultPolicyTable::resolve(&input, true);
        assert_eq!(policy.apply_mode, crate::ApplyMode::StageRunStart);
        assert_eq!(policy.wake_mode, crate::WakeMode::WakeIfIdle);
        assert_eq!(policy.queue_mode, crate::QueueMode::Fifo);

        let semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(&input, true)
                .expect("generated admission semantics");
        assert_eq!(semantics.boundary, RunApplyBoundary::RunStart);
        assert_eq!(
            semantics.execution_kind,
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn
        );
        assert_eq!(
            semantics.peer_response_terminal_apply_intent,
            Some(PeerResponseTerminalApplyIntent::AppendContentAndRun)
        );

        let primitive = try_inputs_to_primitive_with_boundary(
            &[(input.id().clone(), input)],
            semantics.boundary,
            &[semantics],
        )
        .expect("single input metadata cannot conflict");
        let metadata = primitive
            .turn_metadata()
            .ok_or_else(|| "terminal primitive should carry metadata".to_string())?;
        assert_eq!(
            metadata.peer_response_terminal_apply_intent,
            Some(PeerResponseTerminalApplyIntent::AppendContentAndRun)
        );
        assert!(primitive.is_peer_response_terminal_notice_and_run());
        assert_eq!(
            primitive.peer_response_terminal_apply_intent_violation(),
            None
        );
        Ok(())
    }

    const TERMINAL_INTENT_NEEDS_A_CONTENT_TURN: &str =
        "terminal peer-response apply intent requires ContentTurn execution kind";

    /// The primitive of a run a terminal peer response started, built from
    /// the response's recorded semantics the way a resumed run's primitive is
    /// built before its dispatch is marked. `recorded_kind` stands in for the
    /// execution kind the machine recorded at the response's admission.
    fn terminal_peer_response_primitive(
        recorded_kind: meerkat_core::lifecycle::RuntimeExecutionKind,
    ) -> RunPrimitive {
        let input =
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID);
        let mut semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(&input, true)
                .expect("generated admission semantics");
        semantics.execution_kind = recorded_kind;
        try_inputs_to_primitive_with_boundary(
            &[(input.id().clone(), input)],
            semantics.boundary,
            &[semantics],
        )
        .expect("single input metadata cannot conflict")
    }

    /// `recorded` as its resumed dispatch is expected: the same primitive with
    /// the given dispatch kind and apply intent, and nothing else changed.
    fn with_dispatch_kind_and_intent(
        recorded: &RunPrimitive,
        intent: Option<PeerResponseTerminalApplyIntent>,
    ) -> RunPrimitive {
        let mut expected = recorded.clone();
        let RunPrimitive::StagedInput(staged) = &mut expected else {
            panic!("a staged primitive: {recorded:?}");
        };
        let metadata = staged
            .turn_metadata
            .as_mut()
            .expect("the primitive carries turn metadata");
        metadata.execution_kind = Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun);
        metadata.peer_response_terminal_apply_intent = intent;
        expected
    }

    /// The run a terminal peer response started, resumed from its tail: the
    /// recorded primitive is the content turn the first dispatch passed the
    /// check with, and its resumed dispatch is a resumed run without the apply
    /// intent, so the check has nothing to refuse. Nothing else of the
    /// primitive changes: the notice append is still listed, and the session
    /// layer appends none of a resumed run's inputs again.
    #[test]
    fn the_resumed_dispatch_of_a_terminal_peer_responses_content_turn_carries_no_apply_intent() {
        let recorded = terminal_peer_response_primitive(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        );
        assert!(recorded.is_peer_response_terminal_notice_and_run());
        assert_eq!(
            recorded.peer_response_terminal_apply_intent_violation(),
            None,
            "the first dispatch, a content turn with the intent, passes the check"
        );

        let mut resumed = recorded.clone();
        mark_dispatch_resumed_from_tail(&mut resumed);
        assert_eq!(
            resumed,
            with_dispatch_kind_and_intent(&recorded, None),
            "the resumed dispatch is a resumed run without the apply intent, otherwise unchanged"
        );
        assert_eq!(
            resumed.peer_response_terminal_apply_intent_violation(),
            None,
            "the turn-state preparation admits the resumed dispatch"
        );
    }

    /// The same run with a second bound input whose projection is a notice
    /// too (a peer's message here, standing in for a steer a committed round
    /// applied). As a first dispatch that primitive would be refused: two
    /// notices. Its resumed dispatch carries no apply intent and is admitted.
    #[test]
    fn the_resumed_dispatch_of_a_terminal_peer_responses_run_with_a_second_bound_input_carries_no_apply_intent()
     {
        let response =
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID);
        let joined = make_peer_message(TEST_PEER_RESPONSE_ROUTE_ID, "bound to the run since");
        let response_semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &response, true,
            )
            .expect("generated admission semantics");
        let joined_semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &joined, true,
            )
            .expect("generated admission semantics");
        let recorded = try_inputs_to_primitive_with_boundary(
            &[
                (response.id().clone(), response),
                (joined.id().clone(), joined),
            ],
            response_semantics.boundary,
            &[response_semantics, joined_semantics],
        )
        .expect("the two inputs' metadata merge");
        assert_eq!(
            recorded.peer_response_terminal_apply_intent_violation(),
            Some("terminal peer-response apply intent requires exactly one SystemNotice append"),
            "as a first dispatch the two-notice primitive is refused"
        );

        let mut resumed = recorded.clone();
        mark_dispatch_resumed_from_tail(&mut resumed);
        assert_eq!(
            resumed,
            with_dispatch_kind_and_intent(&recorded, None),
            "the resumed dispatch is a resumed run without the apply intent, otherwise unchanged"
        );
        assert_eq!(
            resumed.peer_response_terminal_apply_intent_violation(),
            None,
            "the turn-state preparation admits the resumed dispatch"
        );
    }

    /// A recorded primitive that carries the apply intent with a kind other
    /// than the content turn is refused as a first dispatch, and its resumed
    /// dispatch keeps the intent and is refused with the same words. (The
    /// machine's recovery refuses such a row, so no restart records one; the
    /// kinds here stand in for it.)
    #[test]
    fn a_resumed_dispatch_whose_recorded_kind_is_not_a_content_turn_keeps_the_intent_and_is_refused()
     {
        for recorded_kind in [
            meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending,
            meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun,
        ] {
            let recorded = terminal_peer_response_primitive(recorded_kind);
            assert_eq!(
                recorded.peer_response_terminal_apply_intent_violation(),
                Some(TERMINAL_INTENT_NEEDS_A_CONTENT_TURN),
                "a first dispatch recorded as {recorded_kind:?} is refused"
            );

            let mut resumed = recorded.clone();
            mark_dispatch_resumed_from_tail(&mut resumed);
            assert_eq!(
                resumed,
                with_dispatch_kind_and_intent(
                    &recorded,
                    Some(PeerResponseTerminalApplyIntent::AppendContentAndRun)
                ),
                "the resumed dispatch of a run recorded as {recorded_kind:?} keeps the intent"
            );
            assert_eq!(
                resumed.peer_response_terminal_apply_intent_violation(),
                Some(TERMINAL_INTENT_NEEDS_A_CONTENT_TURN),
                "the turn-state preparation refuses it with the same words"
            );
        }
    }

    /// An ordinary run's resumed dispatch is marked as before: the dispatch
    /// kind becomes `ResumeRun` and nothing else changes.
    #[test]
    fn the_resumed_dispatch_of_an_ordinary_run_changes_only_its_kind() {
        let input = make_prompt("an ordinary prompt");
        let semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(&input, true)
                .expect("generated admission semantics");
        let recorded = try_inputs_to_primitive_with_boundary(
            &[(input.id().clone(), input)],
            semantics.boundary,
            &[semantics],
        )
        .expect("single input metadata cannot conflict");
        let recorded_metadata = recorded
            .turn_metadata()
            .expect("the primitive carries turn metadata");
        assert_eq!(
            (
                recorded_metadata.execution_kind,
                recorded_metadata.peer_response_terminal_apply_intent,
            ),
            (
                Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
                None,
            ),
            "an ordinary prompt is recorded as a content turn without an apply intent"
        );

        let mut resumed = recorded.clone();
        mark_dispatch_resumed_from_tail(&mut resumed);
        assert_eq!(
            resumed,
            with_dispatch_kind_and_intent(&recorded, None),
            "only the dispatch kind changes"
        );
    }

    fn make_peer_message(peer_id: &str, body: &str) -> Input {
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: Some("analyst-rt".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::Message),
            content: body.into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        })
    }

    #[test]
    fn turn_metadata_stamps_transcript_identity_from_input_correlation() {
        let interaction_uuid = uuid::Uuid::from_u128(7);
        let mut input = make_peer_message("peer-1", "hello");
        if let Input::Peer(peer) = &mut input {
            peer.header.correlation_id = Some(crate::CorrelationId::from_uuid(interaction_uuid));
        }
        let semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(&input, true)
                .unwrap();

        let metadata = for_input(&input, semantics);

        assert_eq!(
            metadata.transcript_identity.interaction_id,
            Some(InteractionId(interaction_uuid))
        );
        assert_eq!(metadata.transcript_identity.run_id, None);
    }

    fn live_steer_semantics() -> crate::ingress_types::RuntimeInputSemantics {
        crate::ingress_types::RuntimeInputSemantics {
            boundary: RunApplyBoundary::RunCheckpoint,
            execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
            execution_handling_mode: None,
            peer_response_terminal_apply_intent: None,
            live_interrupt_required: true,
            live_boundary_delivery: None,
        }
    }

    fn with_turn_metadata(
        mut input: Input,
        metadata: meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
    ) -> Input {
        if let Input::Prompt(prompt) = &mut input {
            prompt.turn_metadata = Some(metadata);
        }
        input
    }

    /// A plain prompt's conversational append is its own interaction when
    /// nothing else names one. A correlation or a caller-supplied id wins, a
    /// transient steer still has none of its own, and caller context keeps
    /// binding to the input id.
    #[test]
    fn plain_prompt_turn_metadata_carries_its_own_interaction_id() {
        use meerkat_core::lifecycle::run_primitive::{RuntimeTurnMetadata, TurnRequestContext};
        let interaction = |input: &Input, semantics| {
            for_input(input, semantics)
                .transcript_identity
                .interaction_id
        };
        let own = |input: &Input| Some(InteractionId(input.header().id.0));

        let plain = make_prompt("plain");
        assert_eq!(
            interaction(&plain, admission_semantics(&plain)),
            own(&plain)
        );

        let correlation = uuid::Uuid::from_u128(0x1C);
        let mut correlated = make_prompt("correlated");
        if let Input::Prompt(prompt) = &mut correlated {
            prompt.header.correlation_id = Some(crate::CorrelationId::from_uuid(correlation));
        }
        assert_eq!(
            interaction(&correlated, admission_semantics(&correlated)),
            Some(InteractionId(correlation)),
            "a correlation wins"
        );

        let supplied = InteractionId(uuid::Uuid::from_u128(0x5D));
        let caller = with_turn_metadata(
            make_prompt("caller id"),
            RuntimeTurnMetadata {
                transcript_identity: TranscriptMessageIdentity {
                    interaction_id: Some(supplied),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert_eq!(
            interaction(&caller, admission_semantics(&caller)),
            Some(supplied),
            "a caller-supplied id wins"
        );

        let steer = make_prompt("steer");
        let steered = for_input(&steer, live_steer_semantics());
        assert_eq!(
            steered.transient_turn_context_appends.len(),
            1,
            "the input is a transient steer"
        );
        assert_eq!(
            steered.transcript_identity.interaction_id, None,
            "a transient steer joins the active turn's anchor"
        );

        let context = with_turn_metadata(
            make_prompt("with caller context"),
            RuntimeTurnMetadata {
                transient_turn_context: Some(
                    TurnRequestContext::new("caller facts").expect("non-empty caller context"),
                ),
                ..Default::default()
            },
        );
        assert_eq!(
            interaction(&context, admission_semantics(&context)),
            own(&context),
            "caller context binds to the input id as before"
        );

        let peer = make_peer_message("peer-1", "hello");
        assert_eq!(
            interaction(&peer, admission_semantics(&peer)),
            None,
            "an uncorrelated peer message still names no interaction"
        );
    }

    /// The interaction a batch of `(input, admitted semantics)` stamps.
    fn batch_interaction(
        batch: Vec<(Input, crate::ingress_types::RuntimeInputSemantics)>,
    ) -> Option<InteractionId> {
        let (inputs, semantics): (Vec<_>, Vec<_>) = batch
            .into_iter()
            .map(|(input, semantics)| ((input.id().clone(), input), semantics))
            .unzip();
        merge_batch_turn_metadata(&inputs, &semantics)
            .expect("the batch merges")
            .expect("the batch carries metadata")
            .transcript_identity
            .interaction_id
    }

    fn queued_steer_semantics() -> crate::ingress_types::RuntimeInputSemantics {
        crate::ingress_types::RuntimeInputSemantics {
            live_interrupt_required: false,
            ..live_steer_semantics()
        }
    }

    /// A plain prompt on the steer lane, queued rather than delivered live.
    fn steer_lane_prompt(text: &str) -> Input {
        with_turn_metadata(
            make_prompt(text),
            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
                ..Default::default()
            },
        )
    }

    /// A peer steer correlated with `interaction`.
    fn correlated_peer_steer(interaction: u128) -> Input {
        let mut input = make_peer_message("peer-1", "peer steer");
        if let Input::Peer(peer) = &mut input {
            peer.handling_mode = Some(meerkat_core::types::HandlingMode::Steer);
            peer.header.correlation_id = Some(crate::CorrelationId::from_uuid(
                uuid::Uuid::from_u128(interaction),
            ));
        }
        input
    }

    /// A prompt whose caller names its interaction, as a console send does.
    fn caller_named_prompt(text: &str, interaction: InteractionId) -> Input {
        with_turn_metadata(
            make_prompt(text),
            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                transcript_identity: TranscriptMessageIdentity {
                    interaction_id: Some(interaction),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
    }

    fn own_interaction(input: &Input) -> Option<InteractionId> {
        Some(InteractionId(input.header().id.0))
    }

    #[test]
    fn merged_batch_of_one_plain_prompt_stamps_its_own_interaction() {
        let prompt = make_prompt("single");
        let own = own_interaction(&prompt);
        let semantics = admission_semantics(&prompt);
        assert_eq!(batch_interaction(vec![(prompt, semantics)]), own);
    }

    #[test]
    fn merged_plain_prompt_and_live_steer_stamp_the_prompt_interaction() {
        let prompt = make_prompt("plain");
        let own = own_interaction(&prompt);
        let semantics = admission_semantics(&prompt);
        assert_eq!(
            batch_interaction(vec![
                (prompt, semantics),
                (make_prompt("live steer"), live_steer_semantics()),
            ]),
            own,
            "a live steer names no interaction of its own"
        );
    }

    #[test]
    fn merged_plain_steer_prompts_stamp_no_interaction() {
        assert_eq!(
            batch_interaction(vec![
                (steer_lane_prompt("first"), queued_steer_semantics()),
                (steer_lane_prompt("second"), queued_steer_semantics()),
            ]),
            None,
            "two plain prompts are two interactions"
        );
    }

    /// A Meta console send batched with a plain prompt keeps the interaction
    /// its caller named, as at 0.9.2.
    #[test]
    fn merged_plain_prompt_never_displaces_a_caller_named_interaction() {
        let named = InteractionId(uuid::Uuid::from_u128(0xC5));
        let plain = make_prompt("plain");
        let plain_semantics = admission_semantics(&plain);
        let console = caller_named_prompt("console send", named);
        let console_semantics = admission_semantics(&console);
        assert_eq!(
            batch_interaction(vec![(plain, plain_semantics), (console, console_semantics)]),
            Some(named)
        );
    }

    /// A steer-lane prompt batched with a correlated peer steer keeps the
    /// peer's interaction, as at 0.9.2.
    #[test]
    fn merged_plain_prompt_never_displaces_a_correlated_peer_steer() {
        assert_eq!(
            batch_interaction(vec![
                (steer_lane_prompt("steer prompt"), queued_steer_semantics()),
                (correlated_peer_steer(0xA7), queued_steer_semantics()),
            ]),
            Some(InteractionId(uuid::Uuid::from_u128(0xA7)))
        );
    }

    /// Named interactions decide as at 0.9.2 whatever the batch's prompts
    /// fill: disagreeing ones stamp none, and live steers name none.
    #[test]
    fn merged_named_interactions_that_disagree_stamp_none() {
        let plain = make_prompt("plain");
        let plain_semantics = admission_semantics(&plain);
        let console =
            caller_named_prompt("console send", InteractionId(uuid::Uuid::from_u128(0xC5)));
        let console_semantics = admission_semantics(&console);
        assert_eq!(
            batch_interaction(vec![
                (plain, plain_semantics),
                (console, console_semantics),
                (correlated_peer_steer(0xA7), queued_steer_semantics()),
            ]),
            None,
            "named interactions that disagree stamp none"
        );
        assert_eq!(
            batch_interaction(vec![
                (make_prompt("live steer prompt"), live_steer_semantics()),
                (
                    make_peer_message("peer-1", "live peer steer"),
                    live_steer_semantics(),
                ),
            ]),
            None,
            "live steers name no interaction of their own"
        );
    }

    /// One batch contributor for the reasoning-preference fold.
    #[derive(Debug, Clone, Copy)]
    enum ReasoningContributor {
        Prefers(meerkat_core::model_profile::capabilities::EffortLevel),
        Explicit,
        ExplicitAndPrefers(meerkat_core::model_profile::capabilities::EffortLevel),
        UnrelatedKnob,
        Plain,
    }

    fn reasoning_contributor(contributor: ReasoningContributor) -> Input {
        use meerkat_core::lifecycle::run_primitive::{
            ProviderParamsOverride, ProviderTag, RequestReasoningPreference, RuntimeTurnMetadata,
            TurnMetadataOverride,
        };
        let explicit = || {
            TurnMetadataOverride::Set(ProviderParamsOverride {
                provider_tag: Some(ProviderTag::OpenAi(
                    meerkat_core::lifecycle::run_primitive::OpenAiProviderTag {
                        reasoning_effort: Some(
                            meerkat_core::lifecycle::run_primitive::ReasoningEffort::High,
                        ),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })
        };
        let prefer = |level| Some(RequestReasoningPreference::set(level).expect("level"));
        let metadata = match contributor {
            ReasoningContributor::Prefers(level) => RuntimeTurnMetadata {
                request_reasoning: prefer(level),
                ..Default::default()
            },
            ReasoningContributor::Explicit => RuntimeTurnMetadata {
                provider_params: Some(explicit()),
                ..Default::default()
            },
            ReasoningContributor::ExplicitAndPrefers(level) => RuntimeTurnMetadata {
                provider_params: Some(explicit()),
                request_reasoning: prefer(level),
                ..Default::default()
            },
            ReasoningContributor::UnrelatedKnob => RuntimeTurnMetadata {
                provider_params: Some(TurnMetadataOverride::Set(ProviderParamsOverride {
                    temperature: Some(0.3),
                    ..Default::default()
                })),
                ..Default::default()
            },
            ReasoningContributor::Plain => RuntimeTurnMetadata::default(),
        };
        let mut input = make_prompt("batched");
        if let Input::Prompt(prompt) = &mut input {
            prompt.turn_metadata = Some(metadata);
        }
        input
    }

    fn reasoning_disposition(
        contributors: &[ReasoningContributor],
    ) -> Option<meerkat_core::lifecycle::run_primitive::ReasoningBatchDisposition> {
        let inputs = contributors
            .iter()
            .map(|contributor| (InputId::new(), reasoning_contributor(*contributor)))
            .collect::<Vec<_>>();
        let semantics = inputs
            .iter()
            .map(|(_, input)| admission_semantics(input))
            .collect::<Vec<_>>();
        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("a reasoning preference never aborts the batch")
            .expect("metadata");
        assert_eq!(
            metadata.request_reasoning, None,
            "the per-input preference is folded, never carried as a scalar"
        );
        metadata.request_reasoning_disposition
    }

    /// #1823: the batch's reasoning preference is a set fold (order never
    /// matters), an explicit reasoning setting on any contributor supersedes
    /// it, an unrelated explicit knob does not, and a batch without any
    /// preference takes the path it always took.
    #[test]
    fn batch_reasoning_preference_is_an_order_independent_fold() {
        use ReasoningContributor::*;
        use meerkat_core::lifecycle::run_primitive::ReasoningBatchDisposition as D;
        use meerkat_core::model_profile::capabilities::EffortLevel::{High, Low};
        let cases: Vec<(Vec<ReasoningContributor>, Option<D>)> = vec![
            (vec![Prefers(Low)], Some(D::Apply(Low))),
            (vec![Prefers(Low), Prefers(Low)], Some(D::Apply(Low))),
            (
                vec![Prefers(Low), UnrelatedKnob],
                Some(D::MixedWithUnpreferred),
            ),
            (vec![Prefers(Low), Plain], Some(D::MixedWithUnpreferred)),
            (vec![Prefers(Low), Prefers(High)], Some(D::Conflicting)),
            (vec![Prefers(Low), Explicit], Some(D::SupersededByExplicit)),
            (vec![ExplicitAndPrefers(Low)], Some(D::SupersededByExplicit)),
            (
                vec![Prefers(Low), Prefers(High), Plain],
                Some(D::Conflicting),
            ),
            (
                vec![Prefers(Low), Prefers(High), Explicit],
                Some(D::SupersededByExplicit),
            ),
            (
                vec![Prefers(Low), Prefers(Low), Plain],
                Some(D::MixedWithUnpreferred),
            ),
            (vec![Plain], None),
            (vec![Explicit, Plain], None),
            (vec![UnrelatedKnob], None),
        ];
        for (contributors, expected) in cases {
            // Every ordering of the contributors folds to the same result.
            let mut order: Vec<usize> = (0..contributors.len()).collect();
            loop {
                let ordered = order
                    .iter()
                    .map(|index| contributors[*index])
                    .collect::<Vec<_>>();
                assert_eq!(reasoning_disposition(&ordered), expected, "{ordered:?}");
                if !next_permutation(&mut order) {
                    break;
                }
            }
        }
    }

    fn next_permutation(order: &mut [usize]) -> bool {
        let Some(pivot) = (1..order.len()).rev().find(|&i| order[i - 1] < order[i]) else {
            return false;
        };
        let swap = (pivot..order.len())
            .rev()
            .find(|&j| order[j] > order[pivot - 1])
            .unwrap_or(pivot);
        order.swap(pivot - 1, swap);
        order[pivot..].reverse();
        true
    }

    /// A contributor whose metadata carries the turn's reasoning effort
    /// level (set or clear) set reasoning explicitly: it supersedes the
    /// batch's soft preferences, in any order; the field itself survives the
    /// fold; and two different turn levels in one batch are a conflict.
    #[test]
    fn batch_and_join_rules() {
        use meerkat_core::lifecycle::run_primitive::{
            ReasoningBatchDisposition, RequestReasoningPreference, RuntimeTurnMetadata,
            TurnMetadataOverride,
        };
        use meerkat_core::model_profile::capabilities::EffortLevel;

        let input_with = |metadata: RuntimeTurnMetadata| {
            let mut input = make_prompt("batched");
            if let Input::Prompt(prompt) = &mut input {
                prompt.turn_metadata = Some(metadata);
            }
            (InputId::new(), input)
        };
        let turn_level = |level: TurnMetadataOverride<EffortLevel>| {
            input_with(RuntimeTurnMetadata {
                reasoning_effort: Some(level),
                ..Default::default()
            })
        };
        let prefers = |level| {
            input_with(RuntimeTurnMetadata {
                request_reasoning: Some(RequestReasoningPreference::set(level).expect("level")),
                ..Default::default()
            })
        };
        let fold = |inputs: Vec<(InputId, Input)>| {
            let semantics = inputs
                .iter()
                .map(|(_, input)| admission_semantics(input))
                .collect::<Vec<_>>();
            merge_batch_turn_metadata(&inputs, &semantics)
        };

        for level in [
            TurnMetadataOverride::Set(EffortLevel::High),
            TurnMetadataOverride::Clear,
        ] {
            for inputs in [
                vec![turn_level(level.clone()), prefers(EffortLevel::Low)],
                vec![prefers(EffortLevel::Low), turn_level(level.clone())],
            ] {
                let metadata = fold(inputs)
                    .expect("a turn level and a preference fold")
                    .expect("metadata");
                assert_eq!(
                    metadata.request_reasoning_disposition,
                    Some(ReasoningBatchDisposition::SupersededByExplicit),
                    "{level:?}"
                );
                assert_eq!(metadata.reasoning_effort, Some(level.clone()));
            }
        }

        // Without a preference in the batch there is no disposition, and the
        // turn level is carried.
        let metadata = fold(vec![turn_level(TurnMetadataOverride::Set(
            EffortLevel::High,
        ))])
        .expect("one turn level folds")
        .expect("metadata");
        assert_eq!(metadata.request_reasoning_disposition, None);
        assert_eq!(
            metadata.reasoning_effort,
            Some(TurnMetadataOverride::Set(EffortLevel::High))
        );

        // Two different turn levels in one batch are a typed conflict.
        let conflict = fold(vec![
            turn_level(TurnMetadataOverride::Set(EffortLevel::High)),
            turn_level(TurnMetadataOverride::Set(EffortLevel::Low)),
        ])
        .expect_err("two turn levels in one batch conflict");
        assert_eq!(conflict.field, "reasoning_effort");
    }

    #[test]
    fn merged_turn_metadata_clears_distinct_transcript_identities() {
        let mut first = make_peer_message("peer-1", "hello");
        let mut second = make_peer_message("peer-2", "again");
        if let Input::Peer(peer) = &mut first {
            peer.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(1)));
        }
        if let Input::Peer(peer) = &mut second {
            peer.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(2)));
        }
        let first_semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(&first, true)
                .unwrap();
        let second_semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &second, true,
            )
            .unwrap();
        let inputs = vec![(InputId::new(), first), (InputId::new(), second)];
        let semantics = vec![first_semantics, second_semantics];

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .unwrap()
            .expect("metadata should still carry execution kind");

        assert!(metadata.transcript_identity.is_empty());
    }

    #[test]
    fn merged_turn_metadata_preserves_shared_objective_across_interaction_conflict() {
        let objective_id = meerkat_core::interaction::ObjectiveId(uuid::Uuid::from_u128(90));
        let mut inputs = (1_u128..=3)
            .map(|interaction| {
                let mut input = make_peer_message("peer-1", "batched");
                if let Input::Peer(peer) = &mut input {
                    peer.objective_id = Some(objective_id);
                    peer.header.correlation_id = Some(crate::CorrelationId::from_uuid(
                        uuid::Uuid::from_u128(interaction),
                    ));
                }
                input
            })
            .collect::<Vec<_>>();
        let semantics = inputs.iter().map(admission_semantics).collect::<Vec<_>>();
        let inputs = inputs
            .drain(..)
            .map(|input| (InputId::new(), input))
            .collect::<Vec<_>>();

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .unwrap()
            .expect("metadata should carry shared objective causality");

        assert_eq!(metadata.transcript_identity.interaction_id, None);
        assert_eq!(
            metadata.transcript_identity.objective_id,
            Some(objective_id)
        );
    }

    #[test]
    fn merged_turn_metadata_resolves_handling_mode_by_admission_order() {
        let prompt = |text, handling_mode| {
            Input::Prompt(crate::input::PromptInput::new(
                text,
                Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        handling_mode: Some(handling_mode),
                        ..Default::default()
                    },
                ),
            ))
        };
        let inputs = vec![
            (
                InputId::new(),
                prompt("first", meerkat_core::types::HandlingMode::Queue),
            ),
            (
                InputId::new(),
                prompt("second", meerkat_core::types::HandlingMode::Steer),
            ),
        ];
        let semantics = vec![
            crate::ingress_types::RuntimeInputSemantics {
                boundary: RunApplyBoundary::RunStart,
                execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                execution_handling_mode: None,
                peer_response_terminal_apply_intent: None,
                live_interrupt_required: false,
                live_boundary_delivery: None,
            };
            2
        ];

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("handling-mode disagreement must not reject an admitted batch")
            .expect("batch carries runtime metadata");

        assert_eq!(
            metadata.handling_mode,
            Some(meerkat_core::types::HandlingMode::Queue),
            "the earliest admitted explicit mode deterministically owns the batch turn"
        );
    }

    #[test]
    fn merged_live_steers_keep_caller_context_first_then_admission_order() {
        let caller_context =
            meerkat_core::lifecycle::run_primitive::TurnRequestContext::new("caller facts")
                .expect("non-empty caller context");
        let first = Input::Prompt(crate::input::PromptInput::new(
            "first steer",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
                    transient_turn_context: Some(caller_context),
                    ..Default::default()
                },
            ),
        ));
        let mut second =
            make_peer_message(&uuid::Uuid::from_u128(0xA3).to_string(), "second steer");
        if let Input::Peer(peer) = &mut second {
            peer.handling_mode = Some(meerkat_core::types::HandlingMode::Steer);
        }
        let live_steer = crate::ingress_types::RuntimeInputSemantics {
            boundary: RunApplyBoundary::RunCheckpoint,
            execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
            execution_handling_mode: None,
            peer_response_terminal_apply_intent: None,
            live_interrupt_required: true,
            live_boundary_delivery: None,
        };
        let inputs = vec![(first.id().clone(), first), (second.id().clone(), second)];

        let metadata = merge_batch_turn_metadata(&inputs, &[live_steer, live_steer])
            .expect("live steer metadata must merge")
            .expect("live steer batch carries metadata");

        assert_eq!(
            metadata
                .transient_turn_context
                .as_ref()
                .map(|context| context.as_str()),
            Some("caller facts")
        );
        let internal = metadata
            .transient_turn_context_appends
            .iter()
            .map(|context| context.as_str())
            .collect::<Vec<_>>();
        assert_eq!(internal.len(), 2);
        assert_eq!(internal[0], "first steer");
        assert!(internal[1].contains("second steer"));
    }

    #[test]
    fn merged_turn_metadata_does_not_reseed_conflicted_objective() {
        let first = meerkat_core::interaction::ObjectiveId(uuid::Uuid::from_u128(91));
        let conflicting = meerkat_core::interaction::ObjectiveId(uuid::Uuid::from_u128(92));
        let mut inputs = [first, conflicting, first]
            .into_iter()
            .map(|objective_id| {
                let mut input = make_peer_message("peer-1", "batched");
                if let Input::Peer(peer) = &mut input {
                    peer.objective_id = Some(objective_id);
                }
                input
            })
            .collect::<Vec<_>>();
        let semantics = inputs.iter().map(admission_semantics).collect::<Vec<_>>();
        let inputs = inputs
            .drain(..)
            .map(|input| (InputId::new(), input))
            .collect::<Vec<_>>();

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .unwrap()
            .expect("execution kind should keep metadata non-empty");

        assert_eq!(metadata.transcript_identity.objective_id, None);
    }

    fn admission_semantics(input: &Input) -> crate::ingress_types::RuntimeInputSemantics {
        crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(input, true)
            .expect("generated admission semantics")
    }

    fn requester_principal(subject: &str) -> meerkat_core::PrincipalRef {
        meerkat_core::PrincipalRef::in_domain(
            meerkat_core::PrincipalKind::Human,
            subject,
            meerkat_core::TrustDomainId::new("oidc-issuer:https://issuer.example")
                .expect("trust domain"),
        )
        .expect("qualified requester")
    }

    /// The turn's requester is the admitted input's own. A requester written
    /// into a prompt's caller-authored turn metadata never reaches the turn:
    /// the input's own requester replaces it, and an input without one
    /// stamps none.
    #[test]
    fn a_caller_written_turn_requester_is_replaced_by_the_input_s_own() {
        use meerkat_core::types::TurnRequester;
        let written = TurnRequester::direct(requester_principal("caller-written"));
        let prompt = |own: Option<meerkat_core::PrincipalRef>| {
            let mut metadata = crate::runtime_stamped_prompt_turn_metadata(None);
            metadata.transcript_identity.requester = Some(written.clone());
            let mut input = make_prompt("a prompt whose metadata names a requester");
            if let Input::Prompt(prompt) = &mut input {
                prompt.turn_metadata = Some(metadata);
            }
            input.header_mut().requester = own;
            input
        };
        for (own, expected) in [
            (None, None),
            (
                Some(requester_principal("own")),
                Some(TurnRequester::direct(requester_principal("own"))),
            ),
        ] {
            let input = prompt(own);
            let stamped = for_input(&input, admission_semantics(&input));
            assert_eq!(
                stamped.transcript_identity.requester, expected,
                "the turn names the input's own requester, never the caller-written one"
            );
        }
    }

    /// One principal, carried across a hop by one input of a batch and
    /// brought directly by another, is carried for the batch, in either
    /// order: a run is direct only when every one of its inputs is. Two
    /// direct inputs stay direct.
    #[test]
    fn one_principal_direct_and_carried_folds_to_carried() {
        use meerkat_core::types::TurnRequester;
        let principal = requester_principal("p");
        let direct = TurnRequester::direct(principal.clone());
        let carried = TurnRequester::carried(principal.clone());
        for (batch, expected) in [
            ([direct.clone(), carried.clone()], carried.clone()),
            ([carried.clone(), direct.clone()], carried.clone()),
            ([direct.clone(), direct.clone()], direct.clone()),
        ] {
            let mut consensus = RequesterConsensus::default();
            for requester in &batch {
                consensus.observe(Some(requester));
            }
            assert_eq!(
                consensus.finish().expect("one principal agrees"),
                Some(expected),
                "batch {batch:?}"
            );
        }
    }

    fn reply_context_from_overlay(
        overlay: &meerkat_core::service::TurnToolOverlay,
    ) -> meerkat_core::comms::PeerReplyDispatchContext {
        let value = overlay
            .dispatch_context
            .get(meerkat_core::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY)
            .expect("comms.peer_reply dispatch context entry");
        serde_json::from_value(value.clone()).expect("typed peer reply dispatch context")
    }

    /// Ask 26 keystone: a turn triggered by a peer message mints a typed
    /// reply-capability overlay on the batch turn metadata (dispatch-context
    /// only — no tool visibility restriction).
    #[test]
    fn peer_message_turn_mints_typed_reply_capability_overlay() {
        let peer_uuid = uuid::Uuid::from_u128(0x42);
        let interaction_uuid = uuid::Uuid::from_u128(7);
        let mut input = make_peer_message(&peer_uuid.to_string(), "hello");
        if let Input::Peer(peer) = &mut input {
            peer.header.correlation_id = Some(crate::CorrelationId::from_uuid(interaction_uuid));
        }
        let semantics = admission_semantics(&input);
        let inputs = vec![(InputId::new(), input)];

        let metadata = merge_batch_turn_metadata(&inputs, &[semantics])
            .expect("single input metadata cannot conflict")
            .expect("peer message batch carries metadata");

        let overlay = metadata
            .turn_tool_overlay
            .expect("peer message turn must mint a reply-capability overlay");
        assert_eq!(overlay.allowed_tools, None);
        assert_eq!(overlay.blocked_tools, None);
        let context = reply_context_from_overlay(&overlay);
        assert_eq!(context.deliveries.len(), 1);
        let capability = &context.deliveries[0];
        assert_eq!(
            capability.peer_id,
            meerkat_core::comms::PeerId::from_uuid(peer_uuid)
        );
        assert_eq!(capability.in_reply_to, InteractionId(interaction_uuid));
        assert_eq!(capability.display_name.as_deref(), Some("analyst-rt"));
        assert_eq!(
            capability.kind,
            meerkat_core::comms::PeerReplyDeliveryKind::Message
        );
    }

    /// A batch with two peer message deliveries mints both capabilities, in
    /// batch delivery order.
    #[test]
    fn peer_message_batch_mints_one_capability_per_delivery() {
        let first_peer = uuid::Uuid::from_u128(0xA1);
        let second_peer = uuid::Uuid::from_u128(0xA2);
        let mut first = make_peer_message(&first_peer.to_string(), "hello");
        let mut second = make_peer_message(&second_peer.to_string(), "again");
        if let Input::Peer(peer) = &mut first {
            peer.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(1)));
        }
        if let Input::Peer(peer) = &mut second {
            peer.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(2)));
        }
        let semantics = vec![admission_semantics(&first), admission_semantics(&second)];
        let inputs = vec![(InputId::new(), first), (InputId::new(), second)];

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("peer message batch must merge")
            .expect("peer message batch carries metadata");

        let overlay = metadata
            .turn_tool_overlay
            .expect("two-delivery batch must mint a reply-capability overlay");
        let context = reply_context_from_overlay(&overlay);
        assert_eq!(
            context
                .deliveries
                .iter()
                .map(|capability| (capability.peer_id, capability.in_reply_to))
                .collect::<Vec<_>>(),
            vec![
                (
                    meerkat_core::comms::PeerId::from_uuid(first_peer),
                    InteractionId(uuid::Uuid::from_u128(1))
                ),
                (
                    meerkat_core::comms::PeerId::from_uuid(second_peer),
                    InteractionId(uuid::Uuid::from_u128(2))
                ),
            ],
            "deliveries must preserve batch delivery order"
        );
    }

    /// Reply capabilities are keyed by (sender, delivery id): two senders that
    /// chose the same id each keep their own capability, so `reply_to_peer`
    /// answers ambiguous instead of routing to whichever came first, and one
    /// sender's repeated id collapses to one.
    #[test]
    fn peer_message_batch_keys_reply_capabilities_by_sender_and_id() {
        let first_peer = uuid::Uuid::from_u128(0xB1);
        let second_peer = uuid::Uuid::from_u128(0xB2);
        let shared_id = uuid::Uuid::from_u128(9);
        let message = |peer: uuid::Uuid, body: &str| {
            let mut input = make_peer_message(&peer.to_string(), body);
            if let Input::Peer(peer) = &mut input {
                peer.header.correlation_id = Some(crate::CorrelationId::from_uuid(shared_id));
            }
            input
        };
        let inputs = vec![
            (InputId::new(), message(first_peer, "from the first sender")),
            (
                InputId::new(),
                message(second_peer, "same id, second sender"),
            ),
            (
                InputId::new(),
                message(first_peer, "same id, first sender again"),
            ),
        ];
        let semantics = inputs
            .iter()
            .map(|(_, input)| admission_semantics(input))
            .collect::<Vec<_>>();

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("peer message batch must merge")
            .expect("peer message batch carries metadata");

        let overlay = metadata
            .turn_tool_overlay
            .expect("peer message batch must mint a reply-capability overlay");
        let context = reply_context_from_overlay(&overlay);
        assert_eq!(
            context
                .deliveries
                .iter()
                .map(|capability| (capability.peer_id, capability.in_reply_to))
                .collect::<Vec<_>>(),
            vec![
                (
                    meerkat_core::comms::PeerId::from_uuid(first_peer),
                    InteractionId(shared_id)
                ),
                (
                    meerkat_core::comms::PeerId::from_uuid(second_peer),
                    InteractionId(shared_id)
                ),
            ],
            "each sender keeps its own capability for a shared id, once"
        );
    }

    /// Non-message peer conventions and non-canonical peer ids mint no
    /// overlay at the batch level.
    #[test]
    fn non_reply_eligible_batches_mint_no_overlay() {
        let terminal =
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID);
        let semantics = admission_semantics(&terminal);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), terminal)], &[semantics])
            .expect("terminal batch must merge")
            .expect("terminal batch carries metadata");
        assert!(
            metadata.turn_tool_overlay.is_none(),
            "terminal peer responses must not mint a reply capability"
        );

        let mut non_canonical = make_peer_message("peer-1", "hello");
        if let Input::Peer(peer) = &mut non_canonical {
            peer.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(3)));
        }
        let semantics = admission_semantics(&non_canonical);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), non_canonical)], &[semantics])
            .expect("non-canonical peer batch must merge")
            .expect("non-canonical peer batch carries metadata");
        assert!(
            metadata.turn_tool_overlay.is_none(),
            "a non-canonical peer id must not mint a reply capability"
        );
    }

    /// The reply-capability overlay composes with a caller-supplied overlay
    /// carrying an unrelated dispatch-context key (e.g. WorkGraph attention)
    /// instead of replacing it.
    #[test]
    fn reply_capability_overlay_composes_with_existing_dispatch_context() {
        let workgraph_overlay = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: None,
            blocked_tools: Some(vec![meerkat_core::types::ToolName::from("blocked_by_flow")]),
            dispatch_context: std::collections::BTreeMap::from([(
                "workgraph.attention_projection".to_string(),
                serde_json::json!({"binding_id": "b"}),
            )]),
        };
        let prompt = Input::Prompt(crate::input::PromptInput::new(
            "carry the workgraph overlay",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    turn_tool_overlay: Some(workgraph_overlay),
                    ..Default::default()
                },
            ),
        ));
        let peer_uuid = uuid::Uuid::from_u128(0x51);
        let mut peer = make_peer_message(&peer_uuid.to_string(), "hello");
        if let Input::Peer(peer_input) = &mut peer {
            peer_input.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(4)));
        }
        let semantics = vec![admission_semantics(&prompt), admission_semantics(&peer)];
        let inputs = vec![(InputId::new(), prompt), (InputId::new(), peer)];

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("prompt + peer message batch must merge")
            .expect("batch carries metadata");

        let overlay = metadata.turn_tool_overlay.expect("composed overlay");
        assert_eq!(
            overlay.blocked_tools,
            Some(vec![meerkat_core::types::ToolName::from("blocked_by_flow")]),
            "caller overlay facts must survive the reply-capability mint"
        );
        assert_eq!(
            overlay.dispatch_context["workgraph.attention_projection"],
            serde_json::json!({"binding_id": "b"})
        );
        let context = reply_context_from_overlay(&overlay);
        assert_eq!(context.deliveries.len(), 1);
        assert_eq!(
            context.deliveries[0].peer_id,
            meerkat_core::comms::PeerId::from_uuid(peer_uuid)
        );
    }

    /// The entry by which a turn says it answers an operator prompt, as the
    /// batch's merged metadata carries it.
    fn answers_operator_prompt_entry(
        metadata: &meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata,
    ) -> Option<&serde_json::Value> {
        metadata.turn_tool_overlay.as_ref().and_then(|overlay| {
            overlay
                .dispatch_context
                .get(meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY)
        })
    }

    /// A wake as a host delivers one: a prompt of the `System` origin.
    fn make_wake_prompt(text: &str) -> Input {
        let mut wake = crate::input::PromptInput::new(text, None);
        wake.header.source = InputOrigin::System;
        Input::Prompt(wake)
    }

    /// A batch that holds an operator prompt says on the turn's overlay
    /// that the turn answers one, and changes nothing else of it: no tool
    /// is blocked or allowed, so the turn is offered what every turn is.
    #[test]
    fn a_batch_with_an_operator_prompt_says_the_turn_answers_one() {
        let prompt = make_prompt("what is the state of the build?");
        let semantics = admission_semantics(&prompt);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), prompt)], &[semantics])
            .expect("a prompt batch merges")
            .expect("a prompt batch carries metadata");

        assert_eq!(
            answers_operator_prompt_entry(&metadata),
            Some(&serde_json::json!(true))
        );
        let overlay = metadata.turn_tool_overlay.expect("the entry's overlay");
        assert_eq!(
            overlay.dispatch_context.len(),
            1,
            "the entry and nothing else: {:?}",
            overlay.dispatch_context
        );
        assert_eq!(overlay.allowed_tools, None, "no tool is allowed apart");
        assert_eq!(overlay.blocked_tools, None, "no tool is blocked");
        assert!(overlay.tool_choice_plan.is_empty(), "no tool choice is set");
    }

    /// A batch that mixes an operator prompt with another input says so
    /// too, beside what the other input brings: here a peer message's
    /// reply capability.
    #[test]
    fn a_batch_that_mixes_an_operator_prompt_with_a_peer_message_says_so_too() {
        let prompt = make_prompt("what is the state of the build?");
        let peer_uuid = uuid::Uuid::from_u128(0x52);
        let mut peer = make_peer_message(&peer_uuid.to_string(), "hello");
        if let Input::Peer(peer_input) = &mut peer {
            peer_input.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(5)));
        }
        let semantics = vec![admission_semantics(&peer), admission_semantics(&prompt)];
        let inputs = vec![(InputId::new(), peer), (InputId::new(), prompt)];

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("a peer message and a prompt merge")
            .expect("the batch carries metadata");

        assert_eq!(
            answers_operator_prompt_entry(&metadata),
            Some(&serde_json::json!(true))
        );
        let overlay = metadata.turn_tool_overlay.expect("the composed overlay");
        assert_eq!(reply_context_from_overlay(&overlay).deliveries.len(), 1);
        assert_eq!(overlay.blocked_tools, None, "no tool is blocked");
    }

    /// A batch without an operator prompt carries no such entry: a wake's
    /// prompt of the `System` origin and a peer's message start turns that
    /// may end by a declaration of no action.
    #[test]
    fn a_batch_without_an_operator_prompt_carries_no_such_entry() {
        let wake = make_wake_prompt("a nightly check woke you");
        let semantics = admission_semantics(&wake);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), wake)], &[semantics])
            .expect("a wake batch merges")
            .expect("a wake batch carries metadata");
        assert_eq!(answers_operator_prompt_entry(&metadata), None);
        assert!(
            metadata.turn_tool_overlay.is_none(),
            "a wake's prompt mints no overlay: {:?}",
            metadata.turn_tool_overlay
        );

        let mut peer = make_peer_message(&uuid::Uuid::from_u128(0x53).to_string(), "hello");
        if let Input::Peer(peer_input) = &mut peer {
            peer_input.header.correlation_id =
                Some(crate::CorrelationId::from_uuid(uuid::Uuid::from_u128(6)));
        }
        let semantics = admission_semantics(&peer);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), peer)], &[semantics])
            .expect("a peer batch merges")
            .expect("a peer batch carries metadata");
        assert_eq!(answers_operator_prompt_entry(&metadata), None);
    }

    /// The entry is the batch's, not one prompt's own overlay: two operator
    /// prompts of one batch merge as before where only one of them carries a
    /// caller's overlay, and the caller's overlay stands beside the entry.
    #[test]
    fn two_operator_prompts_still_merge_where_one_carries_a_callers_overlay() {
        let callers = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: None,
            blocked_tools: Some(vec![meerkat_core::types::ToolName::from(
                "blocked_by_caller",
            )]),
            dispatch_context: std::collections::BTreeMap::new(),
        };
        let with_overlay = Input::Prompt(crate::input::PromptInput::new(
            "first",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    turn_tool_overlay: Some(callers),
                    ..Default::default()
                },
            ),
        ));
        let plain = make_prompt("second");
        let semantics = vec![
            admission_semantics(&with_overlay),
            admission_semantics(&plain),
        ];
        let inputs = vec![(InputId::new(), with_overlay), (InputId::new(), plain)];

        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("two prompts merge")
            .expect("the batch carries metadata");

        assert_eq!(
            answers_operator_prompt_entry(&metadata),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            metadata
                .turn_tool_overlay
                .expect("the caller's overlay with the entry")
                .blocked_tools,
            Some(vec![meerkat_core::types::ToolName::from(
                "blocked_by_caller"
            )]),
            "the caller's overlay stands"
        );
    }

    /// A door's stamped metadata carries the runtime's entry, and a prompt
    /// can be admitted with that metadata as its own. The entry is the
    /// runtime's word about a turn, not something the prompt asks of its
    /// turn: the prompt's own metadata is read without it (so the prompt may
    /// join a running turn as before), and the batch writes it once.
    #[test]
    fn a_prompt_admitted_with_stamped_metadata_is_read_without_the_entry() {
        let stamped = crate::runtime_stamped_prompt_turn_metadata(None);
        assert_eq!(
            answers_operator_prompt_entry(&stamped),
            Some(&serde_json::json!(true))
        );
        let prompt = Input::Prompt(crate::input::PromptInput::new(
            "what is the state of the build?",
            Some(stamped),
        ));
        assert!(
            input_own_turn_metadata(&prompt).turn_tool_overlay.is_none(),
            "the entry is no overlay of the prompt's own"
        );
        assert_eq!(
            crate::input::admission_turn_append_shape(&prompt),
            crate::input::admission_turn_append_shape(&make_prompt(
                "what is the state of the build?"
            ))
        );

        let semantics = admission_semantics(&prompt);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), prompt)], &[semantics])
            .expect("the batch merges")
            .expect("the batch carries metadata");
        let overlay = metadata.turn_tool_overlay.expect("the batch's entry");
        assert_eq!(
            overlay.dispatch_context.len(),
            1,
            "the entry, written once: {:?}",
            overlay.dispatch_context
        );
    }

    /// An operator prompt as a host builds it for work it gives the agent:
    /// the host-work mark on the prompt's own turn metadata, beside `own`
    /// (an overlay of the host's own for this turn, if it has one).
    fn make_host_work_prompt(
        text: &str,
        own: Option<meerkat_core::service::TurnToolOverlay>,
    ) -> Input {
        let mut overlay = own.unwrap_or_default();
        overlay.dispatch_context.insert(
            meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY.to_string(),
            serde_json::json!(true),
        );
        Input::Prompt(crate::input::PromptInput::new(
            text,
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    turn_tool_overlay: Some(overlay),
                    ..Default::default()
                },
            ),
        ))
    }

    /// An operator prompt that says it is host work does not make the turn
    /// a caller's turn: the batch carries no entry, and the mark itself is
    /// no part of the turn's metadata (no overlay is minted for it).
    #[test]
    fn an_operator_prompt_that_says_it_is_host_work_carries_no_such_entry() {
        let work = make_host_work_prompt("the nightly schedule fired", None);
        assert!(!is_callers_prompt(&work));
        let semantics = admission_semantics(&work);
        let metadata = merge_batch_turn_metadata(&[(InputId::new(), work)], &[semantics])
            .expect("a host-work batch merges")
            .expect("a host-work batch carries metadata");
        assert_eq!(answers_operator_prompt_entry(&metadata), None);
        assert!(
            metadata.turn_tool_overlay.is_none(),
            "the mark mints no overlay: {:?}",
            metadata.turn_tool_overlay
        );
    }

    /// The mark is taken off before anything else reads the prompt's
    /// metadata: the prompt is classified as the same prompt without it (it
    /// may join a running turn), an overlay the host gave beside the mark
    /// stands without it, and two host-work prompts of one batch merge where
    /// only one carries such an overlay.
    #[test]
    fn the_host_work_mark_is_no_part_of_the_turns_metadata() {
        let plain = make_prompt("work");
        let marked = make_host_work_prompt("work", None);
        assert_eq!(
            input_own_turn_metadata(&marked).turn_tool_overlay,
            input_own_turn_metadata(&plain).turn_tool_overlay
        );
        assert!(input_own_turn_metadata(&marked).joins_running_turn());
        assert_eq!(
            crate::input::admission_turn_append_shape(&marked),
            crate::input::admission_turn_append_shape(&plain)
        );

        let hosts = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: None,
            blocked_tools: Some(vec![meerkat_core::types::ToolName::from("blocked_by_host")]),
            dispatch_context: std::collections::BTreeMap::new(),
        };
        let with_overlay = make_host_work_prompt("first", Some(hosts.clone()));
        let without = make_host_work_prompt("second", None);
        let semantics = vec![
            admission_semantics(&with_overlay),
            admission_semantics(&without),
        ];
        let inputs = vec![(InputId::new(), with_overlay), (InputId::new(), without)];
        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("two host-work prompts merge")
            .expect("the batch carries metadata");
        assert_eq!(answers_operator_prompt_entry(&metadata), None);
        assert_eq!(
            metadata.turn_tool_overlay,
            Some(hosts),
            "the host's overlay stands, without the mark"
        );
    }

    /// A batch that mixes host work with a caller's prompt is a caller's
    /// turn: the mark exempts its own prompt and no other.
    #[test]
    fn host_work_beside_a_callers_prompt_is_a_callers_turn() {
        let work = make_host_work_prompt("the nightly schedule fired", None);
        let asked = make_prompt("what is the state of the build?");
        let semantics = vec![admission_semantics(&work), admission_semantics(&asked)];
        let inputs = vec![(InputId::new(), work), (InputId::new(), asked)];
        let metadata = merge_batch_turn_metadata(&inputs, &semantics)
            .expect("host work and a caller's prompt merge")
            .expect("the batch carries metadata");
        assert_eq!(
            answers_operator_prompt_entry(&metadata),
            Some(&serde_json::json!(true))
        );
        let overlay = metadata.turn_tool_overlay.expect("the entry's overlay");
        assert_eq!(
            overlay.dispatch_context.len(),
            1,
            "the entry and not the mark: {:?}",
            overlay.dispatch_context
        );
    }

    /// The mark is the host's word about an operator prompt only: on a
    /// prompt of another origin it changes nothing, and a value other than
    /// `true` is no mark.
    #[test]
    fn only_true_on_an_operator_prompt_is_the_host_work_mark() {
        let mut not_true = make_host_work_prompt("work", None);
        if let Input::Prompt(prompt) = &mut not_true
            && let Some(overlay) = prompt
                .turn_metadata
                .as_mut()
                .and_then(|metadata| metadata.turn_tool_overlay.as_mut())
        {
            overlay.dispatch_context.insert(
                meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY.to_string(),
                serde_json::json!("yes"),
            );
        }
        assert!(is_callers_prompt(&not_true));

        let mut wake = make_host_work_prompt("a nightly check woke you", None);
        if let Input::Prompt(prompt) = &mut wake {
            prompt.header.source = InputOrigin::System;
        }
        assert!(!is_callers_prompt(&wake));
    }

    fn make_terminal_peer_response(peer_id: &str, request_id: &str) -> Input {
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: Some("analyst-rt".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: request_id.into(),
                status: ResponseTerminalStatus::Completed,
            }),
            content: String::new().into(),
            payload: Some(serde_json::json!({"ok": true})),
            handling_mode: None,
            in_reply_to: None,
        })
    }

    struct CountingTurnFinalizationBoundary {
        gate: Arc<crate::tokio::sync::Mutex<()>>,
        acquisitions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutorTurnFinalizationBoundaryHandle
        for CountingTurnFinalizationBoundary
    {
        async fn acquire(
            &self,
        ) -> Result<
            Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
            CoreExecutorError,
        > {
            self.acquisitions.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Arc::clone(&self.gate).lock_owned().await))
        }
    }

    struct BoundaryApplyFailingExecutor {
        apply_calls: Arc<AtomicUsize>,
        stop_calls: Arc<AtomicUsize>,
        boundary: Arc<CountingTurnFinalizationBoundary>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for BoundaryApplyFailingExecutor {
        fn turn_finalization_boundary_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationBoundaryHandle>>
        {
            Some(self.boundary.clone())
        }

        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
        {
            self.apply_calls.fetch_add(1, Ordering::SeqCst);
            Err(CoreExecutorError::apply_failed_runtime_turn(
                "synthetic deterministic apply failure",
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// Keeps what the loop states of each dispatch, with the run it names
    /// and the run the apply that follows is for, and fails every apply.
    struct FirstDispatchRecordingExecutor {
        stated: Arc<std::sync::Mutex<Vec<meerkat_core::lifecycle::RunFirstDispatch>>>,
        stated_for: Option<RunId>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for FirstDispatchRecordingExecutor {
        fn state_first_dispatch(
            &mut self,
            run_id: &RunId,
            first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
        ) {
            self.stated_for = Some(run_id.clone());
            self.stated
                .lock()
                .expect("the stated dispatches")
                .push(first_dispatch);
        }

        async fn apply(
            &mut self,
            run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::core_executor::CoreExecutorError,
        > {
            assert_eq!(
                self.stated_for.take(),
                Some(run_id),
                "the statement before an apply names the run of that apply"
            );
            Err(
                meerkat_core::lifecycle::core_executor::CoreExecutorError::apply_failed_primitive_rejected(
                    "refused before anything ran",
                ),
            )
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            Ok(())
        }
    }

    /// THE LOOP TELLS THE EXECUTOR WHICH DISPATCH IS SHOWN FIRST. An input
    /// whose apply is refused is offered again until the machine's attempt
    /// cap. Before each apply the loop states, for the run of that apply,
    /// whether a first dispatch can be shown, from the machine's stage
    /// attempt of the input read after the stage that counted it: shown on
    /// the first dispatch, not shown on the second and the third. An
    /// executor tells a first dispatch from a later one by it.
    #[tokio::test]
    async fn the_loop_states_a_first_dispatch_only_for_the_first_stage_of_its_inputs() {
        use meerkat_core::lifecycle::RunFirstDispatch;

        let driver = make_shared_ephemeral_driver("stage-attempt-stated");
        bind_runtime_for_progress_test(&driver, "stage-attempt-stated").await;
        let input_id =
            accept_queued_input_id(&driver, make_peer_message("lead-rt", "refused each time"))
                .await;

        let stated = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut executor = FirstDispatchRecordingExecutor {
            stated: Arc::clone(&stated),
            stated_for: None,
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();
        let should_stop = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("the wake drains the refused input to its cap");
        assert!(!should_stop, "a refused input does not stop the loop");

        assert_eq!(
            *stated.lock().expect("the stated dispatches"),
            vec![
                RunFirstDispatch::Shown,
                RunFirstDispatch::NotShown,
                RunFirstDispatch::NotShown
            ],
            "only the dispatch of the first stage of the input is shown first"
        );
        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(d.input_attempt_count(&input_id), 3);
                assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned)
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// Field class (0.7.23 crew gateway): a poison input reaching the
    /// machine's max-attempts abandonment mid-wake must not wedge the queue.
    /// Pre-fix, the whole-batch defer sweep hit `GuardRejected` on the
    /// just-abandoned member ("failed to defer failed input batch behind
    /// backlog"), the loop returned with the wake dropped, and the innocent
    /// backlog stranded until an unrelated external wake (~13 minutes in the
    /// field). Post-fix the same wake keeps draining: the poison terminalizes
    /// as machine policy and the next queued input still gets its attempt.
    ///
    /// 0.8.23 strengthens the tail of the same wake. This executor fails every
    /// apply, so the backlog input's own rollback returns it to a lane with
    /// nothing else queued. Parking there was the disarmed-member defect, so
    /// the wake now carries that input through its remaining machine-owned
    /// stage attempts to the same typed terminal instead of leaving it queued
    /// for a wake nobody owes it.
    #[tokio::test]
    async fn max_attempts_abandonment_does_not_wedge_the_backlog() {
        let driver = make_shared_ephemeral_driver("defer-wedge-class");
        bind_runtime_for_progress_test(&driver, "defer-wedge-class").await;
        let poison_id =
            accept_queued_input_id(&driver, make_peer_message("lead-rt", "poison steer")).await;
        let innocent_id = accept_queued_input_id(
            &driver,
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID),
        )
        .await;

        // Two stage attempts already burned on earlier wakes: the next
        // failure is the abandonment attempt — the exact field shape.
        {
            let mut guard = driver.lock().await;
            match &mut *guard {
                crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                    d.increment_attempt_count_for_test(&poison_id).unwrap();
                    d.increment_attempt_count_for_test(&poison_id).unwrap();
                }
                _ => panic!("expected ephemeral driver"),
            }
        }

        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let boundary_acquisitions = Arc::new(AtomicUsize::new(0));
        let mut executor = BoundaryApplyFailingExecutor {
            apply_calls: Arc::clone(&apply_calls),
            stop_calls: Arc::clone(&stop_calls),
            boundary: Arc::new(CountingTurnFinalizationBoundary {
                gate: Arc::new(crate::tokio::sync::Mutex::new(())),
                acquisitions: Arc::clone(&boundary_acquisitions),
            }),
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let should_stop = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("stage-refusal terminal drain must not reacquire the held boundary");
        assert!(
            !should_stop,
            "a machine-policy abandonment must not stop the runtime loop"
        );
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);
        assert!(
            boundary_acquisitions.load(Ordering::SeqCst) > 0,
            "the regression must exercise a real turn-finalization boundary"
        );

        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&poison_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned),
                    "poison input must terminalize at the generated retry cap"
                );
                assert_eq!(d.input_attempt_count(&poison_id), 3);
                assert_eq!(
                    d.input_attempt_count(&innocent_id),
                    3,
                    "the same wake must keep draining past the abandoned poison and spend the \
                     backlog input's own machine-owned budget; a zero attempt count means the \
                     backlog wedged behind a dropped wake, and stopping at one means it parked \
                     queued with nobody coming back for it"
                );
                assert_eq!(
                    d.input_phase(&innocent_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned),
                    "an input that spends every machine-policy retry terminalizes typed"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            4,
            "one wake must attempt the poison batch and then every remaining attempt the \
             backlog input is owed"
        );
    }

    /// A run the machine marks resumable with no input bound to it has
    /// nothing to resume, and while its mark stands no queued input starts a
    /// run. The admission lap settles it: the mark clears, the lap goes
    /// round, and the input queued behind the mark is selected next. The run
    /// never reaches the executor.
    #[tokio::test]
    async fn admission_settles_a_marked_run_with_no_bound_input() {
        let driver = make_shared_ephemeral_driver("marked-run-nothing-bound");
        bind_runtime_for_progress_test(&driver, "marked-run-nothing-bound").await;
        let queued_id =
            accept_queued_input_id(&driver, make_prompt("queued behind the mark")).await;
        let run_id = RunId::new();
        {
            let mut guard = driver.lock().await;
            assert!(
                guard.shell_driver_mut().mark_run_resumable(&run_id),
                "the machine marks the run"
            );
            assert!(guard.resumed_run_bound_input_ids(&run_id).is_empty());
            assert!(
                crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                    .is_none(),
                "while the mark stands no queued input is selected"
            );
        }
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::ApplyFailingExecutor::new(
            Arc::clone(&apply_calls),
            Arc::clone(&stop_calls),
        );
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();

        let lap = admit_resumed_run(&driver, None, &mut executor, &authority_binding, run_id).await;

        assert!(
            matches!(lap, ResumedRunAdmissionLap::Again),
            "the lap that settled the run goes round again"
        );
        let guard = driver.lock().await;
        assert_eq!(
            guard.resumable_run_id(),
            None,
            "the settlement clears the mark"
        );
        assert_eq!(
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                .expect("the input queued behind the mark is selected")
                .input_ids()
                .to_vec(),
            vec![queued_id]
        );
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            0,
            "the settled run never reaches the executor"
        );
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);
    }

    /// The control of the row above: a marked run with an input still bound
    /// to it is not settled for having nothing bound. Its mark stands and its
    /// input stays bound; the lap goes on to the run's admission.
    #[tokio::test]
    async fn admission_keeps_a_marked_run_with_a_bound_input() {
        let driver = make_shared_ephemeral_driver("marked-run-input-bound");
        bind_runtime_for_progress_test(&driver, "marked-run-input-bound").await;
        let bound_id =
            accept_queued_input_id(&driver, make_prompt("bound to the marked run")).await;
        let run_id = RunId::new();
        {
            let mut guard = driver.lock().await;
            match &mut *guard {
                crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                    d.contract_begin_run_authority(run_id.clone())
                        .expect("run authority should begin through generated DSL");
                    d.machine_realize_authorized_stage_batch(
                        crate::meerkat_machine::driver::test_authorized_stage_for_run(
                            vec![bound_id.clone()],
                            run_id.clone(),
                        ),
                    )
                    .expect("input should stage for the run");
                }
                _ => panic!("expected ephemeral driver"),
            }
            // The run goes away with its input still staged for it, as a
            // run a restart left open is found.
            crate::meerkat_machine::driver::machine_apply_run_return_projection(
                &mut guard,
                &run_id,
                crate::meerkat_machine::driver::RunReturnDisposition::Rollback,
            )
            .expect("run should return through generated DSL");
            assert!(
                guard.shell_driver_mut().mark_run_resumable(&run_id),
                "the machine marks the run"
            );
            assert_eq!(
                guard.resumed_run_bound_input_ids(&run_id),
                vec![bound_id.clone()]
            );
        }
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::ApplyFailingExecutor::new(
            Arc::clone(&apply_calls),
            Arc::clone(&stop_calls),
        );
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();

        let lap = admit_resumed_run(
            &driver,
            None,
            &mut executor,
            &authority_binding,
            run_id.clone(),
        )
        .await;

        assert!(
            !matches!(lap, ResumedRunAdmissionLap::Again),
            "a run with a bound input is not settled for having nothing bound"
        );
        let guard = driver.lock().await;
        assert_eq!(
            guard.resumable_run_id(),
            Some(run_id.clone()),
            "the mark stands"
        );
        assert_eq!(
            guard.resumed_run_bound_input_ids(&run_id),
            vec![bound_id],
            "the input stays bound to the marked run"
        );
    }

    /// Mark `run_id` resumable with nothing bound to it and settle it at
    /// once, as a stop's terminalization settles a marked run: under the
    /// driver lock alone, with no queue authority held.
    async fn mark_a_run_and_settle_it_as_a_stop_does(
        driver: &crate::meerkat_machine::SharedDriver,
        run_id: &RunId,
    ) {
        let mut guard = driver.lock().await;
        assert!(
            guard.shell_driver_mut().mark_run_resumable(run_id),
            "the machine marks the run"
        );
        guard
            .settle_resumable_run_with_terminals(
                run_id,
                crate::input_state::InputAbandonReason::Cancelled,
                STOPPED_RESUMABLE_RUN_TERMINATION_REASON,
            )
            .await
            .expect("the stop settles the marked run");
        assert_eq!(
            guard.resumable_run_id(),
            None,
            "the settled run is no longer marked"
        );
        assert!(guard.resumed_run_bound_input_ids(run_id).is_empty());
    }

    /// The loop reads the marked run under one hold of the driver lock, and
    /// the admission lap locks again. A run another party settled in between
    /// is no longer marked and has nothing bound, which is also what a mark
    /// with nothing to resume looks like. The lap settles nothing for it: it
    /// goes round, and the input queued behind the ended mark is selected
    /// next.
    #[tokio::test]
    async fn admission_goes_round_for_a_run_that_is_no_longer_marked() {
        let driver = make_shared_ephemeral_driver("marked-run-settled-since");
        bind_runtime_for_progress_test(&driver, "marked-run-settled-since").await;
        let queued_id =
            accept_queued_input_id(&driver, make_prompt("queued behind the ended mark")).await;
        let run_id = RunId::new();
        mark_a_run_and_settle_it_as_a_stop_does(&driver, &run_id).await;
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::ApplyFailingExecutor::new(
            Arc::clone(&apply_calls),
            Arc::clone(&stop_calls),
        );
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();

        let lap = admit_resumed_run(&driver, None, &mut executor, &authority_binding, run_id).await;

        assert!(
            matches!(lap, ResumedRunAdmissionLap::Again),
            "a run that is no longer marked is not settled again: the lap goes round"
        );
        let guard = driver.lock().await;
        assert_eq!(guard.resumable_run_id(), None);
        assert_eq!(
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                .expect("the input queued behind the ended mark is selected")
                .input_ids()
                .to_vec(),
            vec![queued_id]
        );
        assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);
    }

    /// A persistent driver bound to a session, with the durability health a
    /// registration reads: a settlement the machine refuses marks it for a
    /// cold reload.
    fn make_shared_persistent_driver_with_health(
        name: &str,
    ) -> (
        crate::meerkat_machine::SharedDriver,
        crate::meerkat_machine::DurabilityHealthHandle,
    ) {
        let runtime_id = crate::identifiers::LogicalRuntimeId::new(name);
        let health = crate::meerkat_machine::driver::ready_durability_health_for_test();
        let mut persistent =
            crate::driver::PersistentRuntimeDriver::new_with_control_and_durability_health(
                runtime_id.clone(),
                Arc::new(crate::store::InMemoryRuntimeStore::new()),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
                Arc::new(std::sync::RwLock::new(
                    crate::driver::ephemeral::RuntimeControlProjection::default(),
                )),
                crate::driver::ephemeral::new_ingress_dsl_authority(),
                health.clone(),
            );
        persistent
            .inner_mut()
            .install_registered_authority_for_test(
                crate::meerkat_machine::dsl::SessionId::from_domain(&SessionId::new()),
                Some(&runtime_id),
                Some(1),
                Some(crate::meerkat_machine::dsl::Generation::from(1)),
                Some(crate::meerkat_machine::dsl::RuntimeEpochId::from(format!(
                    "{name}-epoch"
                ))),
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            )
            .expect("seed session-owned runtime binding");
        let driver = Arc::new(crate::tokio::sync::Mutex::new(
            crate::meerkat_machine::DriverEntry::Persistent(persistent),
        ));
        (driver, health)
    }

    /// The same on a persistent driver, where a settlement the machine
    /// refuses asks a cold reload of the registration: the lap attempts none
    /// for a run that is no longer marked, so the registration stays ready.
    #[tokio::test]
    async fn admission_of_a_run_no_longer_marked_leaves_a_persistent_registration_ready() {
        let (driver, health) =
            make_shared_persistent_driver_with_health("marked-run-settled-since-db");
        let run_id = RunId::new();
        mark_a_run_and_settle_it_as_a_stop_does(&driver, &run_id).await;
        assert!(
            health.require_ready().is_ok(),
            "the stop's own settlement leaves the registration ready"
        );
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::ApplyFailingExecutor::new(
            Arc::clone(&apply_calls),
            Arc::clone(&stop_calls),
        );
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();

        let lap = admit_resumed_run(&driver, None, &mut executor, &authority_binding, run_id).await;

        assert!(
            health.require_ready().is_ok(),
            "no settlement is attempted for a run that is no longer marked, so no cold reload \
             is asked of the registration"
        );
        assert!(
            matches!(lap, ResumedRunAdmissionLap::Again),
            "the lap goes round"
        );
        assert_eq!(driver.lock().await.resumable_run_id(), None);
        assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);
    }

    /// The settlement reads the mark again under the queue authority, in the
    /// hold of the driver lock that applies it. A run another party settled
    /// after the admission read it marked (while its admission was asked,
    /// say) is not settled again, whatever the reason the lap carries: the
    /// lap goes round and the persistent registration stays ready.
    #[tokio::test]
    async fn settlement_of_a_run_no_longer_marked_goes_round_and_attempts_nothing() {
        let (driver, health) =
            make_shared_persistent_driver_with_health("refused-run-settled-since-db");
        let run_id = RunId::new();
        mark_a_run_and_settle_it_as_a_stop_does(&driver, &run_id).await;
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::ApplyFailingExecutor::new(
            Arc::clone(&apply_calls),
            Arc::clone(&stop_calls),
        );
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();

        let lap = settle_unresumed_run(
            &driver,
            None,
            &mut executor,
            &authority_binding,
            &run_id,
            UnresumedRun::Refused {
                detail: "the admission refused the run".to_string(),
            },
        )
        .await;

        assert!(
            health.require_ready().is_ok(),
            "the settlement reads that the run is no longer marked and attempts nothing, so no \
             cold reload is asked of the registration"
        );
        assert!(
            matches!(lap, ResumedRunAdmissionLap::Again),
            "the lap goes round"
        );
        assert_eq!(driver.lock().await.resumable_run_id(), None);
        assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);
    }

    async fn accept_queued_input_id(
        driver: &crate::meerkat_machine::SharedDriver,
        input: Input,
    ) -> InputId {
        let mut guard = driver.lock().await;
        match guard
            .as_driver_mut()
            .accept_input(input)
            .await
            .expect("input should be accepted")
        {
            crate::accept::AcceptOutcome::Accepted { input_id, .. } => input_id,
            other => panic!("expected accepted queued input, got {other:?}"),
        }
    }

    /// Stage `input_id` for a fresh run and then run the recovery-normalization
    /// pass over the live driver, reproducing the exact field precondition: a
    /// row that was Staged when its run went away, rolled back to Queued by a
    /// recovery pass ("recovery: RollbackStaged") without the runtime loop's
    /// own failure path ever running.
    async fn stage_then_recover_rollback(
        driver: &crate::meerkat_machine::SharedDriver,
        input_id: &InputId,
    ) -> RunId {
        let staged_run_id = RunId::new();
        let mut guard = driver.lock().await;
        match &mut *guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                d.contract_begin_run_authority(staged_run_id.clone())
                    .expect("run authority should begin through generated DSL");
                d.machine_realize_authorized_stage_batch(
                    crate::meerkat_machine::driver::test_authorized_stage_for_run(
                        vec![input_id.clone()],
                        staged_run_id.clone(),
                    ),
                )
                .expect("input should stage for the run");
                assert_eq!(
                    d.input_phase(input_id),
                    Some(crate::input_state::InputLifecycleState::Staged)
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
        // The run goes away while the input is still Staged - no loop failure
        // path, so nothing resolves the staged input.
        crate::meerkat_machine::driver::machine_apply_run_return_projection(
            &mut guard,
            &staged_run_id,
            crate::meerkat_machine::driver::RunReturnDisposition::Rollback,
        )
        .expect("run should return through generated DSL");
        match &mut *guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(input_id),
                    Some(crate::input_state::InputLifecycleState::Staged),
                    "a returned run leaves the staged input for recovery to normalize"
                );
                d.recover_ephemeral()
                    .expect("recovery pass should normalize");
                assert_eq!(
                    d.input_phase(input_id),
                    Some(crate::input_state::InputLifecycleState::Queued),
                    "recovery normalizes a staged row back to queued"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
        staged_run_id
    }

    /// Field class (0.8.22 production deployment): a recovery pass rolled two
    /// members' head-of-line inputs from Staged back to Queued, keeping the
    /// durable attribution of the run they had been staged for. `StageForRun`'s
    /// `input_not_run_associated` guard then refused those inputs against every
    /// later run ("generated machine did not authorize StageForRun") even though
    /// its own update rebinds that attribution. The refusal counted no attempt,
    /// so the max-attempts valve never fired, and under `queue_mode fifo`
    /// nothing behind the refused head could run - two members were down ~4
    /// hours with 11 inputs piled up behind 2 heads. Post-fix the attribution
    /// stays durable AND the same wake re-stages the head and keeps draining the
    /// backlog behind it.
    #[tokio::test]
    async fn recovery_requeued_head_restages_and_the_backlog_drains() {
        let driver = make_shared_ephemeral_driver("stage-refusal-wedge-class");
        bind_runtime_for_progress_test(&driver, "stage-refusal-wedge-class").await;
        let head_id =
            accept_queued_input_id(&driver, make_peer_message("lead-rt", "stuck head")).await;
        let follower_id = accept_queued_input_id(
            &driver,
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID),
        )
        .await;

        let staged_run_id = stage_then_recover_rollback(&driver, &head_id).await;

        {
            let guard = driver.lock().await;
            match &*guard {
                crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                    assert_eq!(
                        d.input_last_run_id(&head_id),
                        Some(staged_run_id.clone()),
                        "a requeued input keeps the durable attribution of the run it last \
                         contributed to (pinned by recovery_replay); staging must rebind it, \
                         not refuse it"
                    );
                    assert_eq!(
                        d.input_attempt_count(&head_id),
                        1,
                        "the rolled-back staging attempt stays counted"
                    );
                    assert_eq!(
                        crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(
                            &guard
                        )
                        .expect("generated runtime-loop batch")
                        .input_ids()
                        .to_vec(),
                        vec![head_id.clone()],
                        "the requeued input is still the fifo head"
                    );
                }
                _ => panic!("expected ephemeral driver"),
            }
            drop(guard);
        }

        // The exact field refusal point: a NEW run, the recovery-requeued head
        // still carrying the attribution of the run it was rolled back from.
        let restage_run_id = RunId::new();
        {
            let mut guard = driver.lock().await;
            crate::meerkat_machine::driver::machine_begin_run(&mut guard, restage_run_id.clone())
                .expect("run authority should begin through generated DSL");
            assert!(
                crate::meerkat_machine::driver::machine_authorize_stage_for_run(
                    &guard,
                    &restage_run_id,
                    std::slice::from_ref(&head_id),
                    crate::meerkat_machine::driver::RuntimeLoopBatchSource::Queue,
                )
                .is_some(),
                "the generated authority must stage a recovery-requeued input for a new run: \
                 refusing it here is the 0.8.22 wedge - the input can never run again and every \
                 fifo follower starves behind it"
            );
        }

        let apply_calls = Arc::new(AtomicUsize::new(0));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = crate::control_plane::test_support::ApplyFailingExecutor::new(
            Arc::clone(&apply_calls),
            Arc::clone(&stop_calls),
        );
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let should_stop = process_queue(
            &driver,
            &mut executor,
            &mut effect_rx,
            None,
            &authority_binding,
            &teardown_slot,
            &mut terminal_handoff,
        )
        .await;
        assert!(
            !should_stop,
            "a recovered requeued head must not stop the runtime loop"
        );
        assert_eq!(stop_calls.load(Ordering::SeqCst), 0);

        // Exact counters, matching the exactness of the preserved
        // `max_attempts_abandonment_does_not_wedge_the_backlog` pin. The
        // executor fails every apply, so both inputs burn their generated
        // attempts either way; what discriminates staged-from-refused is
        // WHERE the attempts came from.
        //
        // The loop no longer parks while a lane still holds queued work, so
        // the follower is drained to its own cap in this same wake rather than
        // left with attempts unspent. That RETIRED the follower's count as a
        // discriminator: it reaches 3 whether the head staged or was refused.
        // `apply_calls` is what still separates the two, and it separates them
        // more sharply than before, because a refused head never applies:
        //   staged (correct): every lap of both inputs reaches the executor.
        //   refused (the regression this test exists for): only the follower's
        //     laps reach it, and the head burns its budget on refusals.
        // The rebound run association is the second live discriminator.
        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_ne!(
                    d.input_last_run_id(&head_id),
                    Some(staged_run_id.clone()),
                    "re-staging must rebind the run association away from the rolled-back run; \
                     keeping it means the head was never staged again"
                );
                assert_eq!(
                    d.input_attempt_count(&head_id),
                    3,
                    "the recovered head must burn its generated attempts through real staging"
                );
                assert_eq!(
                    d.input_attempt_count(&follower_id),
                    3,
                    "the same wake must keep draining past the recovered head, and past the \
                     follower too: a zero count means the fifo backlog wedged behind the head, \
                     and anything short of the cap means the loop parked while the lane still \
                     held selectable queued work"
                );
                assert_eq!(
                    d.input_phase(&head_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned),
                    "an always-failing executor terminalizes the head at the generated cap, \
                     which is the honest outcome; it must never sit queued and unstageable"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
        assert_eq!(
            d_follower_phase(&guard, &follower_id),
            Some(crate::input_state::InputLifecycleState::Abandoned),
            "the follower is drained to its own generated cap in this wake rather than left \
             queued with attempts unspent"
        );
        drop(guard);
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            5,
            "every lap of this wake that reaches staging must reach the executor: a refused head \
             never applies, so this count is what separates a re-staged head from a re-refused \
             one. Five, not six: the lap that carries an input past its generated cap \
             terminalizes it instead of applying it"
        );
    }

    fn d_follower_phase(
        guard: &crate::meerkat_machine::DriverEntry,
        input_id: &InputId,
    ) -> Option<crate::input_state::InputLifecycleState> {
        match guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => d.input_phase(input_id),
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// The safety valve for a genuinely unstageable queued input. `StageForRun`
    /// increments the attempt count inside its update block, which only runs
    /// when every guard PASSES, so a refused input used to accrue nothing and
    /// starve forever. The machine now owns the refusal disposition: another
    /// attempt at the back of the backlog (so a fifo follower becomes the head)
    /// until the generated retry cap, then a typed terminal outcome.
    #[tokio::test]
    async fn refused_staging_counts_attempts_then_terminalizes() {
        let driver = make_shared_ephemeral_driver("stage-refusal-valve-class");
        let head_id =
            accept_queued_input_id(&driver, make_peer_message("lead-rt", "doomed head")).await;
        let follower_id =
            accept_queued_input_id(&driver, make_peer_message("lead-rt", "innocent follower"))
                .await;

        let mut guard = driver.lock().await;
        assert_eq!(
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                .expect("generated runtime-loop batch")
                .input_ids()
                .first(),
            Some(&head_id),
            "the doomed input starts as the fifo head"
        );

        // Attempt 1: refused, counted, and deferred behind the backlog.
        let first_refusal_run = RunId::new();
        let abandoned = guard
            .resolve_unstageable_queued_inputs(
                &first_refusal_run,
                std::slice::from_ref(&head_id),
                "test staging refusal",
            )
            .await
            .expect("machine resolves a refused queued input");
        assert!(
            abandoned.is_empty(),
            "attempts remain, so nothing terminalizes yet"
        );
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(d.input_attempt_count(&head_id), 1);
                assert_eq!(
                    d.input_phase(&head_id),
                    Some(crate::input_state::InputLifecycleState::Queued)
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
        assert_eq!(
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                .expect("generated runtime-loop batch")
                .input_ids()
                .first(),
            Some(&follower_id),
            "the refused head goes behind the backlog so the follower can run"
        );

        // Burn the remaining generated attempts.
        for _ in 0..2 {
            let refusal_run = RunId::new();
            let abandoned = guard
                .resolve_unstageable_queued_inputs(
                    &refusal_run,
                    std::slice::from_ref(&head_id),
                    "test staging refusal",
                )
                .await
                .expect("machine resolves a refused queued input");
            assert!(abandoned.is_empty(), "the retry cap is not reached yet");
        }

        let terminal_refusal_run = RunId::new();
        let abandoned = guard
            .resolve_unstageable_queued_inputs(
                &terminal_refusal_run,
                std::slice::from_ref(&head_id),
                "test staging refusal",
            )
            .await
            .expect("machine resolves a refused queued input");
        assert_eq!(
            abandoned,
            vec![head_id.clone()],
            "at the generated retry cap the refused input terminalizes instead of starving"
        );
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&head_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned)
                );
                assert_eq!(
                    d.input_terminal_outcome(&head_id),
                    Some(crate::input_state::InputTerminalOutcome::Abandoned {
                        reason: crate::input_state::InputAbandonReason::MaxAttemptsExhausted {
                            attempts: 3
                        }
                    }),
                    "the terminal outcome is machine-owned and typed"
                );
                assert!(
                    !d.has_queued_input(&head_id),
                    "a terminalized input leaves the work lane"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
        assert_eq!(
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                .expect("generated runtime-loop batch")
                .input_ids()
                .to_vec(),
            vec![follower_id],
            "the backlog behind a doomed head is intact and selectable"
        );
    }

    // ─── Staged -> executing bound (field: staged 757s+ on an established run) ───

    /// Seed the runtime binding a session-owned handle bundle records. Without
    /// it there is no turn-state handle bound to this authority, the staged ->
    /// executing fact is unobservable, and the bound must refuse to escalate.
    async fn bind_runtime_for_progress_test(
        driver: &crate::meerkat_machine::SharedDriver,
        runtime_name: &str,
    ) {
        let mut guard = driver.lock().await;
        match &mut *guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => d
                .install_registered_authority_for_test(
                    crate::meerkat_machine::dsl::SessionId::from_domain(&SessionId::new()),
                    Some(&crate::identifiers::LogicalRuntimeId::new(runtime_name)),
                    Some(1),
                    Some(crate::meerkat_machine::dsl::Generation::from(1)),
                    Some(crate::meerkat_machine::dsl::RuntimeEpochId::from(
                        "progress-bound-epoch".to_string(),
                    )),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                )
                .expect("seed session-owned runtime binding"),
            _ => panic!("expected ephemeral driver"),
        }
    }

    async fn shared_authority_for_test(
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> crate::driver::ephemeral::SharedIngressDslAuthority {
        let guard = driver.lock().await;
        guard.shared_dsl_authority()
    }

    fn last_apply_failure_message(
        authority: &crate::driver::ephemeral::SharedIngressDslAuthority,
    ) -> Option<String> {
        authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .last_runtime_apply_failure_message
            .clone()
    }

    /// The consumer from the field report: it takes the run and applies
    /// nothing, forever.
    struct NotDrainingExecutor {
        entered: Arc<AtomicBool>,
        stop_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for NotDrainingExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
        {
            self.entered.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
            unreachable!("a command loop that is not draining never returns")
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// A live consumer whose turn takes far longer than the bound. It does
    /// exactly what a real agent does first: applies the primitive, moving the
    /// machine's turn phase off `ApplyingPrimitive` before the first LLM call.
    struct SlowButExecutingExecutor {
        authority: crate::driver::ephemeral::SharedIngressDslAuthority,
        applies: Arc<AtomicUsize>,
        completed: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for SlowButExecutingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
        {
            self.applies.fetch_add(1, Ordering::SeqCst);
            {
                let mut authority = self
                    .authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                    &mut *authority,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::PrimitiveApplied {
                        run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                    },
                )
                .expect("agent-side PrimitiveApplied should be legal for a started run");
            }
            crate::tokio::time::sleep(crate::run_progress::RUN_EXECUTION_START_BOUND * 10).await;
            self.completed.store(true, Ordering::SeqCst);
            Ok(
                meerkat_core::lifecycle::core_executor::CoreApplyOutput::with_untyped_snapshot(
                    meerkat_core::RunBoundaryReceiptDraft {
                        run_id,
                        boundary: RunApplyBoundary::RunStart,
                        contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                        conversation_digest: None,
                        message_count: 0,
                    },
                    None,
                    None,
                ),
            )
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    /// Field class (0.8.22, production deployment): `QueueAccepted`, then
    /// `StageForRun(run …)`, then 757+ seconds of nothing. Zero gateway lines
    /// for the run or the input, no error, no transcript append, no state
    /// change. The run existed and owned the input; the executor that had to
    /// consume it was not draining, and `StageForRun` never asked whether it
    /// could.
    ///
    /// This is the lane's regression guard: it is RED on revert, where
    /// `process_queue` hangs inside `apply` forever - the exact mute wait the
    /// field saw, with the caller waiting behind it.
    #[tokio::test(start_paused = true)]
    async fn staged_run_whose_consumer_never_executes_terminalizes_with_a_typed_reason() {
        let driver = make_shared_ephemeral_driver("consumer-not-draining");
        bind_runtime_for_progress_test(&driver, "consumer-not-draining").await;
        let authority = shared_authority_for_test(&driver).await;
        let input_id = accept_queued_input_id(&driver, make_prompt("is the door locked?")).await;

        let completions: crate::meerkat_machine::SharedCompletionRegistry = Arc::new(
            crate::tokio::sync::Mutex::new(crate::completion::CompletionRegistry::new()),
        );
        let waiter = completions.lock().await.register(input_id.clone());

        let entered = Arc::new(AtomicBool::new(false));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = NotDrainingExecutor {
            entered: Arc::clone(&entered),
            stop_calls: Arc::clone(&stop_calls),
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let should_stop = tokio::time::timeout(
            crate::run_progress::RUN_EXECUTION_START_BOUND * 8,
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                Some(&completions),
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("a staged run whose consumer never executes must not wait forever");

        assert!(
            entered.load(Ordering::SeqCst),
            "the consumer must have owned the staged run"
        );
        assert!(
            should_stop,
            "a consumer proven not to be draining must hand its executor off, not receive more work"
        );
        // The field evidence was a caller waiting forever. A terminalized input
        // with the caller still hanging would fail this lane's criterion the
        // same way the original defect did.
        let completion = tokio::time::timeout(
            crate::run_progress::RUN_EXECUTION_START_BOUND,
            waiter.try_wait_with_terminal_outcome(),
        )
        .await
        .expect("the caller must stop waiting when its run is terminalized")
        .expect("the caller must receive an authorized terminal");
        let reason = match completion.outcome() {
            crate::completion::CompletionOutcome::Abandoned { reason, .. }
            | crate::completion::CompletionOutcome::AbandonedWithError { reason, .. } => {
                reason.clone()
            }
            other => panic!("expected a typed abandoned completion, got {other:?}"),
        };
        assert!(
            reason.contains("ExecutorNotProgressing"),
            "the caller's outcome must name why its run could not progress, got: {reason}"
        );
        assert_eq!(
            completion.input_terminal_outcome(),
            Some(&crate::input_state::InputTerminalOutcome::Abandoned {
                reason: crate::input_state::InputAbandonReason::NeverExecuted,
            }),
            "the additive waiter observation must preserve the exact machine-owned cause"
        );
        let failure = last_apply_failure_message(&authority)
            .expect("the machine must record why the run could not progress");
        assert!(
            failure.contains("ExecutorNotProgressing"),
            "the recorded failure must name the reason, got: {failure}"
        );
        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned),
                    "the staged input must terminalize, never be released back into the queue \
                     where a late-draining consumer could execute the instruction twice"
                );
                assert!(
                    !d.has_queued_input(&input_id),
                    "a never-started run's contributor must never re-enter a work lane"
                );
                assert_eq!(
                    d.input_terminal_outcome(&input_id),
                    Some(crate::input_state::InputTerminalOutcome::Abandoned {
                        reason: crate::input_state::InputAbandonReason::NeverExecuted,
                    }),
                    "the durable reason must say the run never executed, not `Cancelled`: a host \
                     reading `Cancelled` here concludes a user stopped the work, and this is the \
                     one path that drives the real escalation end to end"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// The window measures staged -> executing, not how long a live turn may
    /// take. A turn that begins executing and then runs ten times longer than
    /// the bound must keep its own outcome and must never be applied twice.
    ///
    /// Mutation guard, not a regression guard: this also passes on revert,
    /// because an unbounded `apply` lets a slow executor finish. It goes RED if
    /// the escalation branch stops requiring positive proof of non-progress.
    #[tokio::test(start_paused = true)]
    async fn a_turn_that_began_executing_is_not_disturbed_by_the_bound() {
        let driver = make_shared_ephemeral_driver("slow-but-executing");
        bind_runtime_for_progress_test(&driver, "slow-but-executing").await;
        let authority = shared_authority_for_test(&driver).await;
        let input_id = accept_queued_input_id(&driver, make_prompt("is the door locked?")).await;

        let applies = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicBool::new(false));
        let mut executor = SlowButExecutingExecutor {
            authority: authority.clone(),
            applies: Arc::clone(&applies),
            completed: Arc::clone(&completed),
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let _should_stop = tokio::time::timeout(
            crate::run_progress::RUN_EXECUTION_START_BOUND * 40,
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("a slow but executing turn must still finish");

        assert!(
            completed.load(Ordering::SeqCst),
            "a live turn must run to its own completion, not be cut off at the bound"
        );
        assert_eq!(
            applies.load(Ordering::SeqCst),
            1,
            "the bound must never cause a staged instruction to be executed twice"
        );
        let failure = last_apply_failure_message(&authority);
        assert!(
            !failure
                .as_deref()
                .is_some_and(|failure| failure.contains("ExecutorNotProgressing")),
            "an executing turn must not be recorded as a non-progressing one: {failure:?}"
        );
        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_ne!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned),
                    "a turn that began executing must not be terminalized by the bound"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// The agent's side of a run, as far as the carry of job ends goes: the
    /// run's boundary asks the session's registry where the run lists from,
    /// carries through the feed's watermark, and the run then fails or
    /// completes as the row scripted it.
    struct CarryingExecutor {
        authority: crate::driver::ephemeral::SharedIngressDslAuthority,
        registry: Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
        /// What each run's boundary was answered: where it lists from, and
        /// the sequence above which an end is told for the first time.
        told: Arc<std::sync::Mutex<Vec<(u64, u64)>>>,
        /// How many of the next runs fail after their boundary carried.
        failures_left: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for CarryingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
        {
            {
                let mut authority = self
                    .authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                    &mut *authority,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::PrimitiveApplied {
                        run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                    },
                )
                .expect("agent-side PrimitiveApplied should be legal for a started run");
            }
            let told = self
                .registry
                .classify_completion_told_through(&run_id)
                .expect("the registry answers the classification")
                .expect("the runtime registry carries");
            self.told
                .lock()
                .expect("told lock")
                .push((told.cursor, told.first_told_after));
            let watermark = self.registry.completion_feed_handle().watermark();
            self.registry
                .carry_completion_cursor(&run_id, watermark)
                .expect("the boundary carries");
            if self
                .failures_left
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            {
                return Err(CoreExecutorError::apply_failed_runtime_turn(
                    "the turn fails after its boundary carried",
                ));
            }
            Ok(
                meerkat_core::lifecycle::core_executor::CoreApplyOutput::with_untyped_snapshot(
                    meerkat_core::RunBoundaryReceiptDraft {
                        run_id,
                        boundary: RunApplyBoundary::RunStart,
                        contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                        conversation_digest: None,
                        message_count: 0,
                    },
                    None,
                    None,
                ),
            )
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    /// The loop's completed-run commit takes the job ends the run carried,
    /// and nothing else does. A run that fails after its boundary carried an
    /// end takes nothing: its input is replayed, the run that replays it
    /// lists the end again (told again, not for the first time), and that
    /// run's commit takes it. The run after that lists nothing.
    ///
    /// This row stands where a composition row was planned: in the composed
    /// service every failure its stand-in provider can make ends the turn as
    /// a terminal failure that is committed and never replayed, so that rig
    /// cannot make a replaying failure honestly.
    #[tokio::test]
    async fn a_replayed_run_is_told_the_end_again_and_only_the_completed_commit_takes_it() {
        let driver = make_shared_ephemeral_driver("carry-replayed");
        bind_runtime_for_progress_test(&driver, "carry-replayed").await;
        let authority = shared_authority_for_test(&driver).await;

        let registry = Arc::new(crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
        let spec = background_spec("carry-replayed");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();
        let end = registry.completion_feed_handle().watermark();
        assert!(end > 0, "the ended operation is in the feed");
        let applied = || {
            registry
                .completion_cursor(
                    meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied,
                )
                .expect("the applied cursor is readable")
                .unwrap_or(0)
        };

        let told = Arc::new(std::sync::Mutex::new(Vec::new()));
        let failures_left = Arc::new(AtomicUsize::new(1));
        let mut executor = CarryingExecutor {
            authority,
            registry: Arc::clone(&registry),
            told: Arc::clone(&told),
            failures_left: Arc::clone(&failures_left),
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test()
            .with_completion_carry(Some(RuntimeLoopCompletionCarry {
                registry: Arc::clone(&registry)
                    as Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
                epoch_cursor_state: None,
            }));
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        accept_queued_input_id(&driver, make_prompt("is the door locked?")).await;
        let should_stop = tokio::time::timeout(
            Duration::from_secs(30),
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("the failed run and its replay drain");
        assert!(!should_stop, "the loop keeps serving");
        assert_eq!(
            told.lock().expect("told lock").clone(),
            vec![(0, 0), (0, end)],
            "the run that failed was told the end first; the run that replays its input lists it again"
        );
        assert_eq!(
            applied(),
            end,
            "the completed run's commit took the end the failed run had carried"
        );

        // The next run of the session lists nothing: the end is taken.
        accept_queued_input_id(&driver, make_prompt("and the window?")).await;
        let should_stop = tokio::time::timeout(
            Duration::from_secs(30),
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("the next run drains");
        assert!(!should_stop, "the loop keeps serving");
        assert_eq!(
            told.lock().expect("told lock").last().copied(),
            Some((end, end)),
            "the run after the commit lists from the taken end"
        );
        assert_eq!(
            told.lock().expect("told lock").len(),
            3,
            "three runs in all"
        );
    }

    /// A run that fails takes nothing, also when no run replays it: the
    /// applied cursor stays where completed runs left it.
    #[tokio::test]
    async fn a_failed_run_alone_takes_no_carried_end() {
        let driver = make_shared_ephemeral_driver("carry-failed");
        bind_runtime_for_progress_test(&driver, "carry-failed").await;
        let authority = shared_authority_for_test(&driver).await;

        let registry = Arc::new(crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
        let spec = background_spec("carry-failed");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();
        let end = registry.completion_feed_handle().watermark();

        let told = Arc::new(std::sync::Mutex::new(Vec::new()));
        // Every attempt fails: the machine's stage-attempt budget ends the
        // input, and no run commits.
        let failures_left = Arc::new(AtomicUsize::new(usize::MAX));
        let mut executor = CarryingExecutor {
            authority,
            registry: Arc::clone(&registry),
            told: Arc::clone(&told),
            failures_left,
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test()
            .with_completion_carry(Some(RuntimeLoopCompletionCarry {
                registry: Arc::clone(&registry)
                    as Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
                epoch_cursor_state: None,
            }));
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        accept_queued_input_id(&driver, make_prompt("is the door locked?")).await;
        let _should_stop = tokio::time::timeout(
            Duration::from_secs(30),
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("the failing runs drain");
        let told = told.lock().expect("told lock").clone();
        assert!(!told.is_empty(), "at least one run carried the end");
        assert!(
            told.iter().all(|(cursor, _)| *cursor == 0),
            "every failed attempt lists the end again: {told:?}"
        );
        assert_eq!(
            told.iter()
                .skip(1)
                .map(|(_, first)| *first)
                .collect::<Vec<_>>(),
            vec![end; told.len() - 1],
            "after the first attempt the end is told again, not for the first time"
        );
        assert_eq!(
            registry
                .completion_cursor(
                    meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied,
                )
                .expect("the applied cursor is readable"),
            Some(0),
            "no failed run took the end"
        );
    }

    /// The detector refuses when it cannot prove non-progress. Without a
    /// session-owned runtime binding no turn-state handle writes to this
    /// authority, so `ApplyingPrimitive` is not evidence of anything and the
    /// bound must not terminalize on it.
    ///
    /// Mutation guard, not a regression guard: asserting that the call times
    /// out is an assertion the code still waits, which also holds on revert. It
    /// goes RED if the escalation branch ever fires on an unprovable
    /// observation. The cost it documents is real - this run stays unbounded,
    /// which is why the watchdog reports it rather than the bound resolving it.
    #[tokio::test(start_paused = true)]
    async fn an_unobservable_session_refuses_to_terminalize_its_staged_run() {
        let driver = make_shared_ephemeral_driver("runtime-unbound");
        let authority = shared_authority_for_test(&driver).await;
        let input_id = accept_queued_input_id(&driver, make_prompt("is the door locked?")).await;

        let entered = Arc::new(AtomicBool::new(false));
        let stop_calls = Arc::new(AtomicUsize::new(0));
        let mut executor = NotDrainingExecutor {
            entered: Arc::clone(&entered),
            stop_calls: Arc::clone(&stop_calls),
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();

        let outcome = tokio::time::timeout(
            crate::run_progress::RUN_EXECUTION_START_BOUND * 8,
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await;

        assert!(
            outcome.is_err(),
            "an unobservable session must refuse to escalate rather than risk terminalizing live work"
        );
        assert!(
            last_apply_failure_message(&authority).is_none(),
            "refusing to escalate must not record a failure the machine cannot prove"
        );
        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Staged),
                    "an unprovable observation must leave the staged input owned by its run"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// Stage exactly one accepted input onto a fresh run, leaving the driver
    /// where the runtime loop sits when it calls `apply`.
    async fn stage_one_run_for_disposition_test(
        driver: &crate::meerkat_machine::SharedDriver,
    ) -> (RunId, InputId) {
        stage_one_run_of(driver, make_prompt("is the door locked?")).await
    }

    /// [`stage_one_run_for_disposition_test`] for a given input.
    async fn stage_one_run_of(
        driver: &crate::meerkat_machine::SharedDriver,
        input: Input,
    ) -> (RunId, InputId) {
        let input_id = accept_queued_input_id(driver, input).await;
        let batch = {
            let guard = driver.lock().await;
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                .expect("generated runtime-loop batch")
        };
        let run_id = RunId::new();
        // The starvation-valve lane made a refusal a typed `Ok` outcome, so
        // this fixture must assert it actually staged: silently proceeding
        // with nothing staged would make the expect message below a lie for
        // every disposition test built on this fixture.
        let outcome = crate::meerkat_machine::prepare_runtime_loop_batch_start(
            driver,
            run_id.clone(),
            batch,
            crate::meerkat_machine::RunlessTerminalAnnouncement::default(),
        )
        .await
        .expect("staging an accepted batch must succeed");
        assert!(
            matches!(
                outcome,
                crate::meerkat_machine::driver::RuntimeLoopBatchStart::Started
            ),
            "staging an accepted batch must succeed, got {outcome:?}"
        );
        (run_id, input_id)
    }

    /// Scoping guard for the never-started disposition. Every other failed run
    /// is still handed over as replayable here: the executor gave a received
    /// answer and nothing is in flight, so a replay repeats nothing of the
    /// failed apply itself. (Whether the run committed work that a replay
    /// would repeat is the loop's later question.) If this goes RED the new
    /// disposition has leaked into a class it does not describe.
    #[tokio::test]
    async fn an_ordinary_apply_failure_still_returns_its_contributor_to_the_work_lane() {
        let driver = make_shared_ephemeral_driver("replayed-disposition");
        let (run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;

        crate::meerkat_machine::fail_runtime_loop_run(
            &driver,
            run_id,
            CoreApplyFailureCause::executor_internal("ordinary apply failure"),
            crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
        )
        .await
        .expect("an ordinary apply failure must terminalize its run");

        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Queued),
                    "an answered failure must return its contributor to the queue"
                );
                assert!(
                    d.has_queued_input(&input_id),
                    "a replayed contributor must be lane-bound again"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// A resumed run is dispatched with its own bound inputs under the
    /// `ResumeRun` kind: the batch is read from the run's bindings, never from
    /// a lane, and the kind is stamped on the dispatched primitive only.
    #[tokio::test]
    async fn a_resumed_runs_primitive_carries_its_bound_inputs_under_the_resume_kind() {
        let driver = make_shared_ephemeral_driver("resumed-primitive");
        let (run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;

        let guard = driver.lock().await;
        assert_eq!(
            guard.resumed_run_bound_input_ids(&run_id),
            vec![input_id.clone()],
            "the staged input is the run's bound batch"
        );
        let primitive =
            resumed_run_primitive(&guard, &run_id, std::slice::from_ref(&input_id), true)
                .expect("a run's own staged input describes its resumed batch");
        assert_eq!(
            primitive.contributing_input_ids(),
            std::slice::from_ref(&input_id)
        );
        assert_eq!(
            primitive
                .turn_metadata()
                .and_then(|metadata| metadata.execution_kind),
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun),
            "the dispatched primitive carries the resume kind"
        );
        // A run without a provisional tail (a store fence gap suspended it
        // before its first round commit) starts again from the same inputs,
        // under its batch's own kind.
        let restarted =
            resumed_run_primitive(&guard, &run_id, std::slice::from_ref(&input_id), false)
                .expect("the same batch describes the run's start again");
        assert_eq!(
            restarted.contributing_input_ids(),
            std::slice::from_ref(&input_id)
        );
        assert_ne!(
            restarted
                .turn_metadata()
                .and_then(|metadata| metadata.execution_kind),
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun),
            "a run that starts again from its inputs is no resume"
        );
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => assert_eq!(
                d.input_phase(&input_id),
                Some(crate::input_state::InputLifecycleState::Staged),
                "describing the resumed batch changes no input"
            ),
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// A resumed run carries no request-only context, even while this
    /// process still holds the input that brought it: request-only context
    /// lives only with the admission that carried it, so a run resumed from
    /// its ledger (from its tail or from its inputs) recalls nothing.
    #[tokio::test]
    async fn a_resumed_run_carries_no_request_only_context() {
        let driver = make_shared_ephemeral_driver("resumed-request-only");
        let mut prompt = make_prompt("recall for this admission only");
        if let Input::Prompt(prompt) = &mut prompt {
            prompt
                .turn_metadata
                .get_or_insert_with(Default::default)
                .request_only_context = vec![
                meerkat_core::lifecycle::TurnRequestContext::new("a person's section")
                    .expect("section"),
            ];
        }
        let (run_id, input_id) = stage_one_run_of(&driver, prompt).await;
        let guard = driver.lock().await;
        for from_tail in [true, false] {
            let primitive =
                resumed_run_primitive(&guard, &run_id, std::slice::from_ref(&input_id), from_tail)
                    .expect("the run's own staged input describes its resumed batch");
            assert!(
                primitive
                    .turn_metadata()
                    .is_none_or(|metadata| metadata.request_only_context.is_empty()),
                "a resumed run (from_tail {from_tail}) carries no request-only context"
            );
        }
    }

    /// What the loop states of a dispatch. For a run's first stage the
    /// machine's count is one and a first dispatch is shown, on a staged
    /// primitive only. For a resumed run none is shown, with or without a
    /// provisional tail: it is dispatched again without a new stage, and
    /// the count its inputs kept would read as a first dispatch.
    #[tokio::test]
    async fn the_loop_shows_no_first_dispatch_for_a_resumed_run() {
        use meerkat_core::lifecycle::RunFirstDispatch;

        let driver = make_shared_ephemeral_driver("stated-stage-attempt-resumed");
        let (_run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;
        let guard = driver.lock().await;
        let staged = std::slice::from_ref(&input_id);

        let first = StageAttemptStatement::of(&guard, staged, false);
        assert_eq!(first, StageAttemptStatement::Counted(1));
        assert_eq!(first.first_dispatch(true), RunFirstDispatch::Shown);
        assert_eq!(
            first.first_dispatch(false),
            RunFirstDispatch::NotShown,
            "a primitive the loop did not stage shows no first dispatch"
        );
        assert_eq!(
            StageAttemptStatement::Counted(2).first_dispatch(true),
            RunFirstDispatch::NotShown
        );
        let resumed = StageAttemptStatement::of(&guard, staged, true);
        assert_eq!(resumed, StageAttemptStatement::ResumedRun);
        assert_eq!(resumed.first_dispatch(true), RunFirstDispatch::NotShown);
    }

    /// When the count of one input cannot be read the loop shows no first
    /// dispatch, also beside an input whose count can be read: the highest
    /// of the readable ones could be lower than the true one.
    #[tokio::test]
    async fn the_loop_shows_no_first_dispatch_when_a_count_cannot_be_read() {
        use meerkat_core::lifecycle::RunFirstDispatch;

        let driver = make_shared_ephemeral_driver("stated-stage-attempt-unread");
        let (_run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;
        let guard = driver.lock().await;

        let beside_an_unknown_input = [input_id.clone(), InputId::new()];
        let unread = StageAttemptStatement::of(&guard, &beside_an_unknown_input, false);
        assert_eq!(unread, StageAttemptStatement::CountNotRead);
        assert_eq!(unread.first_dispatch(true), RunFirstDispatch::NotShown);
        assert_eq!(
            StageAttemptStatement::of(&guard, &[InputId::new()], false),
            StageAttemptStatement::CountNotRead
        );
        assert_eq!(
            StageAttemptStatement::of(&guard, std::slice::from_ref(&input_id), false),
            StageAttemptStatement::Counted(1)
        );
    }

    /// A resumed batch names only inputs still bound to the run: another
    /// run's id finds nothing to resume and refuses to hydrate.
    #[tokio::test]
    async fn a_resumed_batch_refuses_inputs_not_bound_to_the_run() {
        let driver = make_shared_ephemeral_driver("resumed-primitive-foreign");
        let (_run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;
        let other_run = RunId::new();

        let guard = driver.lock().await;
        assert!(guard.resumed_run_bound_input_ids(&other_run).is_empty());
        assert!(
            resumed_run_primitive(&guard, &other_run, std::slice::from_ref(&input_id), true)
                .is_err(),
            "an input bound to another run is not this run's resumed batch"
        );
    }

    /// RED before the replay of applied contributors: a failed run whose
    /// contributor a committed round already applied (a resumed run's) returns
    /// it to the work lane with the staged ones. Left applied, it stayed bound
    /// to a run that ended, and a later registration found that run open and
    /// resumable again.
    #[tokio::test]
    async fn a_failed_run_replays_a_contributor_a_committed_round_applied() {
        let driver = make_shared_ephemeral_driver("replayed-applied-contributor");
        let (run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;
        {
            let mut guard = driver.lock().await;
            let receipt = meerkat_core::lifecycle::RunBoundaryReceiptDraft {
                run_id: run_id.clone(),
                boundary: RunApplyBoundary::Immediate,
                contributing_input_ids: vec![input_id.clone()],
                conversation_digest: None,
                message_count: 0,
            }
            .into_sequenced(1);
            guard
                .machine_realize_boundary_applied_in_memory(&run_id, &receipt)
                .expect("the round's boundary applies its contributor");
            match &*guard {
                crate::meerkat_machine::DriverEntry::Ephemeral(d) => assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::AppliedPendingConsumption),
                ),
                _ => panic!("expected ephemeral driver"),
            }
        }

        crate::meerkat_machine::fail_runtime_loop_run(
            &driver,
            run_id,
            CoreApplyFailureCause::executor_internal("the resumed run failed"),
            crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
        )
        .await
        .expect("a failed run terminalizes");

        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Queued),
                    "an applied contributor of a failed run replays like a staged one"
                );
                assert!(
                    d.has_queued_input(&input_id),
                    "the replayed contributor is lane-bound again"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// The double-execution refusal, at the machine realization rather than as
    /// a compensating step after it: a never-started run's contributors are
    /// terminalized by the same realization that terminalizes the run, so they
    /// are never durably queued for a successor attachment, not even briefly.
    ///
    /// Two boundary facts that claim does not cover: a crash *before* the
    /// commit leaves the row durably `Staged`, and successor recovery
    /// normalizes it to `Queued` and re-runs it - safe, because the crash took
    /// the in-flight `apply` with it, and that is the pre-existing recovery
    /// contract. A store-commit *failure without a crash* takes
    /// checkpoint-restore plus loop teardown and leaves the row `Staged` for
    /// same-process recovery to re-queue on a fresh executor while the
    /// torn-down consumer's channel may still hold the command; that is the
    /// residual double-execution window, and it is named rather than implied.
    #[tokio::test]
    async fn a_never_started_run_terminalizes_its_contributor_in_the_same_realization() {
        let driver = make_shared_ephemeral_driver("terminalized-disposition");
        let (run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;

        crate::meerkat_machine::fail_runtime_loop_run(
            &driver,
            run_id,
            CoreApplyFailureCause::executor_stopped(),
            crate::meerkat_machine::FailedRunContributorDisposition::Terminalized,
        )
        .await
        .expect("a never-started run must terminalize");

        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_phase(&input_id),
                    Some(crate::input_state::InputLifecycleState::Abandoned),
                    "a never-started run's contributor must terminalize, not re-queue"
                );
                assert!(
                    !d.has_queued_input(&input_id),
                    "a never-started run's contributor must not be lane-bound again"
                );
                // The durable reason is the whole point: a host reading this
                // row (and, once the abandon-delivery lane lands, a waiter
                // receiving it typed) must not be told an operator cancelled
                // work the runtime itself refused.
                assert_eq!(
                    d.input_terminal_outcome(&input_id),
                    Some(crate::input_state::InputTerminalOutcome::Abandoned {
                        reason: crate::input_state::InputAbandonReason::NeverExecuted,
                    }),
                    "a never-started run's contributor must carry the never-executed reason"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// The other mint site for a staged-run abandonment. An operator
    /// cancellation keeps `Cancelled`, so the two reasons stay distinguishable
    /// at the durable row that every host reads. If this and its sibling ever
    /// agree, the typed reason has stopped carrying information.
    #[tokio::test]
    async fn an_operator_cancelled_run_keeps_the_cancelled_reason() {
        let driver = make_shared_ephemeral_driver("cancelled-disposition");
        let (run_id, input_id) = stage_one_run_for_disposition_test(&driver).await;

        crate::meerkat_machine::cancel_runtime_loop_run(&driver, run_id)
            .await
            .expect("a cancelled run must terminalize");

        let guard = driver.lock().await;
        match &*guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(d) => {
                assert_eq!(
                    d.input_terminal_outcome(&input_id),
                    Some(crate::input_state::InputTerminalOutcome::Abandoned {
                        reason: crate::input_state::InputAbandonReason::Cancelled,
                    }),
                    "a genuine cancellation must keep the cancelled reason"
                );
            }
            _ => panic!("expected ephemeral driver"),
        }
    }

    /// Symmetric pin on the disposition classifier. The positive half
    /// (`ExecutorNotProgressing` -> `Terminalized`) is exercised end to end
    /// above; the negative half needs a `TeardownRequired` carrying some
    /// *other* reason, or a later widening of the match to all teardown
    /// reasons would silently start terminalizing contributors of runs whose
    /// executor answered.
    #[test]
    fn only_the_never_started_teardown_reason_terminalizes_contributors() {
        use crate::meerkat_machine::FailedRunContributorDisposition;
        use meerkat_core::lifecycle::core_executor::CoreExecutorTeardownReason;

        assert_eq!(
            failed_run_contributor_disposition(
                &CoreExecutorError::executor_not_progressing_requires_teardown(
                    "consumer never began executing"
                )
            ),
            FailedRunContributorDisposition::Terminalized
        );
        for reason in [
            CoreExecutorTeardownReason::ArchivedSession,
            CoreExecutorTeardownReason::SessionUnavailable,
            CoreExecutorTeardownReason::DurableProjectionAuthorityUnknown,
        ] {
            assert_eq!(
                failed_run_contributor_disposition(&CoreExecutorError::teardown_required(
                    reason,
                    "executor requested teardown"
                )),
                FailedRunContributorDisposition::Replayed,
                "{} is an answer the executor gave, so its contributors still replay",
                reason.as_str()
            );
        }
        assert_eq!(
            failed_run_contributor_disposition(&CoreExecutorError::Internal(
                "ordinary apply failure".into()
            )),
            FailedRunContributorDisposition::Replayed
        );
    }

    /// A failed apply whose typed reason is the reasoning effort refusal is
    /// a refused request, whatever kind the executor gave it: the machine's
    /// cause for it is `RequestRefused`. The same failure without that
    /// reason, and a failure that carries another typed reason, keep the
    /// executor's kind. The loop does not decide the refused run's end from
    /// the error: it hands every answered failure over as replayable, and
    /// the failed-run realization reads the cause the machine recorded.
    #[test]
    fn a_refused_reasoning_effort_level_is_a_refused_request_for_the_machine_only() {
        use crate::meerkat_machine::FailedRunContributorDisposition;
        use crate::meerkat_machine::dsl::RuntimeApplyFailureCause;
        use meerkat_core::lifecycle::core_executor::{
            CoreApplyFailureCause, CoreApplyFailureCauseKind,
        };

        let refusal: meerkat_core::ReasoningEffortRefusal =
            serde_json::from_value(serde_json::json!({
                "requested": "max", "provider": "anthropic", "model": "claude-opus-4-5",
                "route": {"backend": "anthropic_api", "api": "messages"},
                "reason": "unsupported_level", "supported": ["low", "medium", "high"],
                "facts": "catalog",
            }))
            .unwrap();
        let reason = meerkat_core::event::AgentErrorReason::ReasoningEffortRefused {
            refusal: Box::new(refusal),
        };
        for kind in [
            CoreApplyFailureCauseKind::RuntimeTurn,
            CoreApplyFailureCauseKind::ExecutorInternal,
            CoreApplyFailureCauseKind::Unknown,
        ] {
            let refused = CoreApplyFailureCause::new(kind, "refused").with_reason(reason.clone());
            assert_eq!(
                RuntimeApplyFailureCause::from(&refused),
                RuntimeApplyFailureCause::RequestRefused,
                "{}",
                kind.as_str()
            );
            assert_eq!(
                failed_run_contributor_disposition(&CoreExecutorError::apply_failed(refused)),
                FailedRunContributorDisposition::Replayed,
                "{}",
                kind.as_str()
            );
        }

        let plain = CoreApplyFailureCause::runtime_turn("the turn could not be started");
        assert_eq!(
            RuntimeApplyFailureCause::from(&plain),
            RuntimeApplyFailureCause::RuntimeTurn
        );
        assert_eq!(
            failed_run_contributor_disposition(&CoreExecutorError::apply_failed(plain)),
            FailedRunContributorDisposition::Replayed
        );
        let rate_limited = CoreApplyFailureCause::runtime_turn("another typed reason").with_reason(
            meerkat_core::event::AgentErrorReason::LlmRateLimited {
                retry_after_ms: None,
            },
        );
        assert_eq!(
            RuntimeApplyFailureCause::from(&rate_limited),
            RuntimeApplyFailureCause::RuntimeTurn
        );
        assert_eq!(
            failed_run_contributor_disposition(&CoreExecutorError::apply_failed(rate_limited)),
            FailedRunContributorDisposition::Replayed
        );
    }

    /// An executor that refused a request before anything of it ran says so
    /// with its own kind, and the machine's cause for it is `RequestRefused`
    /// with no typed reason on the failure. The loop hands it over as
    /// replayable like every answered failure: the failed-run realization
    /// ends its contributors from the cause the machine recorded. A rejected
    /// primitive stays a rejected primitive.
    ///
    /// Red form: with the kind mapped onto another cause this row fails by
    /// its own assertion (the form that was run); with the mapping's arm
    /// removed it fails by the panic of the mapping's wildcard arm.
    #[test]
    fn the_executors_request_refused_kind_is_a_refused_request_for_the_machine() {
        use crate::meerkat_machine::FailedRunContributorDisposition;
        use crate::meerkat_machine::dsl::RuntimeApplyFailureCause;
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCause;

        let refused = CoreApplyFailureCause::request_refused("refused before it ran");
        assert_eq!(
            RuntimeApplyFailureCause::from(&refused),
            RuntimeApplyFailureCause::RequestRefused
        );
        assert_eq!(
            failed_run_contributor_disposition(&CoreExecutorError::apply_failed(refused)),
            FailedRunContributorDisposition::Replayed
        );
        assert_eq!(
            RuntimeApplyFailureCause::from(&CoreApplyFailureCause::primitive_rejected("rejected")),
            RuntimeApplyFailureCause::PrimitiveRejected
        );
    }

    #[tokio::test]
    async fn terminal_peer_responses_authorize_distinct_valid_primitives() {
        struct RecordingExecutor {
            authority: crate::driver::ephemeral::SharedIngressDslAuthority,
            applied: Vec<(RunId, RunPrimitive)>,
        }

        #[async_trait::async_trait]
        impl meerkat_core::lifecycle::CoreExecutor for RecordingExecutor {
            async fn apply(
                &mut self,
                run_id: RunId,
                primitive: RunPrimitive,
            ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
            {
                assert_eq!(
                    primitive.peer_response_terminal_apply_intent_violation(),
                    None
                );
                let input_ids = primitive.contributing_input_ids().to_vec();
                self.applied.push((run_id.clone(), primitive));
                {
                    let mut authority = self
                        .authority
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                        &mut *authority,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::PrimitiveApplied {
                            run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                        },
                    )
                    .expect("the executor starts the authorized primitive");
                }
                Ok(
                    meerkat_core::lifecycle::core_executor::CoreApplyOutput::with_untyped_snapshot(
                        meerkat_core::RunBoundaryReceiptDraft {
                            run_id,
                            boundary: RunApplyBoundary::RunStart,
                            contributing_input_ids: input_ids,
                            conversation_digest: None,
                            message_count: 0,
                        },
                        None,
                        None,
                    ),
                )
            }

            async fn cancel_after_boundary(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                panic!("valid terminal responses must not require cancellation");
            }

            async fn stop_runtime_executor(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                panic!("valid terminal responses must not require executor teardown");
            }
        }

        let driver = make_shared_ephemeral_driver("distinct-terminal-responses");
        bind_runtime_for_progress_test(&driver, "distinct-terminal-responses").await;
        let first_id = accept_queued_input_id(
            &driver,
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID),
        )
        .await;
        let second_id = accept_queued_input_id(
            &driver,
            make_terminal_peer_response(
                TEST_PEER_RESPONSE_ROUTE_ID,
                TEST_PEER_RESPONSE_REQUEST_ID_2,
            ),
        )
        .await;
        {
            let guard = driver.lock().await;
            let batch =
                crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                    .expect("real terminal-response ingress produces a generated queue batch");
            assert_eq!(batch.input_ids(), std::slice::from_ref(&first_id));
        }

        let mut executor = RecordingExecutor {
            authority: shared_authority_for_test(&driver).await,
            applied: Vec::new(),
        };
        let (_effect_tx, mut effect_rx) = tokio::sync::mpsc::channel(1);
        let authority_binding = RuntimeLoopAuthorityBinding::detached_for_test();
        let teardown_slot = RuntimeLoopTeardownSlot::pending();
        let mut terminal_handoff = RuntimeLoopTerminalHandoff::default();
        let should_stop = tokio::time::timeout(
            Duration::from_secs(5),
            process_queue(
                &driver,
                &mut executor,
                &mut effect_rx,
                None,
                &authority_binding,
                &teardown_slot,
                &mut terminal_handoff,
            ),
        )
        .await
        .expect("both terminal responses must drain without retries");
        assert!(!should_stop);
        assert_eq!(executor.applied.len(), 2);
        assert_ne!(executor.applied[0].0, executor.applied[1].0);
        for ((_, primitive), expected_id) in executor.applied.iter().zip([&first_id, &second_id]) {
            assert_eq!(
                primitive.contributing_input_ids(),
                std::slice::from_ref(expected_id)
            );
            assert!(primitive.is_peer_response_terminal_notice_and_run());
            assert_eq!(
                primitive.peer_response_terminal_apply_intent_violation(),
                None
            );
            let RunPrimitive::StagedInput(staged) = primitive else {
                panic!("terminal response must be a staged primitive");
            };
            assert_eq!(
                staged
                    .appends
                    .iter()
                    .filter(|append| append.role == ConversationAppendRole::SystemNotice)
                    .count(),
                1,
            );
        }
        let guard = driver.lock().await;
        assert!(
            crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard).is_none()
        );
        let crate::meerkat_machine::DriverEntry::Ephemeral(driver) = &*guard else {
            panic!("expected ephemeral driver");
        };
        for input_id in [&first_id, &second_id] {
            assert_eq!(
                driver.input_phase(input_id),
                Some(crate::input_state::InputLifecycleState::Consumed)
            );
            assert_eq!(driver.input_attempt_count(input_id), 1);
        }
    }

    #[tokio::test]
    async fn terminal_peer_response_runtime_capabilities_preserve_cardinality() {
        use crate::meerkat_machine::dsl::{
            InputLane,
            command_capabilities::{
                AuthorizedRuntimeLoopBatch, AuthorizedStageForRun, RuntimeLoopBatchSource,
            },
        };

        let driver = make_shared_ephemeral_driver("terminal-runtime-capabilities");
        let first_id = accept_queued_input_id(
            &driver,
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID),
        )
        .await;
        let second_id = accept_queued_input_id(
            &driver,
            make_terminal_peer_response(
                TEST_PEER_RESPONSE_ROUTE_ID,
                TEST_PEER_RESPONSE_REQUEST_ID_2,
            ),
        )
        .await;
        let ordinary_id =
            accept_queued_input_id(&driver, make_peer_message("analyst-rt", "backlog")).await;
        let authority = shared_authority_for_test(&driver).await;
        let admitted = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .clone();
        let input_ids = [
            first_id.to_string(),
            second_id.to_string(),
            ordinary_id.to_string(),
        ];
        let run_id = crate::meerkat_machine::dsl::RunId::from_domain(&RunId::new());

        for (lane, source) in [
            (InputLane::Queue, RuntimeLoopBatchSource::Queue),
            (InputLane::Steer, RuntimeLoopBatchSource::Steer),
        ] {
            // Fresh terminal ingress chooses Queue. A cloned state covers the
            // recovered Steer capability without inventing public admission.
            let mut state = admitted.clone();
            state.current_run_id = Some(run_id.clone());
            for input_id in &input_ids {
                state.input_lane.insert(input_id.clone(), lane);
                state.input_recovery_lanes.insert(input_id.clone(), lane);
            }
            let (_, selected, selected_source) =
                AuthorizedRuntimeLoopBatch::authorize_runtime_loop_batch_from_state(&state)
                    .expect("runtime DSL must authorize the first terminal input")
                    .into_parts();
            assert_eq!(selected, [input_ids[0].clone()]);
            assert_eq!(selected_source, source);

            for indexes in [[0, 1], [0, 2], [2, 0]] {
                let ids = indexes.map(|index| input_ids[index].clone());
                assert!(
                    AuthorizedStageForRun::authorize_stage_for_run_from_state(
                        &state, &ids, &run_id, source,
                    )
                    .is_none(),
                    "runtime DSL must reject a multi-input stage with a terminal response"
                );
            }
            for input_id in &input_ids {
                assert!(
                    AuthorizedStageForRun::authorize_stage_for_run_from_state(
                        &state,
                        std::slice::from_ref(input_id),
                        &run_id,
                        source,
                    )
                    .is_some(),
                    "runtime DSL must accept each valid singleton"
                );
            }
        }
    }

    #[tokio::test]
    async fn terminal_peer_response_batches_do_not_mix_with_peer_messages() {
        let terminal_first = make_shared_ephemeral_driver("terminal-first");
        let terminal_id = accept_queued_input_id(
            &terminal_first,
            make_terminal_peer_response(TEST_PEER_RESPONSE_ROUTE_ID, TEST_PEER_RESPONSE_REQUEST_ID),
        )
        .await;
        let _message_id = accept_queued_input_id(
            &terminal_first,
            make_peer_message("analyst-rt", "follow-up"),
        )
        .await;

        {
            let guard = terminal_first.lock().await;
            let batch =
                crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
                    .expect("generated terminal-first runtime-loop batch")
                    .input_ids()
                    .to_vec();
            assert_eq!(
                batch,
                vec![terminal_id],
                "terminal response batch must not absorb later normal peer messages"
            );
            assert_eq!(
                crate::meerkat_machine::machine_batch_runtime_semantics(&guard, &batch).and_then(
                    |semantics| {
                        semantics
                            .into_iter()
                            .find_map(|semantics| semantics.peer_response_terminal_apply_intent)
                    }
                ),
                Some(PeerResponseTerminalApplyIntent::AppendContentAndRun)
            );
        }

        let message_first = make_shared_ephemeral_driver("message-first");
        let message_id =
            accept_queued_input_id(&message_first, make_peer_message("analyst-rt", "first")).await;
        let _terminal_id = accept_queued_input_id(
            &message_first,
            make_terminal_peer_response(
                TEST_PEER_RESPONSE_ROUTE_ID,
                TEST_PEER_RESPONSE_REQUEST_ID_2,
            ),
        )
        .await;

        let guard = message_first.lock().await;
        let batch = crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
            .expect("generated message-first runtime-loop batch")
            .input_ids()
            .to_vec();
        assert_eq!(
            batch,
            vec![message_id],
            "normal peer message batch must not absorb later terminal responses"
        );
        assert_eq!(
            crate::meerkat_machine::machine_batch_runtime_semantics(&guard, &batch).and_then(
                |semantics| {
                    semantics
                        .into_iter()
                        .find_map(|semantics| semantics.peer_response_terminal_apply_intent)
                }
            ),
            None
        );
    }

    #[test]
    fn peer_input_with_blocks_produces_blocks_renderable() -> Result<(), String> {
        let blocks = vec![
            meerkat_core::types::ContentBlock::Text {
                text: "see this image".into(),
            },
            meerkat_core::types::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc123".into(),
            },
        ];
        let peer_id = "018f6f79-7a82-7c4e-a552-a3b86f963001";
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::Message),
            content: meerkat_core::types::ContentInput::Blocks(blocks.clone()),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let input_id = input.id().clone();
        let primitive =
            input_to_primitive(&input, input_id).expect("single input metadata cannot conflict");

        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(staged.appends.len(), 1);
        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                let Some(meerkat_core::types::SystemNoticeBlock::Comms { content, peer, .. }) =
                    got.first()
                else {
                    return Err("expected comms block".into());
                };
                assert_eq!(
                    peer.as_ref().map(|peer| peer.id),
                    Some(meerkat_core::comms::PeerId::parse(peer_id).expect("valid peer id"))
                );
                assert_eq!(content, &blocks);
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn peer_multimodal_append_keeps_source_without_duplicating_block_text() -> Result<(), String> {
        let blocks = vec![
            meerkat_core::types::ContentBlock::Text {
                text: "caption text".into(),
            },
            meerkat_core::types::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc123".into(),
            },
        ];
        let peer_id = "018f6f79-7a82-7c4e-a552-a3b86f963002";
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::Message),
            content: meerkat_core::types::ContentInput::Blocks(blocks.clone()),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let staged = match input_to_primitive(&input, input.id().clone())
            .expect("single input metadata cannot conflict")
        {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };

        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                let Some(meerkat_core::types::SystemNoticeBlock::Comms { content, peer, .. }) =
                    got.first()
                else {
                    return Err("expected comms block".into());
                };
                assert_eq!(
                    peer.as_ref().map(|peer| peer.id),
                    Some(meerkat_core::comms::PeerId::parse(peer_id).expect("valid peer id"))
                );
                assert_eq!(content, &blocks);
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn peer_image_only_blocks_keep_source_identity_without_text_duplication() -> Result<(), String>
    {
        let blocks = vec![meerkat_core::types::ContentBlock::Image {
            media_type: "image/png".into(),
            data: "abc123".into(),
        }];
        let peer_id = "018f6f79-7a82-7c4e-a552-a3b86f963003";
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::Message),
            content: meerkat_core::types::ContentInput::Blocks(blocks.clone()),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let staged = match input_to_primitive(&input, input.id().clone())
            .expect("single input metadata cannot conflict")
        {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };

        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                let Some(meerkat_core::types::SystemNoticeBlock::Comms { content, peer, .. }) =
                    got.first()
                else {
                    return Err("expected comms block".into());
                };
                assert_eq!(
                    peer.as_ref().map(|peer| peer.id),
                    Some(meerkat_core::comms::PeerId::parse(peer_id).expect("valid peer id"))
                );
                assert_eq!(content, &blocks);
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn peer_image_only_blocks_are_the_notice_content() -> Result<(), String> {
        let blocks = vec![meerkat_core::types::ContentBlock::Image {
            media_type: "image/png".into(),
            data: "abc123".into(),
        }];
        let peer_id = "018f6f79-7a82-7c4e-a552-a3b86f963004";
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(crate::input::PeerConvention::Message),
            content: meerkat_core::types::ContentInput::Blocks(blocks.clone()),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let staged = match input_to_primitive(&input, input.id().clone())
            .expect("single input metadata cannot conflict")
        {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };

        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                let Some(meerkat_core::types::SystemNoticeBlock::Comms { content, peer, .. }) =
                    got.first()
                else {
                    return Err("expected comms block".into());
                };
                assert_eq!(
                    peer.as_ref().map(|peer| peer.id),
                    Some(meerkat_core::comms::PeerId::parse(peer_id).expect("valid peer id"))
                );
                // Single-owner semantics: the typed blocks ARE the content;
                // no synthesized caption text is merged in beside them.
                assert_eq!(content, &blocks);
            }
            other => return Err(format!("expected blocks content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn flow_step_with_blocks_produces_blocks_renderable() -> Result<(), String> {
        let blocks = vec![
            meerkat_core::types::ContentBlock::Text {
                text: "analyze this screenshot".into(),
            },
            meerkat_core::types::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc123".into(),
            },
        ];
        let input = Input::FlowStep(FlowStepInput {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Flow {
                    flow_id: "flow-1".into(),
                    step_index: 0,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            step_id: "step-1".into(),
            content: meerkat_core::types::ContentInput::Blocks(blocks.clone()),
            directed_interaction_id: None,
            turn_metadata: None,
        });
        let input_id = input.id().clone();
        let primitive = input_to_primitive(&input, input_id.clone())
            .expect("single input metadata cannot conflict");

        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(staged.appends.len(), 1);
        let source = staged.appends[0]
            .runtime_source
            .as_ref()
            .expect("the session can attribute this notice to the admitted step");
        assert_eq!(source.input_id, input_id);
        assert_eq!(source.append_ordinal, 0);
        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                assert!(matches!(
                    got.as_slice(),
                    [meerkat_core::types::SystemNoticeBlock::RuntimeNotice {
                        category, detail: None, content, ..
                    }] if category == "flow_step" && content == &blocks
                ));
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn external_event_with_blocks_produces_blocks_renderable() -> Result<(), String> {
        let blocks = vec![
            meerkat_core::types::ContentBlock::Text {
                text: "see this event".into(),
            },
            meerkat_core::types::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc123".into(),
            },
        ];
        let input = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::External {
                    source_name: "webhook".into(),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "webhook".into(),
            payload: serde_json::json!({"body": "see this event"}),
            blocks: Some(blocks.clone()),
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
        });
        let input_id = input.id().clone();
        let primitive =
            input_to_primitive(&input, input_id).expect("single input metadata cannot conflict");

        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        assert_eq!(staged.appends.len(), 1);
        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                let Some(meerkat_core::types::SystemNoticeBlock::ExternalEvent { content, .. }) =
                    got.first()
                else {
                    return Err("expected external event block".into());
                };
                assert_eq!(content, &blocks);
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn external_event_with_image_only_blocks_keeps_event_identity() -> Result<(), String> {
        let blocks = vec![meerkat_core::types::ContentBlock::Image {
            media_type: "image/png".into(),
            data: "abc123".into(),
        }];
        let input = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::External {
                    source_name: "webhook".into(),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "webhook".into(),
            payload: serde_json::json!({"body": "see attached screenshot"}),
            blocks: Some(blocks.clone()),
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
        });
        let primitive = input_to_primitive(&input, input.id().clone())
            .expect("single input metadata cannot conflict");

        let staged = match primitive {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };
        match &staged.appends[0].content {
            CoreRenderable::SystemNotice { blocks: got, .. } => {
                let Some(meerkat_core::types::SystemNoticeBlock::ExternalEvent { content, .. }) =
                    got.first()
                else {
                    return Err("expected external event block".into());
                };
                assert_eq!(content, &blocks);
            }
            other => return Err(format!("expected typed content, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn external_event_prefers_source_name_over_event_type_without_body() -> Result<(), String> {
        let input = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::External {
                    source_name: "webhook".into(),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "invoice.created".into(),
            payload: serde_json::json!({"invoice_id": "inv_123"}),
            blocks: None,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
        });

        assert_eq!(input_to_prompt(&input), "External event via webhook");
        Ok(())
    }

    #[test]
    fn plain_event_and_direct_runtime_external_event_share_projection() -> Result<(), String> {
        use crate::comms_bridge::classified_interaction_to_runtime_input;
        use crate::identifiers::LogicalRuntimeId;
        use meerkat_core::interaction::{
            InboxInteraction, InteractionContent, PeerInputCandidate, PeerInputClass,
        };

        let interaction_id = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());
        let from_comms = classified_interaction_to_runtime_input(
            &PeerInputCandidate {
                lifecycle_peer: None,
                response_terminality: None,
                ingress: meerkat_core::PeerIngressFact::plain_event(
                    interaction_id,
                    "webhook",
                    PeerInputClass::PlainEvent,
                    meerkat_core::PeerIngressKind::PlainEvent,
                    None,
                ),
                interaction: InboxInteraction {
                    objective_id: None,
                    sender_taint: None,
                    id: interaction_id,
                    from_route: None,
                    from: "event:webhook".into(),
                    content: InteractionContent::Message {
                        body: "build failed".into(),
                        blocks: None,
                        in_reply_to: None,
                    },
                    rendered_text: "External event via webhook: build failed".into(),
                    handling_mode: meerkat_core::types::HandlingMode::Queue,
                    render_metadata: None,
                },
            },
            &LogicalRuntimeId::new("test"),
        )
        .map_err(|err| err.to_string())?;

        let direct = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::External {
                    source_name: "webhook".into(),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "webhook".into(),
            payload: serde_json::json!({"body": "build failed"}),
            blocks: None,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
        });

        assert_eq!(input_to_prompt(&from_comms), input_to_prompt(&direct));
        assert_eq!(
            input_to_prompt(&direct),
            "External event via webhook: build failed"
        );
        Ok(())
    }

    #[test]
    fn external_event_with_steer_preserves_runtime_hints() -> Result<(), String> {
        let render_metadata = meerkat_core::types::RenderMetadata {
            class: meerkat_core::types::RenderClass::ExternalEvent,
            salience: meerkat_core::types::RenderSalience::Urgent,
        };
        let input = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::External {
                    source_name: "webhook".into(),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "webhook".into(),
            payload: serde_json::json!({"body": "urgent"}),
            blocks: None,
            handling_mode: meerkat_core::types::HandlingMode::Steer,
            render_metadata: Some(render_metadata.clone()),
        });

        let staged = match input_to_primitive(&input, input.id().clone())
            .expect("single input metadata cannot conflict")
        {
            RunPrimitive::StagedInput(staged) => staged,
            other => return Err(format!("expected staged input, got {other:?}")),
        };

        assert_eq!(staged.boundary, RunApplyBoundary::RunCheckpoint);
        assert_eq!(
            staged
                .turn_metadata
                .as_ref()
                .and_then(|meta| meta.handling_mode),
            Some(meerkat_core::types::HandlingMode::Steer)
        );
        assert_eq!(
            staged
                .turn_metadata
                .as_ref()
                .and_then(|meta| meta.render_metadata.clone()),
            Some(render_metadata)
        );
        Ok(())
    }

    #[tokio::test]
    async fn resolve_completion_waiters_surfaces_callback_pending() {
        let mut registry = crate::completion::CompletionRegistry::new();
        let input_id = InputId::new();
        let handle = registry.register(input_id.clone());
        let terminal = Some(CoreApplyTerminal::CallbackPending {
            tool_use_id: "call-1".to_string(),
            tool_name: "external_mock".to_string(),
            args: serde_json::json!({ "value": "browser" }),
            dedupe_key: None,
        });

        registry.resolve_process_local_runtime_completion_authorized(
            std::iter::once(input_id.clone()),
            terminal.as_ref(),
            crate::meerkat_machine::driver::test_runtime_completion_authority(
                crate::meerkat_machine::dsl::RuntimeCompletionResultClass::CallbackPending,
                crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::CallbackPending,
            ),
            None,
        );

        match handle.wait_authorized().await {
            crate::completion::CompletionOutcome::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                ..
            } => {
                assert_eq!(tool_use_id, "call-1");
                assert_eq!(tool_name, "external_mock");
                assert_eq!(args, serde_json::json!({ "value": "browser" }));
            }
            other => panic!("Expected CallbackPending, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn resolve_completion_waiters_surfaces_terminal_run_result() {
        let mut registry = crate::completion::CompletionRegistry::new();
        let input_id = InputId::new();
        let handle = registry.register(input_id.clone());
        let run_result = meerkat_core::types::RunResult {
            reasoning_effort: None,
            text: "terminal authority".to_string(),
            session_id: SessionId::new(),
            usage: meerkat_core::types::Usage::default(),
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: None,
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: None,
            run_usage: None,
            request_usage: Vec::new(),
        };
        let terminal = Some(CoreApplyTerminal::RunResult(Box::new(run_result)));

        registry.resolve_process_local_runtime_completion_authorized(
            std::iter::once(input_id.clone()),
            terminal.as_ref(),
            crate::meerkat_machine::driver::test_runtime_completion_authority(
                crate::meerkat_machine::dsl::RuntimeCompletionResultClass::Completed,
                crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::Completed,
            ),
            None,
        );

        match handle.wait_authorized().await {
            crate::completion::CompletionOutcome::Completed(result) => {
                assert_eq!(result.text, "terminal authority");
            }
            other => panic!("Expected Completed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn process_local_failed_attempt_preserves_generated_runtime_failure() {
        let mut registry = crate::completion::CompletionRegistry::new();
        let input_id = InputId::new();
        let handle = registry.register(input_id.clone());
        let error =
            meerkat_core::TurnErrorMetadata::runtime_apply_failure("injected runtime turn failure");

        registry.resolve_process_local_runtime_completion_authorized(
            std::iter::once(input_id),
            None,
            crate::meerkat_machine::driver::test_runtime_completion_authority(
                crate::meerkat_machine::dsl::RuntimeCompletionResultClass::AbandonedWithError,
                crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::RuntimeApplyFailed,
            ),
            Some(error),
        );

        match handle.try_wait().await {
            Ok(crate::completion::CompletionOutcome::AbandonedWithError { reason, error }) => {
                assert_eq!(reason, "injected runtime turn failure");
                assert_eq!(
                    error.kind,
                    meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure
                );
            }
            other => panic!("Expected generated runtime failure, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn fail_completion_waiters_surfaces_wait_error() {
        let mut registry = crate::completion::CompletionRegistry::new();
        let input_id = InputId::new();
        let handle = registry.register(input_id.clone());

        fail_completion_waiters(
            &mut registry,
            std::slice::from_ref(&input_id),
            "runtime loop failed before executor apply",
        );

        match handle.try_wait().await {
            Err(crate::completion::CompletionWaitError::AuthorityUnavailable(reason)) => {
                assert_eq!(reason, "runtime loop failed before executor apply");
            }
            other => panic!("Expected completion wait error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_feed_path_injects_inline_continuation_when_quiescent() {
        let driver = make_shared_ephemeral_driver("feed-inline");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("feed-inline");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();

        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;

        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;

        assert_eq!(
            injected,
            FeedWakeOutcome::Injected,
            "feed-backed path should inject inline when quiescent"
        );
        assert_eq!(observed_seq, feed.watermark());
        assert_eq!(last_injected_seq, feed.watermark());

        let mut guard = driver.lock().await;
        assert_eq!(guard.as_driver().active_input_ids().len(), 1);
        let crate::meerkat_machine::DriverEntry::Ephemeral(ephemeral) = &mut *guard else {
            panic!("test uses an ephemeral driver");
        };
        let (_input_id, input) = ephemeral
            .peek_next_queued_input_for_test()
            .expect("continuation should be queued inline");
        match input {
            Input::Continuation(continuation) => {
                assert_eq!(continuation.reason, "detached_background_op_completed");
                assert_eq!(
                    continuation.handling_mode,
                    meerkat_core::types::HandlingMode::Steer
                );
            }
            other => panic!("expected inline continuation injection, got {other:?}"),
        }
    }

    /// A carrier for the hand-over rows: records what it committed, answers
    /// an already committed job as such, fails the jobs it is told to, and
    /// keeps a later end back while the job it is told is still pending.
    struct RecordingCarrier {
        committed: std::sync::Mutex<Vec<String>>,
        failing: std::sync::Mutex<Vec<String>>,
        pending: std::sync::Mutex<Option<String>>,
    }

    impl RecordingCarrier {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                committed: std::sync::Mutex::new(Vec::new()),
                failing: std::sync::Mutex::new(Vec::new()),
                pending: std::sync::Mutex::new(None),
            })
        }

        fn fail(&self, job_ids: &[&str]) {
            *self.failing.lock().unwrap() = job_ids.iter().map(|id| (*id).to_string()).collect();
        }

        /// The delivery of `job_id` is committed and not settled, or (with
        /// `None`) every committed delivery is admitted or refused.
        fn pending(&self, job_id: Option<&str>) {
            *self.pending.lock().unwrap() = job_id.map(str::to_string);
        }

        fn committed(&self) -> Vec<String> {
            self.committed.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl crate::starter_job_end::StarterJobEndCarrier for RecordingCarrier {
        async fn deliver(
            &self,
            _session_id: &SessionId,
            end: crate::starter_job_end::StarterJobEnd,
        ) -> Result<crate::starter_job_end::StarterJobEndDelivery, String> {
            use crate::starter_job_end::StarterJobEndDelivery;
            if self.failing.lock().unwrap().contains(&end.job_id) {
                return Err(format!("the store refused {}", end.job_id));
            }
            if self
                .pending
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|pending| pending != &end.job_id)
            {
                return Ok(StarterJobEndDelivery::EarlierPending);
            }
            let mut committed = self.committed.lock().unwrap();
            if committed.contains(&end.job_id) {
                return Ok(StarterJobEndDelivery::AlreadyCommitted);
            }
            committed.push(end.job_id);
            Ok(StarterJobEndDelivery::Committed)
        }
    }

    /// Retained ends with the given feed sequences.
    fn retained_ends(ends: &[(&str, u64)]) -> Vec<EndedStarterJob> {
        ends.iter()
            .map(|(job_id, seq)| EndedStarterJob {
                seq: *seq,
                display_name: "shell background job".to_string(),
                job_id: (*job_id).to_string(),
                status: meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                detail: "exit code 0".to_string(),
                retained_work: Some(meerkat_core::retained_work::RetainedWorkIdentity::new(
                    "rt:session:starter",
                    meerkat_core::lifecycle::RunId::new(),
                    Vec::new(),
                    std::collections::BTreeMap::new(),
                    None,
                )),
            })
            .collect()
    }

    async fn hand_over(
        driver: &crate::meerkat_machine::SharedDriver,
        carrier: &Arc<RecordingCarrier>,
        ends: &[(&str, u64)],
    ) -> RetainedHandOver {
        hand_over_retained_starter_job_end(
            driver,
            retained_ends(ends),
            Some(Arc::clone(carrier) as Arc<dyn crate::starter_job_end::StarterJobEndCarrier>),
            &SessionId::new(),
        )
        .await
    }

    /// The chain of eight counts governed job-end turns. A hand-over that
    /// fails is asked again and takes the same place, not a second one:
    /// after five failed attempts, eight wakes still hand their ends over
    /// and the ninth is withheld.
    #[tokio::test]
    async fn a_failed_hand_over_of_a_retained_starter_job_end_takes_no_second_place() {
        let driver = make_shared_ephemeral_driver("retained-failed-hand-over");
        let carrier = RecordingCarrier::new();
        carrier.fail(&["job-0"]);
        for attempt in 0..5 {
            assert_eq!(
                hand_over(&driver, &carrier, &[("job-0", 1)]).await,
                RetainedHandOver::AskAgain,
                "failed attempt {attempt} did not leave the end with the wake"
            );
        }
        assert!(carrier.committed().is_empty());
        carrier.fail(&[]);
        let names: Vec<String> = (0..8).map(|n| format!("job-{n}")).collect();
        for (n, name) in names.iter().enumerate() {
            let seq = n as u64 + 1;
            assert_eq!(
                hand_over(&driver, &carrier, &[(name.as_str(), seq)]).await,
                RetainedHandOver::Through(seq)
            );
        }
        assert_eq!(
            carrier.committed(),
            names,
            "a failed hand-over cost a place of the eight"
        );
        // The ninth wake is at the bound: nothing is handed over, and the
        // ordinary wake is offered, which this driver admits.
        assert_eq!(
            hand_over(&driver, &carrier, &[("job-8", 9)]).await,
            RetainedHandOver::Ordinary(true)
        );
        assert_eq!(carrier.committed().len(), 8);
    }

    /// An end a wake keeps back for a later wake is still owed after the
    /// registry's bounded retention of ended operations has turned over
    /// (here a limit of one): the registration holds an end from the moment
    /// its resume is owed, not from its hand-over. The wake hands over the
    /// first of two ended starter jobs; other operations end; while the
    /// first delivery is pending the second is kept back; the delivery owner
    /// refuses the first, and the next wake finds the second and hands it
    /// over.
    #[tokio::test]
    async fn an_end_kept_back_for_a_later_wake_outlives_the_registrys_retention() {
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::with_config(
            crate::ops_lifecycle::OpsLifecycleConfig {
                max_completed: 1,
                max_concurrent: None,
            },
        );
        let ends = |name: &str, job_id: Option<&str>| {
            let spec = background_spec(name);
            let id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&id).unwrap();
            if let Some(job_id) = job_id {
                registry
                    .declare_operation_starter_job_with_retained_work(
                        &id,
                        job_id,
                        meerkat_core::retained_work::RetainedWorkIdentity::new(
                            "rt:session:starter",
                            meerkat_core::lifecycle::RunId::new(),
                            Vec::new(),
                            std::collections::BTreeMap::new(),
                            None,
                        ),
                    )
                    .unwrap();
            }
            registry
                .complete_operation(
                    &id,
                    OperationResult {
                        id: id.clone(),
                        content: "exit code 0".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .unwrap();
        };
        let owed = |job_id: &str| {
            registry
                .starter_job_end_for_resume(job_id)
                .unwrap()
                .is_some()
        };
        let driver = make_shared_ephemeral_driver("retained-kept-back-outlives");
        let carrier = RecordingCarrier::new();
        let session = SessionId::new();
        // The wake's batch past `through`, classified by the registry.
        let hand_over_past = async |through: u64| {
            let batch = registry.completion_feed_handle().list_since(through);
            hand_over_retained_starter_job_end(
                &driver,
                batch_ended_starter_jobs(&batch, through, &registry),
                Some(Arc::clone(&carrier) as Arc<dyn crate::starter_job_end::StarterJobEndCarrier>),
                &session,
            )
            .await
        };

        // Two starter jobs end; the wake hands over the first and keeps the
        // second for a later wake.
        ends("first", Some("job-first"));
        ends("second", Some("job-second"));
        assert_eq!(hand_over_past(0).await, RetainedHandOver::Through(1));
        assert_eq!(carrier.committed(), ["job-first"]);

        // More operations end than the registry retains. Both ends are
        // still owed: the committed one for the delivery owner, the one
        // kept back for the next wake.
        ends("another-1", None);
        ends("another-2", None);
        assert!(owed("job-first") && owed("job-second"));

        // While the first delivery is pending the carrier keeps the second
        // back, and it stays owed.
        carrier.pending(Some("job-first"));
        assert_eq!(hand_over_past(1).await, RetainedHandOver::AskAgain);
        ends("another-3", None);
        assert!(owed("job-first") && owed("job-second"));

        // The delivery owner refuses the first. A wake that hands the
        // refused first over again (its cursors had not moved) is answered
        // that it is already committed: the end is told once, and nothing
        // holds a refused end again.
        registry
            .release_starter_job_end_delivery("job-first")
            .unwrap();
        carrier.pending(None);
        assert_eq!(hand_over_past(0).await, RetainedHandOver::Through(1));
        assert_eq!(carrier.committed(), ["job-first"]);

        // The next wake hands the second over, under its own job, and the
        // first leaves with the retention.
        assert_eq!(hand_over_past(1).await, RetainedHandOver::Through(2));
        assert_eq!(carrier.committed(), ["job-first", "job-second"]);
        ends("another-4", None);
        assert!(owed("job-second") && !owed("job-first"));

        // A turn takes the second end: what was held for it leaves with the
        // next operation that ends.
        let cursor_state = meerkat_core::EpochCursorState::new();
        registry
            .advance_completion_cursor(
                meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied,
                registry.completion_feed_handle().watermark(),
                Some(&cursor_state),
            )
            .unwrap();
        ends("another-5", None);
        assert!(!owed("job-second"));
    }

    /// One wake starts one governed turn and strands no end. Of the
    /// retained ends a wake holds it hands over the first by feed sequence
    /// and moves through that end only. While that delivery is not settled
    /// a later end is kept back; when the delivery is refused (no turn
    /// comes of it) the next wake hands the later end over. A wake that
    /// finds its end already committed takes no place.
    #[tokio::test]
    async fn one_wake_hands_over_its_first_retained_starter_job_end_and_strands_no_later_end() {
        let driver = make_shared_ephemeral_driver("retained-one-per-wake");
        let carrier = RecordingCarrier::new();
        // Three ends in one wake, listed out of feed order: the first by
        // sequence is handed over, and the cursors move through it only.
        assert_eq!(
            hand_over(&driver, &carrier, &[("c", 3), ("a", 1), ("b", 2)]).await,
            RetainedHandOver::Through(1)
        );
        assert_eq!(carrier.committed(), ["a"]);
        // The same wake again (its cursors did not move): nothing new.
        assert_eq!(
            hand_over(&driver, &carrier, &[("a", 1), ("b", 2), ("c", 3)]).await,
            RetainedHandOver::Through(1)
        );
        assert_eq!(carrier.committed(), ["a"]);
        // The later ends, while the first delivery is not settled: kept
        // back, nothing committed, the wake asks again.
        carrier.pending(Some("a"));
        assert_eq!(
            hand_over(&driver, &carrier, &[("b", 2), ("c", 3)]).await,
            RetainedHandOver::AskAgain
        );
        assert_eq!(carrier.committed(), ["a"]);
        // The first delivery was refused, so no turn took the later ends:
        // the next wake hands the next one over.
        carrier.pending(None);
        assert_eq!(
            hand_over(&driver, &carrier, &[("b", 2), ("c", 3)]).await,
            RetainedHandOver::Through(2)
        );
        assert_eq!(carrier.committed(), ["a", "b"]);
        // Two places are taken (the repeat and the kept-back attempt took
        // none): six more wakes hand over, the next is withheld.
        for n in 0..6_u64 {
            let name = format!("more-{n}");
            assert_eq!(
                hand_over(&driver, &carrier, &[(name.as_str(), 10 + n)]).await,
                RetainedHandOver::Through(10 + n)
            );
        }
        assert_eq!(carrier.committed().len(), 8);
        assert_eq!(
            hand_over(&driver, &carrier, &[("past-the-bound", 99)]).await,
            RetainedHandOver::Ordinary(true)
        );
        assert_eq!(carrier.committed().len(), 8, "a ninth place was taken");
    }

    /// Without a carrier nothing is handed over and the ordinary wake is
    /// offered.
    #[tokio::test]
    async fn without_a_carrier_a_retained_starter_job_end_is_offered_as_the_ordinary_wake() {
        let driver = make_shared_ephemeral_driver("retained-no-carrier");
        assert_eq!(
            hand_over_retained_starter_job_end(
                &driver,
                retained_ends(&[("x", 1)]),
                None,
                &SessionId::new()
            )
            .await,
            RetainedHandOver::Ordinary(true)
        );
    }

    /// The end of a background job the session's own agent started is
    /// injected as the starter continuation: a queued content turn whose
    /// append is the job's durable record. The registry's classifier is the
    /// only thing that selects it.
    #[tokio::test]
    async fn maybe_inject_feed_wake_gives_a_starter_job_end_a_turn_that_carries_its_record() {
        let driver = make_shared_ephemeral_driver("feed-starter");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("shell background job job_feed_starter");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .declare_operation_starter_job(&op_id, "job_feed_starter")
            .unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "the job's output"))
            .unwrap();

        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;
        assert_eq!(injected, FeedWakeOutcome::Injected);
        assert_eq!(last_injected_seq, feed.watermark());

        let mut guard = driver.lock().await;
        let crate::meerkat_machine::DriverEntry::Ephemeral(ephemeral) = &mut *guard else {
            panic!("test uses an ephemeral driver");
        };
        let (input_id, input) = ephemeral
            .peek_next_queued_input_for_test()
            .expect("the continuation is queued");
        let Input::Continuation(continuation) = &input else {
            panic!("expected a continuation, got {input:?}");
        };
        assert_eq!(
            continuation.continuation_kind,
            crate::input::ContinuationKind::Ordinary
        );
        assert!(
            continuation.is_starter_job_end(),
            "the queued continuation is the job-end continuation, told by its typed turn append"
        );
        assert_eq!(
            continuation.handling_mode,
            meerkat_core::types::HandlingMode::Queue
        );
        let append = continuation
            .turn_append
            .as_ref()
            .expect("the starter continuation carries its record");
        let meerkat_core::lifecycle::run_primitive::CoreRenderable::SystemNotice { blocks, .. } =
            &append.content
        else {
            panic!("the record is a typed system notice: {append:?}");
        };
        assert_eq!(
            blocks.as_slice(),
            [meerkat_core::types::SystemNoticeBlock::BackgroundJob {
                job_id: "job_feed_starter".into(),
                display_name: Some("shell background job job_feed_starter".into()),
                status: meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                detail: Some("the job's output".into()),
                persisted: true,
            }]
        );
        let semantics = ephemeral
            .admitted_runtime_semantics(&input_id)
            .expect("admission stamped the continuation's semantics");
        assert_eq!(
            semantics.execution_kind,
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
            "admission gives the starter continuation a turn of its own"
        );
    }

    /// The driver resets the chain of job-end turns when it admits a content
    /// input that is not the system's own, and only then: the count rises
    /// with each admitted job-end turn, a system-origin prompt leaves it, an
    /// operator's prompt puts it back to zero.
    #[tokio::test]
    async fn the_driver_resets_the_job_end_chain_only_for_a_content_input_that_is_not_the_systems()
    {
        fn starter() -> Input {
            Input::Continuation(ContinuationInput::starter_job_ended(
                meerkat_core::types::SystemNoticeMessage::persisted_background_job(
                    "shell background job job_chain",
                    "job_chain",
                    meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                    "done".to_string(),
                ),
                Vec::new(),
            ))
        }
        let driver = make_shared_ephemeral_driver("chain-reset");
        let mut guard = driver.lock().await;
        let chain = |guard: &crate::meerkat_machine::DriverEntry| {
            let crate::meerkat_machine::DriverEntry::Ephemeral(ephemeral) = guard else {
                panic!("test uses an ephemeral driver");
            };
            ephemeral.with_dsl_state(|state| state.starter_continuation_chain)
        };

        for _ in 0..2 {
            guard
                .as_driver_mut()
                .accept_input(starter())
                .await
                .expect("a job-end turn is admitted while no turn is active");
        }
        assert_eq!(chain(&guard), 2);

        // The system's own prompt: a detached job's durable completion.
        let system_prompt = Input::Prompt(crate::input::PromptInput::detached_job_completed(
            "job:fork-1",
            meerkat_core::types::SystemNoticeMessage::persisted_background_job(
                "fork",
                "fork-1",
                meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                "done".to_string(),
            ),
        ));
        guard
            .as_driver_mut()
            .accept_input(system_prompt)
            .await
            .expect("the system's prompt is admitted");
        assert_eq!(chain(&guard), 2, "a system-origin prompt resets nothing");

        // Neither does the ordinary detached wake.
        guard
            .as_driver_mut()
            .accept_input(Input::Continuation(
                ContinuationInput::detached_background_op_completed(),
            ))
            .await
            .expect("the ordinary wake is admitted");
        assert_eq!(chain(&guard), 2);

        let operator_prompt = Input::Prompt(crate::input::PromptInput::new("go on", None));
        guard
            .as_driver_mut()
            .accept_input(operator_prompt)
            .await
            .expect("the operator's prompt is admitted");
        assert_eq!(chain(&guard), 0, "an operator's prompt resets the chain");
    }

    /// The job records a starter continuation carries, one per job in order,
    /// as the turn it is applied in gets them: (job id, persisted, the
    /// block's detail).
    fn carried_records(continuation: &ContinuationInput) -> Vec<(String, bool, Option<String>)> {
        continuation
            .starter_job_end_appends()
            .expect("the continuation is a job-end continuation")
            .iter()
            .map(|append| {
                let meerkat_core::lifecycle::run_primitive::CoreRenderable::SystemNotice {
                    blocks,
                    ..
                } = &append.content
                else {
                    panic!("a record is a typed system notice: {append:?}");
                };
                match blocks.as_slice() {
                    [
                        meerkat_core::types::SystemNoticeBlock::BackgroundJob {
                            job_id,
                            persisted,
                            detail,
                            ..
                        },
                    ] => (job_id.clone(), *persisted, detail.clone()),
                    other => panic!("a record holds exactly one job block: {other:?}"),
                }
            })
            .collect()
    }

    /// Ends `count` jobs on a fresh registry, each declared as the agent's
    /// own when `own(index)` says so, runs one feed wake and hands back the
    /// continuation it queued.
    async fn wake_for_ended_jobs(
        runtime_id: &str,
        count: usize,
        own: impl Fn(usize) -> bool,
    ) -> ContinuationInput {
        let driver = make_shared_ephemeral_driver(runtime_id);
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        for index in 0..count {
            let spec = background_spec(&format!("shell background job job_{index}"));
            let op_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&op_id).unwrap();
            if own(index) {
                registry
                    .declare_operation_starter_job(&op_id, &format!("job_{index}"))
                    .unwrap();
            }
            registry
                .complete_operation(&op_id, op_result(&op_id, &format!("output {index}")))
                .unwrap();
        }
        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;
        assert_eq!(injected, FeedWakeOutcome::Injected);
        assert_eq!(
            last_injected_seq,
            feed.watermark(),
            "the whole batch is taken"
        );

        let mut guard = driver.lock().await;
        assert_eq!(
            guard.as_driver().active_input_ids().len(),
            1,
            "one continuation"
        );
        let crate::meerkat_machine::DriverEntry::Ephemeral(ephemeral) = &mut *guard else {
            panic!("test uses an ephemeral driver");
        };
        let (_input_id, input) = ephemeral
            .peek_next_queued_input_for_test()
            .expect("the continuation is queued");
        match input {
            Input::Continuation(continuation) => continuation,
            other => panic!("expected a continuation, got {other:?}"),
        }
    }

    /// Every job of the agent's own that ended in one batch is carried: one
    /// continuation, one record notice per job in feed order, each in the
    /// one record shape (its own id, the bare result). A job that is not the
    /// agent's own, ended in the same batch, gets no record.
    #[tokio::test]
    async fn maybe_inject_feed_wake_carries_a_record_for_each_starter_job_ended_in_the_batch() {
        let continuation = wake_for_ended_jobs("feed-starter-batch", 3, |index| index != 1).await;
        assert_eq!(
            carried_records(&continuation),
            [
                ("job_0".to_string(), true, Some("output 0".to_string())),
                ("job_2".to_string(), true, Some("output 2".to_string())),
            ]
        );
    }

    /// At most eight records ride one continuation: of nine own jobs ended in
    /// one batch the first eight are carried, the ninth is left to the
    /// ordinary completion notice of the same request.
    #[tokio::test]
    async fn maybe_inject_feed_wake_carries_at_most_eight_starter_job_records() {
        let continuation = wake_for_ended_jobs("feed-starter-cap", 9, |_| true).await;
        let carried = carried_records(&continuation);
        assert_eq!(carried.len(), STARTER_JOB_RECORDS_MAX);
        assert_eq!(
            carried
                .iter()
                .map(|(job_id, _, _)| job_id.as_str())
                .collect::<Vec<_>>(),
            [
                "job_0", "job_1", "job_2", "job_3", "job_4", "job_5", "job_6", "job_7"
            ],
            "the first eight in feed order; job_8 is not carried"
        );
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_does_not_duplicate_an_accepted_one_shot_completion() {
        let driver = make_shared_ephemeral_driver("feed-one-shot");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("feed-one-shot");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();

        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        let binding = RuntimeLoopAuthorityBinding::detached_for_test();

        assert_eq!(
            maybe_inject_feed_wake(
                &driver,
                Some(feed.as_ref()),
                &mut observed_seq,
                &mut last_injected_seq,
                None,
                Some(&registry),
                &binding,
            )
            .await,
            FeedWakeOutcome::Injected
        );

        {
            let mut guard = driver.lock().await;
            let crate::meerkat_machine::DriverEntry::Ephemeral(ephemeral) = &mut *guard else {
                panic!("test uses an ephemeral driver");
            };
            ephemeral
                .peek_next_queued_input_for_test()
                .expect("first continuation should be accepted");
        }
        let second_driver = make_shared_ephemeral_driver("feed-one-shot-second-wake");

        assert_eq!(
            maybe_inject_feed_wake(
                &second_driver,
                Some(feed.as_ref()),
                &mut observed_seq,
                &mut last_injected_seq,
                None,
                Some(&registry),
                &binding,
            )
            .await,
            FeedWakeOutcome::Noop,
            "an accepted one-shot continuation must not be reinjected while AgentApplied catches up"
        );
        let guard = second_driver.lock().await;
        assert!(guard.as_driver().active_input_ids().is_empty());
        drop(guard);

        registry
            .advance_completion_cursor(
                meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied,
                feed.watermark(),
                None,
            )
            .expect("model successful exactly-once agent application");
        let applied_driver = make_shared_ephemeral_driver("feed-enrichment-applied");

        assert_eq!(
            maybe_inject_feed_wake(
                &applied_driver,
                Some(feed.as_ref()),
                &mut observed_seq,
                &mut last_injected_seq,
                None,
                Some(&registry),
                &binding,
            )
            .await,
            FeedWakeOutcome::Noop,
            "applied completion must remain consumed"
        );
        let guard = applied_driver.lock().await;
        assert!(guard.as_driver().active_input_ids().is_empty());
    }

    /// A detached completion the owner's own turn already applied must not
    /// wake the idle owner again: the empty resume would retire its executor
    /// (the fork_off forker churn found on #1190). A completion the agent has
    /// NOT applied still wakes it.
    #[tokio::test]
    async fn maybe_inject_feed_wake_skips_completions_the_agent_already_applied() {
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("feed-applied-in-turn");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();
        let feed = registry.completion_feed_handle();
        // The owner's turn applied the notice at its CallingLlm boundary.
        registry
            .advance_completion_cursor(
                meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied,
                feed.watermark(),
                None,
            )
            .expect("agent applied the completion in-turn");

        let driver = make_shared_ephemeral_driver("feed-applied-in-turn");
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        let binding = RuntimeLoopAuthorityBinding::detached_for_test();
        assert_eq!(
            maybe_inject_feed_wake(
                &driver,
                Some(feed.as_ref()),
                &mut observed_seq,
                &mut last_injected_seq,
                None,
                Some(&registry),
                &binding,
            )
            .await,
            FeedWakeOutcome::Noop,
            "an already-applied completion must not inject a second wake"
        );
        assert!(
            driver
                .lock()
                .await
                .as_driver()
                .active_input_ids()
                .is_empty()
        );
        assert_eq!(
            observed_seq,
            feed.watermark(),
            "the observed cursor catches up"
        );

        // A later completion the agent has not applied still wakes the owner.
        let spec = background_spec("feed-not-yet-applied");
        let later = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&later).unwrap();
        registry
            .complete_operation(&later, op_result(&later, "later"))
            .unwrap();
        let wake_driver = make_shared_ephemeral_driver("feed-not-yet-applied");
        assert_eq!(
            maybe_inject_feed_wake(
                &wake_driver,
                Some(feed.as_ref()),
                &mut observed_seq,
                &mut last_injected_seq,
                None,
                Some(&registry),
                &binding,
            )
            .await,
            FeedWakeOutcome::Injected,
            "an unapplied completion must still wake the owner"
        );
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_without_feed_is_noop() {
        let driver = make_shared_ephemeral_driver("no-feed");
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;

        let injected = maybe_inject_feed_wake(
            &driver,
            None,
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            None,
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;

        assert_eq!(
            injected,
            FeedWakeOutcome::Noop,
            "no feed means no injection"
        );
        assert_eq!(observed_seq, 0);
        assert_eq!(last_injected_seq, 0);

        let guard = driver.lock().await;
        assert!(
            guard.as_driver().active_input_ids().is_empty(),
            "no feed must not enqueue anything"
        );
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_with_feed_without_ops_authority_fails_closed() {
        let driver = make_shared_ephemeral_driver("feed-without-ops-authority");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("feed-without-ops-authority");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();

        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;

        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            None,
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;

        assert_eq!(
            injected,
            FeedWakeOutcome::StaleAuthority,
            "feed-backed wake must fail closed without generated cursor authority"
        );
        assert_eq!(observed_seq, 0);
        assert_eq!(last_injected_seq, 0);

        let guard = driver.lock().await;
        assert!(
            guard.as_driver().active_input_ids().is_empty(),
            "missing cursor authority must not enqueue a detached continuation"
        );
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_empty_feed_advances_observed_seq() {
        let driver = make_shared_ephemeral_driver("advance-only");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;

        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;

        assert_eq!(
            injected,
            FeedWakeOutcome::Noop,
            "empty feed should not inject"
        );
        assert_eq!(observed_seq, feed.watermark());
        assert_eq!(last_injected_seq, 0);

        let guard = driver.lock().await;
        assert!(guard.as_driver().active_input_ids().is_empty());
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_generated_ignore_completion_advances_observed_seq() {
        let driver = make_shared_ephemeral_driver("advance-generated-ignore");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let spec = mob_child_spec("advance-generated-ignore");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();
        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;

        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;

        assert_eq!(
            injected,
            FeedWakeOutcome::Noop,
            "generated observe-only completion should not inject"
        );
        assert_eq!(observed_seq, feed.watermark());
        assert_eq!(last_injected_seq, 0);

        let guard = driver.lock().await;
        assert!(guard.as_driver().active_input_ids().is_empty());
    }

    #[tokio::test]
    async fn maybe_inject_feed_wake_stale_observe_only_completion_does_not_advance_cursor() {
        let driver = make_shared_ephemeral_driver("advance-only-stale");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let spec = mob_child_spec("advance-only-stale");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();
        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        let stale_binding = RuntimeLoopAuthorityBinding::new(
            std::sync::Weak::<crate::meerkat_machine::MeerkatMachine>::new(),
            SessionId::new(),
        );

        let injected = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &stale_binding,
        )
        .await;

        assert_eq!(injected, FeedWakeOutcome::StaleAuthority);
        assert_eq!(
            observed_seq, 0,
            "stale runtime loop must not advance observed cursor truth"
        );
        assert_eq!(last_injected_seq, 0);
    }

    /// Fail-closed hold semantics for the 2026-07 "meerkat-machine-cleanup"
    /// hot-spin incident: a wake-worthy completion visible while the session
    /// is non-quiescent must be reported as a HOLD (`NoopHeld`), leaving the
    /// observed cursor untouched and the completion visible — and once
    /// quiescence obtains, the same feed and cursors must consume that held
    /// completion exactly once.
    #[tokio::test]
    async fn maybe_inject_feed_wake_non_quiescent_holds_completion_then_injects_after_quiescence() {
        let driver = make_shared_ephemeral_driver("feed-held-non-quiescent");
        {
            let mut guard = driver.lock().await;
            assert!(
                guard
                    .as_driver_mut()
                    .accept_input(make_prompt("block quiescence"))
                    .await
                    .is_ok(),
                "staged input should be accepted"
            );
            assert!(
                !guard.is_quiescent_for_detached_wake(),
                "a staged non-terminal input must block quiescence"
            );
        }

        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("feed-held-non-quiescent");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();

        let feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        let binding = RuntimeLoopAuthorityBinding::detached_for_test();

        let outcome = maybe_inject_feed_wake(
            &driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &binding,
        )
        .await;

        assert_eq!(
            outcome,
            FeedWakeOutcome::NoopHeld(FeedWakeHold {
                reason: FeedWakeHoldReason::NonQuiescent,
                held_watermark: feed.watermark(),
            }),
            "non-quiescent session must HOLD the wake, not report a caught-up cursor"
        );
        assert_eq!(
            observed_seq, 0,
            "held wake must not advance the observed cursor"
        );
        assert_eq!(last_injected_seq, 0);
        assert!(
            !feed.list_since(observed_seq).entries.is_empty(),
            "held completion must remain visible in the feed"
        );
        {
            let guard = driver.lock().await;
            assert_eq!(
                guard.as_driver().active_input_ids().len(),
                1,
                "held wake must not enqueue a continuation"
            );
        }

        // The hold clears (quiescence obtains): the SAME feed and cursors
        // against a quiescent driver consume the held completion exactly once.
        let quiescent_driver = make_shared_ephemeral_driver("feed-held-now-quiescent");
        let outcome = maybe_inject_feed_wake(
            &quiescent_driver,
            Some(feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &binding,
        )
        .await;
        assert_eq!(
            outcome,
            FeedWakeOutcome::Injected,
            "the held completion must be consumed once the hold clears"
        );
        assert_eq!(observed_seq, feed.watermark());
        assert_eq!(last_injected_seq, feed.watermark());
        let mut guard = quiescent_driver.lock().await;
        let crate::meerkat_machine::DriverEntry::Ephemeral(ephemeral) = &mut *guard else {
            panic!("test uses an ephemeral driver");
        };
        let (_input_id, input) = ephemeral
            .peek_next_queued_input_for_test()
            .expect("held completion must inject a continuation once the hold clears");
        match input {
            Input::Continuation(continuation) => {
                assert_eq!(continuation.reason, "detached_background_op_completed");
            }
            other => panic!("expected continuation injection, got {other:?}"),
        }
    }

    #[derive(Debug)]
    struct RolledOverCompletionFeed {
        watermark: meerkat_core::completion_feed::CompletionSeq,
        dropped_through: meerkat_core::completion_feed::CompletionSeq,
    }

    impl meerkat_core::completion_feed::CompletionFeed for RolledOverCompletionFeed {
        fn watermark(&self) -> meerkat_core::completion_feed::CompletionSeq {
            self.watermark
        }

        fn list_since(
            &self,
            _after_seq: meerkat_core::completion_feed::CompletionSeq,
        ) -> meerkat_core::completion_feed::CompletionBatch {
            meerkat_core::completion_feed::CompletionBatch {
                entries: Vec::new(),
                watermark: self.watermark,
                dropped_through: self.dropped_through,
            }
        }

        fn wait_for_advance(
            &self,
            _after_seq: meerkat_core::completion_feed::CompletionSeq,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = meerkat_core::completion_feed::CompletionSeq>
                    + Send
                    + '_,
            >,
        > {
            Box::pin(std::future::ready(self.watermark))
        }
    }

    /// A held wake that rolls out of the bounded feed must fail closed at the
    /// exact cursor gap. Before the gap witness existed, the empty retained
    /// suffix was classified as "no wake", the observed cursor advanced, and
    /// the machine-authorized wake disappeared permanently.
    #[tokio::test]
    async fn held_feed_wake_rollover_refuses_cursor_advance() {
        let driver = make_shared_ephemeral_driver("held-wake-rollover");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("held-wake-rollover");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();

        let original_feed = registry.completion_feed_handle();
        let mut observed_seq = 0;
        let mut last_injected_seq = 0;
        {
            let mut guard = driver.lock().await;
            guard
                .as_driver_mut()
                .accept_input(make_prompt("hold quiescence"))
                .await
                .expect("test input should make the driver non-quiescent");
        }
        let held = maybe_inject_feed_wake(
            &driver,
            Some(original_feed.as_ref()),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;
        assert!(matches!(held, FeedWakeOutcome::NoopHeld(_)));

        let rolled = RolledOverCompletionFeed {
            watermark: 2,
            dropped_through: 1,
        };
        let outcome = maybe_inject_feed_wake(
            &driver,
            Some(&rolled),
            &mut observed_seq,
            &mut last_injected_seq,
            None,
            Some(&registry),
            &RuntimeLoopAuthorityBinding::detached_for_test(),
        )
        .await;

        assert_eq!(
            outcome,
            FeedWakeOutcome::FeedGap(meerkat_core::completion_feed::CompletionFeedGap {
                requested_after_seq: 0,
                dropped_through: 1,
                watermark: 2,
            })
        );
        assert_eq!(observed_seq, 0);
        assert_eq!(last_injected_seq, 0);
    }

    fn assert_serving_runtime_thread(spawner: RuntimeLoopTaskSpawner) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        drop(spawner.spawn(async move {
            let name = std::thread::current()
                .name()
                .unwrap_or("<unnamed>")
                .to_string();
            tx.send(name).expect("test receiver should remain live");
        }));
        let thread_name = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("process-owned serving task should run");
        assert!(
            thread_name.starts_with("meerkat-runtime-serving"),
            "runtime loop task ran on unexpected thread {thread_name}"
        );
        assert_ne!(thread_name, "meerkat-machine-cleanup");
    }

    #[test]
    fn runtime_loop_spawner_acquired_outside_tokio_is_process_owned() {
        let spawner = std::thread::spawn(RuntimeLoopTaskSpawner::acquire_process_owned)
            .join()
            .expect("acquisition thread should not panic")
            .expect("serving runtime should initialize");
        assert_serving_runtime_thread(spawner);
    }

    #[test]
    fn runtime_loop_spawner_survives_short_lived_construction_runtime() {
        let spawner = std::thread::spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("short-lived construction runtime should build");
            runtime.block_on(async {
                RuntimeLoopTaskSpawner::acquire_process_owned()
                    .expect("serving runtime should initialize")
            })
        })
        .join()
        .expect("construction thread should not panic");

        // The construction runtime and its handle have been dropped here.
        assert_serving_runtime_thread(spawner);
    }

    /// More commits than the serving runtime has workers wait for their
    /// durable writes at once, through a store whose commits do not answer
    /// until the row lets them: a slow store. A wait that keeps its worker
    /// stops the runtime at the second commit: the other sessions' commits
    /// never start, no timer fires and no session's loop runs again until
    /// the store answers. Here every commit's write must reach the store
    /// while the others wait, a timer of the runtime must fire meanwhile,
    /// and every commit must end once the store answers.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_serving_runtime_runs_on_while_more_commits_than_it_has_workers_wait_for_a_slow_store() {
        use crate::ops_lifecycle::{OpsLifecyclePersistenceRequest, RuntimeOpsLifecycleRegistry};
        use crate::store::RuntimeStore;
        use crate::store::spi::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};
        use meerkat_core::ops_lifecycle::OperationId;
        use std::sync::atomic::Ordering;

        const BOUND: Duration = Duration::from_secs(5);
        const SESSIONS: u64 = 6;

        /// A session's registry with one running operation and, as
        /// production runs it, a persistence worker on a thread and a
        /// runtime of its own that writes every snapshot through `store`.
        fn session(
            store: &Arc<SpiRuntimeStore>,
            name: String,
        ) -> (Arc<RuntimeOpsLifecycleRegistry>, OperationId) {
            let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());
            let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
            let (tx, mut rx) =
                tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
            registry.set_persistence_channel(
                tx,
                meerkat_core::RuntimeEpochId::new(),
                Arc::new(meerkat_core::EpochCursorState::new()),
            );
            std::thread::spawn({
                let store = Arc::clone(store);
                move || {
                    let worker = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("worker runtime");
                    worker.block_on(async move {
                        while let Some(request) = rx.recv().await {
                            let result = RuntimeStore::persist_ops_lifecycle(
                                store.as_ref(),
                                &runtime_id,
                                request.snapshot(),
                            )
                            .await
                            .map_err(|error| {
                                meerkat_core::ops_lifecycle::OpsLifecycleError::Internal(
                                    error.to_string(),
                                )
                            });
                            request.complete(result);
                        }
                    });
                }
            });
            let spec = OperationSpec {
                id: OperationId::new(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: SessionId::new(),
                display_name: name,
                source_label: "test".into(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            };
            let op_id = spec.id.clone();
            registry
                .register_operation(spec)
                .expect("the operation registers");
            registry
                .provisioning_succeeded(&op_id)
                .expect("the operation starts");
            (registry, op_id)
        }

        let spawner = RuntimeLoopTaskSpawner::acquire_process_owned()
            .expect("serving runtime should initialize");
        let (setup_tx, setup_rx) = std::sync::mpsc::channel();
        drop(spawner.spawn(async move {
            let host = Arc::new(crate::store::spi::test_host::TestHost::new());
            let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
                .await
                .expect("realm opens");
            let store = Arc::new(
                SpiRuntimeStore::open(Arc::clone(&realm))
                    .await
                    .expect("store opens"),
            );
            let sessions: Vec<_> = (0..SESSIONS)
                .map(|index| session(&store, format!("session-{index}")))
                .collect();
            // From here on the store answers no commit until the row lets it.
            let slow = Arc::new(tokio::sync::Notify::new());
            *host
                .commit_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&slow));
            let _ = setup_tx.send((host, slow, sessions));
        }));
        let (host, slow, sessions) = setup_rx
            .recv_timeout(BOUND)
            .expect("the serving runtime sets the row up");
        let written_before = host.commits_started.load(Ordering::Acquire);

        // The commits: each ends its session's operation, which waits for
        // the store's answer to its snapshot.
        let (ended_tx, ended_rx) = std::sync::mpsc::channel();
        for (registry, op_id) in sessions {
            let ended_tx = ended_tx.clone();
            drop(spawner.spawn(async move {
                let ended = registry.complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                );
                let _ = ended_tx.send(ended);
            }));
        }

        // Every commit's write reaches the store and waits there.
        let deadline = std::time::Instant::now() + BOUND;
        let waiting = loop {
            let waiting = host.commits_started.load(Ordering::Acquire) - written_before;
            if waiting >= SESSIONS || std::time::Instant::now() >= deadline {
                break waiting;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        // A timer of the serving runtime fires while they wait.
        let (ticked_tx, ticked_rx) = std::sync::mpsc::channel();
        drop(spawner.spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let _ = ticked_tx.send(());
        }));
        let ticked = ticked_rx.recv_timeout(BOUND).is_ok();

        // The store answers, before anything is asserted, so that a failed
        // row leaves no commit waiting: every commit ends.
        *host
            .commit_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        slow.notify_waiters();
        let mut ended = Vec::new();
        let deadline = std::time::Instant::now() + BOUND;
        while (ended.len() as u64) < SESSIONS && std::time::Instant::now() < deadline {
            // A commit that reached the store's wait after the line above
            // takes this one.
            slow.notify_one();
            if let Ok(end) = ended_rx.recv_timeout(Duration::from_millis(20)) {
                ended.push(end);
            }
        }

        assert_eq!(
            (waiting, ticked),
            (SESSIONS, true),
            "while {SESSIONS} commits wait for a store that does not answer, every commit's write must have reached the store and the serving runtime must still fire a timer"
        );
        assert_eq!(
            ended.len() as u64,
            SESSIONS,
            "every commit ends once the store answers"
        );
        for end in ended {
            end.expect("the end is durable");
        }
    }

    /// The serving runtime has two workers, and every session's runtime loop
    /// and its commits run on it. Two sessions' commits wait for their
    /// durable writes at once, one on each worker. The store is the host
    /// store adapter: its snapshot write takes its runtime's scope, and both
    /// scopes are held by a store call in flight whose task belongs to the
    /// serving runtime. The store answers that call while both commits wait.
    /// With both workers held by the waits nothing runs the call's task, the
    /// scopes are never let go, the persistence workers never answer, and no
    /// session's loop runs again.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn durable_writes_waited_for_on_both_serving_workers_leave_the_runtime_a_worker() {
        use crate::ops_lifecycle::{OpsLifecyclePersistenceRequest, RuntimeOpsLifecycleRegistry};
        use crate::store::RuntimeStore;
        use crate::store::spi::{
            RUNTIME_FAMILY, ScopeId, SpiRealm, SpiRealmConfig, SpiRuntimeStore,
        };
        use meerkat_core::ops_lifecycle::OperationId;

        const BOUND: Duration = Duration::from_secs(5);
        let spawner = RuntimeLoopTaskSpawner::acquire_process_owned()
            .expect("serving runtime should initialize");

        let (setup_tx, setup_rx) = std::sync::mpsc::channel();
        let (answered_tx, answered_rx) = tokio::sync::oneshot::channel::<()>();
        drop(spawner.spawn(async move {
            let host = Arc::new(crate::store::spi::test_host::TestHost::new());
            let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
                .await
                .expect("realm opens");
            let store = Arc::new(
                SpiRuntimeStore::open(Arc::clone(&realm))
                    .await
                    .expect("store opens"),
            );
            // Two sessions' registries, each with a running operation and
            // its persistence worker as production runs it: a thread and a
            // runtime of its own, writing every snapshot through the store.
            let mut sessions = Vec::new();
            let mut scopes = Vec::new();
            for name in ["first", "second"] {
                let runtime_id =
                    crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());
                scopes.push(ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone()));
                let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
                let (tx, mut rx) =
                    tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
                registry.set_persistence_channel(
                    tx,
                    meerkat_core::RuntimeEpochId::new(),
                    Arc::new(meerkat_core::EpochCursorState::new()),
                );
                std::thread::spawn({
                    let store = Arc::clone(&store);
                    move || {
                        let worker = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .expect("worker runtime");
                        worker.block_on(async move {
                            while let Some(request) = rx.recv().await {
                                let result = RuntimeStore::persist_ops_lifecycle(
                                    store.as_ref(),
                                    &runtime_id,
                                    request.snapshot(),
                                )
                                .await
                                .map_err(|error| {
                                    meerkat_core::ops_lifecycle::OpsLifecycleError::Internal(
                                        error.to_string(),
                                    )
                                });
                                request.complete(result);
                            }
                        });
                    }
                });
                let spec = OperationSpec {
                    id: OperationId::new(),
                    kind: OperationKind::BackgroundToolOp,
                    owner_session_id: SessionId::new(),
                    display_name: name.into(),
                    source_label: "test".into(),
                    operation_source: None,
                    child_session_id: None,
                    expect_peer_channel: false,
                };
                let op_id = spec.id.clone();
                registry
                    .register_operation(spec)
                    .expect("the operation registers");
                registry
                    .provisioning_succeeded(&op_id)
                    .expect("the operation starts");
                sessions.push((registry, op_id));
            }
            // A store call of both runtimes in flight on this task of the
            // serving runtime: it holds their scopes until its store answers.
            let in_flight = realm.lock_scopes(&scopes).await;
            let _ = setup_tx.send(sessions);
            let _ = answered_rx.await;
            drop(in_flight);
        }));
        let sessions = setup_rx
            .recv_timeout(BOUND)
            .expect("the serving runtime sets the row up");

        let (ended_tx, ended_rx) = std::sync::mpsc::channel();
        for (registry, op_id) in sessions {
            let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
            let ended_tx = ended_tx.clone();
            drop(spawner.spawn(async move {
                // Told from the poll that then waits: from here on this
                // task has the worker that polls it.
                let _ = waiting_tx.send(());
                let ended = registry.complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                );
                let _ = ended_tx.send(ended);
            }));
            waiting_rx
                .recv_timeout(BOUND)
                .expect("a serving worker takes the commit");
        }

        // The store answers the call in flight: its task is woken.
        let _ = answered_tx.send(());
        for _ in 0..2 {
            ended_rx
                .recv_timeout(BOUND)
                .expect(
                    "a commit that waits for its durable write must leave the serving runtime a worker for the task the store waits for",
                )
                .expect("the end is durable");
        }
    }

    /// The serving runtime marks its threads: a task of it that waits for a
    /// durable write hands its worker back (`crate::worker_wait`).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_serving_runtime_marks_its_threads() {
        let spawner = RuntimeLoopTaskSpawner::acquire_process_owned()
            .expect("serving runtime should initialize");
        let (tx, on_serving) = std::sync::mpsc::channel();
        drop(spawner.spawn(async move {
            let _ = tx.send(crate::worker_wait::on_own_runtime_thread());
        }));
        assert_eq!(on_serving.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    /// The thread stack of the two process-owned runtimes (machine cleanup
    /// and runtime-loop serving), probed in child processes: a stack
    /// overflow aborts the whole process, so it is observed from outside.
    #[cfg(not(target_arch = "wasm32"))]
    mod process_runtime_stack {
        use crate::host_stack::HOST_WORKER_STACK_ENV;
        use crate::runtime_loop::RuntimeLoopTaskSpawner;
        use std::time::Duration;

        /// Arms [`process_owned_runtime_stack_probe_child`] and names the
        /// runtime it probes, `cleanup` or `serving`. Without it the fixture
        /// does nothing, so a run of ignored tests stays harmless.
        const STACK_PROBE_RUNTIME_ENV: &str = "MEERKAT_TEST_PROCESS_RUNTIME_STACK_PROBE";

        /// The size in bytes of the frame the child probes:
        /// [`STACK_PROBE_FRAME_BYTES`] or [`STACK_PROBE_RAISED_FRAME_BYTES`].
        const STACK_PROBE_FRAME_ENV: &str = "MEERKAT_TEST_PROCESS_RUNTIME_STACK_PROBE_FRAME";

        /// The default case's frame: more than the 8 MiB host worker budget,
        /// less than the 16 MiB these runtimes take when neither knob is set.
        const STACK_PROBE_FRAME_BYTES: usize = 12 * 1024 * 1024;

        /// The raised cases' frame: more than the 16 MiB default, less than
        /// the 32 MiB the raised cases give.
        const STACK_PROBE_RAISED_FRAME_BYTES: usize = 24 * 1024 * 1024;

        /// The stack the raised cases ask for, in bytes: 32 MiB.
        const STACK_PROBE_RAISED_BYTES: &str = "33554432";

        /// Reserve and touch a `BYTES` frame on the calling thread's stack;
        /// `black_box` keeps the array in any build profile.
        #[inline(never)]
        #[allow(clippy::large_stack_arrays)]
        fn touch_stack_probe_frame<const BYTES: usize>() -> u8 {
            let mut frame = [0_u8; BYTES];
            std::hint::black_box(&mut frame);
            frame[BYTES - 1]
        }

        /// The child process of the tests below: runs a frame of the size
        /// [`STACK_PROBE_FRAME_ENV`] names on one process-owned runtime and
        /// checks that it ran there.
        #[test]
        #[ignore = "child-process fixture of the process-owned runtime stack tests"]
        fn process_owned_runtime_stack_probe_child() {
            let Some(runtime) = std::env::var_os(STACK_PROBE_RUNTIME_ENV) else {
                return;
            };
            let frame_bytes = std::env::var(STACK_PROBE_FRAME_ENV)
                .ok()
                .and_then(|bytes| bytes.parse::<usize>().ok());
            let touch_frame: fn() -> u8 = match frame_bytes {
                Some(STACK_PROBE_FRAME_BYTES) => touch_stack_probe_frame::<STACK_PROBE_FRAME_BYTES>,
                Some(STACK_PROBE_RAISED_FRAME_BYTES) => {
                    touch_stack_probe_frame::<STACK_PROBE_RAISED_FRAME_BYTES>
                }
                other => panic!("unknown probe frame size {other:?}"),
            };
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let probe = async move {
                let touched = touch_frame();
                let thread = std::thread::current()
                    .name()
                    .unwrap_or("<unnamed>")
                    .to_string();
                let _ = tx.send((thread, touched));
            };
            let expected = match runtime.to_str() {
                Some("cleanup") => {
                    crate::meerkat_machine::RuntimeCleanupTaskSpawner::acquire()
                        .expect("machine cleanup runtime should start")
                        .spawn_detached(probe);
                    "meerkat-machine-cleanup"
                }
                Some("serving") => {
                    drop(
                        RuntimeLoopTaskSpawner::acquire_process_owned()
                            .expect("serving runtime should start")
                            .spawn(probe),
                    );
                    "meerkat-runtime-serving"
                }
                other => panic!("unknown process-owned runtime {other:?}"),
            };
            let (thread, touched) = rx
                .recv_timeout(Duration::from_secs(30))
                .expect("the probe task should report");
            assert_eq!(thread, expected);
            assert_eq!(touched, 0);
        }

        /// The child's test name without the crate name, as libtest's
        /// `--exact` matches it.
        fn stack_probe_child_test_name() -> String {
            let module = module_path!();
            let module = module.split_once("::").map_or(module, |(_, rest)| rest);
            format!("{module}::process_owned_runtime_stack_probe_child")
        }

        /// Run [`process_owned_runtime_stack_probe_child`] for `runtime`,
        /// with a `frame_bytes` frame, in a child process whose only stack
        /// settings are `stack_override` (`RKAT_WORKER_STACK_BYTES`) and
        /// `min_stack` (`RUST_MIN_STACK`).
        #[allow(clippy::disallowed_methods)] // the test binary's own child process
        fn run_stack_probe_child(
            runtime: &str,
            frame_bytes: usize,
            stack_override: Option<&str>,
            min_stack: Option<&str>,
        ) -> (std::process::ExitStatus, String) {
            let child_test = stack_probe_child_test_name();
            let mut command =
                std::process::Command::new(std::env::current_exe().expect("test binary"));
            command
                .args([
                    "--exact",
                    child_test.as_str(),
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(STACK_PROBE_RUNTIME_ENV, runtime)
                .env(STACK_PROBE_FRAME_ENV, frame_bytes.to_string())
                .env_remove(HOST_WORKER_STACK_ENV)
                .env_remove("RUST_MIN_STACK")
                .stdin(std::process::Stdio::null());
            if let Some(bytes) = stack_override {
                command.env(HOST_WORKER_STACK_ENV, bytes);
            }
            if let Some(bytes) = min_stack {
                command.env("RUST_MIN_STACK", bytes);
            }
            let output = command.output().expect("start the probe child");
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            (output.status, text)
        }

        /// Whether `output` reports a stack overflow on a thread named
        /// `thread` (std prints the thread's id between the two).
        fn reports_stack_overflow(output: &str, thread: &str) -> bool {
            let prefix = format!("thread '{thread}'");
            output
                .lines()
                .any(|line| line.starts_with(&prefix) && line.ends_with("has overflowed its stack"))
        }

        /// The last lines of a child's output, for a failure message.
        fn output_tail(output: &str) -> String {
            let lines = output.lines().collect::<Vec<_>>();
            lines[lines.len().saturating_sub(40)..].join("\n")
        }

        /// With neither stack knob set, the two process-owned runtimes fit a
        /// frame deeper than the 8 MiB host worker budget: their default is
        /// 16 MiB. The machine cleanup runtime used to poll the turns of
        /// runtime-backed mob members, with the tools an embedding host
        /// gives them and whatever those spawn. With the 8 MiB budget as its
        /// default, an embedding host whose workers run 16 MiB ran that
        /// member work on half that stack, and aborted with a stack overflow
        /// on `meerkat-machine-cleanup` once the work needed more than 8 MiB.
        /// Those turns now run on the host's runtime; the default keeps the
        /// margin for the work these runtimes still run.
        #[test]
        fn process_owned_runtimes_default_to_more_stack_than_the_host_worker_budget() {
            let mut refused = Vec::new();
            for (runtime, thread) in [
                ("cleanup", "meerkat-machine-cleanup"),
                ("serving", "meerkat-runtime-serving"),
            ] {
                let (status, output) =
                    run_stack_probe_child(runtime, STACK_PROBE_FRAME_BYTES, None, None);
                let passed = status.success() && output.contains("test result: ok. 1 passed");
                if !passed {
                    let overflowed = reports_stack_overflow(&output, thread);
                    refused.push(format!(
                        "{thread} must fit a {STACK_PROBE_FRAME_BYTES}-byte frame with neither \
                         {HOST_WORKER_STACK_ENV} nor RUST_MIN_STACK set; the child exited with \
                         {status} (stack overflow on {thread}: {overflowed})\n{}",
                        output_tail(&output)
                    ));
                }
            }
            assert!(refused.is_empty(), "{}", refused.join("\n\n"));
        }

        /// The two process-owned runtimes size their threads from the host
        /// stack knobs: `RKAT_WORKER_STACK_BYTES` exactly, otherwise their
        /// 16 MiB default raised to `RUST_MIN_STACK`. A probe that needs a
        /// 24 MiB frame fits 32 MiB from either variable, and overflows the
        /// default: the control, without which the raised cases prove
        /// nothing. When these threads had an explicit size that neither
        /// variable reached, an embedding whose mob member work needed more,
        /// while the cleanup runtime still ran it, aborted on
        /// `meerkat-machine-cleanup` however it set `RUST_MIN_STACK`.
        #[test]
        fn process_owned_runtimes_size_their_threads_from_the_host_stack_knobs() {
            for (runtime, thread) in [
                ("cleanup", "meerkat-machine-cleanup"),
                ("serving", "meerkat-runtime-serving"),
            ] {
                for (variable, stack_override, min_stack) in [
                    ("RUST_MIN_STACK", None, Some(STACK_PROBE_RAISED_BYTES)),
                    (HOST_WORKER_STACK_ENV, Some(STACK_PROBE_RAISED_BYTES), None),
                ] {
                    let (status, output) = run_stack_probe_child(
                        runtime,
                        STACK_PROBE_RAISED_FRAME_BYTES,
                        stack_override,
                        min_stack,
                    );
                    assert!(
                        status.success() && output.contains("test result: ok. 1 passed"),
                        "{thread} must fit a {STACK_PROBE_RAISED_FRAME_BYTES}-byte frame with \
                         {variable}={STACK_PROBE_RAISED_BYTES}; the child exited with {status}\n{}",
                        output_tail(&output)
                    );
                }
                let (status, output) =
                    run_stack_probe_child(runtime, STACK_PROBE_RAISED_FRAME_BYTES, None, None);
                assert!(
                    !status.success() && reports_stack_overflow(&output, thread),
                    "the default stack must not fit the {STACK_PROBE_RAISED_FRAME_BYTES}-byte \
                     probe on {thread}, or the raised cases prove nothing; the child exited \
                     with {status}\n{}",
                    output_tail(&output)
                );
            }
        }
    }

    #[test]
    fn feed_wake_hold_backoff_doubles_caps_and_resets_per_episode() {
        let session_id = SessionId::new();
        let mut hold_state: Option<FeedWakeHoldState> = None;

        note_feed_wake_hold(
            &mut hold_state,
            &session_id,
            FeedWakeHold {
                reason: FeedWakeHoldReason::NonQuiescent,
                held_watermark: 3,
            },
        );
        {
            let state = hold_state.as_ref().unwrap();
            assert_eq!(state.repoll_delay, FEED_HOLD_REPOLL_BASE);
            assert_eq!(state.held_watermark, 3);
        }

        // Same reason: the ladder doubles and the held watermark tracks the
        // newest held batch.
        note_feed_wake_hold(
            &mut hold_state,
            &session_id,
            FeedWakeHold {
                reason: FeedWakeHoldReason::NonQuiescent,
                held_watermark: 5,
            },
        );
        {
            let state = hold_state.as_ref().unwrap();
            assert_eq!(state.repoll_delay, FEED_HOLD_REPOLL_BASE * 2);
            assert_eq!(state.held_watermark, 5);
        }

        // The ladder is capped at 1s.
        for _ in 0..10 {
            note_feed_wake_hold(
                &mut hold_state,
                &session_id,
                FeedWakeHold {
                    reason: FeedWakeHoldReason::NonQuiescent,
                    held_watermark: 5,
                },
            );
        }
        assert_eq!(
            hold_state.as_ref().unwrap().repoll_delay,
            FEED_HOLD_REPOLL_CAP
        );

        // A different hold reason is a new episode: the ladder resets (and
        // the transition warns again).
        note_feed_wake_hold(
            &mut hold_state,
            &session_id,
            FeedWakeHold {
                reason: FeedWakeHoldReason::InjectionFailed,
                held_watermark: 5,
            },
        );
        let state = hold_state.as_ref().unwrap();
        assert_eq!(state.reason, FeedWakeHoldReason::InjectionFailed);
        assert_eq!(state.repoll_delay, FEED_HOLD_REPOLL_BASE);
    }

    /// Counts `list_since` calls so the bounded-wakeup regression below can
    /// observe how often the runtime loop re-polls a held completion.
    #[derive(Debug)]
    struct CountingCompletionFeed {
        inner: Arc<dyn meerkat_core::completion_feed::CompletionFeed>,
        list_since_calls: Arc<AtomicUsize>,
    }

    impl meerkat_core::completion_feed::CompletionFeed for CountingCompletionFeed {
        fn watermark(&self) -> meerkat_core::completion_feed::CompletionSeq {
            self.inner.watermark()
        }

        fn list_since(
            &self,
            after_seq: meerkat_core::completion_feed::CompletionSeq,
        ) -> meerkat_core::completion_feed::CompletionBatch {
            self.list_since_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.list_since(after_seq)
        }

        fn wait_for_advance(
            &self,
            after_seq: meerkat_core::completion_feed::CompletionSeq,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = meerkat_core::completion_feed::CompletionSeq>
                    + Send
                    + '_,
            >,
        > {
            self.inner.wait_for_advance(after_seq)
        }
    }

    /// Idle-CPU regression for the 2026-07 field incident: a wake-worthy
    /// completion held behind a non-quiescent session re-armed the idle wake
    /// instantly at the unchanged observed cursor, hot-spinning the loop at
    /// ~100% CPU with zero log output ("meerkat-machine-cleanup" thread,
    /// 1001/1001 spindump samples in one blocking-pool task harness). A held
    /// wake must re-poll on a bounded backoff ladder instead: over a 500ms
    /// paused-time window the loop performs a handful of feed polls — not
    /// thousands — while the held completion stays visible and the observed
    /// cursor stays put.
    #[tokio::test(start_paused = true)]
    async fn runtime_loop_held_feed_wake_repolls_bounded_instead_of_hot_spinning() {
        let driver = make_shared_ephemeral_driver("held-wake-bounded");
        {
            let mut guard = driver.lock().await;
            assert!(
                guard
                    .as_driver_mut()
                    .accept_input(make_prompt("hold quiescence"))
                    .await
                    .is_ok(),
                "staged input should be accepted"
            );
            assert!(
                !guard.is_quiescent_for_detached_wake(),
                "a staged non-terminal input must block quiescence"
            );
        }

        let registry = Arc::new(crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
        let spec = background_spec("held-wake-bounded");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(&op_id, op_result(&op_id, "done"))
            .unwrap();
        let inner_feed = registry.completion_feed_handle();
        let feed_watermark = inner_feed.watermark();
        let polls = Arc::new(AtomicUsize::new(0));
        let counting_feed: Arc<dyn meerkat_core::completion_feed::CompletionFeed> =
            Arc::new(CountingCompletionFeed {
                inner: Arc::clone(&inner_feed),
                list_since_calls: Arc::clone(&polls),
            });

        let stop_calls = Arc::new(AtomicUsize::new(0));
        let apply_calls = Arc::new(AtomicUsize::new(0));
        let executor = crate::control_plane::test_support::StopFailingExecutor::new(
            Arc::clone(&stop_calls),
            Arc::clone(&apply_calls),
        );
        let (wake_tx, wake_rx) = tokio::sync::mpsc::channel(1);
        let (effect_tx, effect_rx) = tokio::sync::mpsc::channel(1);
        let handle = spawn_runtime_loop_with_completions(
            RuntimeLoopTaskSpawner::ambient_for_test(),
            driver,
            Box::new(executor),
            wake_rx,
            effect_rx,
            None,
            Some(counting_feed),
            Some(
                Arc::clone(&registry) as Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>
            ),
            None,
            std::sync::Weak::<crate::meerkat_machine::MeerkatMachine>::new(),
            SessionId::new(),
            false,
            None,
        );

        // Paused-time window: the bounded ladder polls at 0, 25, 75, 175 and
        // 375ms. The pre-fix spin re-polled without ever sleeping.
        tokio::time::sleep(Duration::from_millis(500)).await;

        let observed_polls = polls.load(Ordering::SeqCst);
        assert!(
            observed_polls >= 2,
            "the held completion must be re-polled (got {observed_polls} feed polls)"
        );
        assert!(
            observed_polls <= 12,
            "a held wake-worthy completion must re-poll on a bounded ladder, not \
             hot-spin: got {observed_polls} feed polls in a 500ms window"
        );
        assert_eq!(
            apply_calls.load(Ordering::SeqCst),
            0,
            "no continuation may be injected while the session is non-quiescent"
        );

        // Fail-closed invariant: the held completion is still visible and the
        // observed cursor has not advanced past it.
        assert!(
            !inner_feed.list_since(0).entries.is_empty(),
            "held completion must remain visible in the feed"
        );
        let observed_cursor = registry
            .completion_cursor(
                meerkat_core::ops_lifecycle::CompletionCursorConsumer::RuntimeObserved,
            )
            .unwrap()
            .unwrap_or(0);
        assert!(
            observed_cursor < feed_watermark,
            "observed cursor must not advance past a held completion"
        );

        drop((wake_tx, effect_tx));
        tokio::time::timeout(Duration::from_secs(1), handle.loop_handle)
            .await
            .expect("runtime loop must exit after channel closure")
            .expect("runtime loop task should not panic");
    }

    /// Regression for #182: a detached wake whose continuation injection fails
    /// must leave the observed cursor UNCHANGED so the completion is
    /// re-presented on the next wake. A successful injection advances both
    /// cursors. The old code advanced the observed cursor unconditionally,
    /// laundering a failed injection into a watermark advance that hid the
    /// completion from retry.
    #[test]
    fn detached_wake_cursor_plan_leaves_completion_visible_on_injection_failure() {
        // Failed injection: leave both cursors untouched (completion stays
        // visible for retry).
        let failed = DetachedWakeCursorPlan::from_injection(false);
        assert_eq!(failed, DetachedWakeCursorPlan::LeaveVisibleForRetry);
        assert!(
            !failed.advances_observed_cursor(),
            "a failed injection must NOT advance the observed cursor"
        );

        // Successful injection: advance both injected and observed cursors.
        let succeeded = DetachedWakeCursorPlan::from_injection(true);
        assert_eq!(
            succeeded,
            DetachedWakeCursorPlan::AdvanceInjectedAndObserved
        );
        assert!(
            succeeded.advances_observed_cursor(),
            "a successful injection must advance the observed cursor"
        );
    }

    // --- execution_kind stamping tests ---

    #[test]
    fn primitive_from_prompt_has_content_turn() {
        let input = make_prompt("hello");
        let id = input.id().clone();
        let primitive =
            input_to_primitive(&input, id).expect("single input metadata cannot conflict");
        let meta = primitive
            .turn_metadata()
            .expect("should have turn_metadata");
        assert_eq!(
            meta.execution_kind,
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn)
        );
    }

    /// Delivery-order invariant: injected-context appends land in the staged
    /// primitive immediately BEFORE the turn's user append, in order.

    #[test]
    fn durable_notice_origins_survive_mixed_input_flattening() {
        use meerkat_core::lifecycle::run_primitive::{
            ConversationAppend, ConversationAppendRole as Role, CoreRenderable, RuntimeAppendSource,
        };
        let first = make_prompt("first");
        let second = make_prompt("second");
        let first_id = first.id().clone();
        let second_id = second.id().clone();
        let foreign = InputId::new();
        let append = |role| ConversationAppend {
            role,
            content: CoreRenderable::text("identical"),
            identity: None,
            runtime_source: Some(RuntimeAppendSource {
                input_id: foreign.clone(),
                append_ordinal: 99,
            }),
        };
        let projections = [
            crate::ingress_types::RuntimeInputProjection {
                injected_context_appends: vec![append(Role::InjectedContext)],
                append: Some(append(Role::User)),
                additional_appends: vec![append(Role::SystemNotice), append(Role::SystemNotice)],
            },
            crate::ingress_types::RuntimeInputProjection {
                injected_context_appends: Vec::new(),
                append: Some(append(Role::SystemNotice)),
                additional_appends: Vec::new(),
            },
        ];
        let inputs = vec![(first_id.clone(), first), (second_id.clone(), second)];
        let semantics = fallback_batch_semantics(&inputs);
        let primitive = try_projected_inputs_to_primitive_with_boundary(
            &inputs,
            &projections,
            RunApplyBoundary::RunStart,
            &semantics,
        )
        .unwrap();
        let RunPrimitive::StagedInput(staged) = primitive else {
            panic!("staged input");
        };
        assert_eq!(
            staged
                .appends
                .iter()
                .map(|row| row.role)
                .collect::<Vec<_>>(),
            vec![
                Role::InjectedContext,
                Role::User,
                Role::SystemNotice,
                Role::SystemNotice,
                Role::SystemNotice
            ]
        );
        assert_eq!(
            staged.contributing_input_ids,
            vec![first_id.clone(), second_id.clone()]
        );
        assert!(
            staged.appends[..2]
                .iter()
                .all(|row| row.runtime_source.is_none()),
            "non-notice rows cannot retain foreign notice provenance"
        );
        let expected = [(first_id.clone(), 2), (first_id, 3), (second_id, 0)];
        for (row, (input_id, append_ordinal)) in staged.appends[2..].iter().zip(expected) {
            assert_eq!(
                row.runtime_source,
                Some(RuntimeAppendSource {
                    input_id,
                    append_ordinal
                })
            );
            assert_eq!(row.content.render_text(), "identical");
        }
    }

    #[test]
    fn primitive_places_injected_context_appends_before_user_append() {
        let mut input = make_prompt("the prompt");
        let Input::Prompt(prompt) = &mut input else {
            panic!("make_prompt must build a prompt input");
        };
        prompt.injected_context = vec![
            meerkat_core::types::ContentInput::Text("ambient alpha".to_string()),
            meerkat_core::types::ContentInput::Text("ambient beta".to_string()),
        ];

        let primitive = input_to_primitive(&input, input.id().clone())
            .expect("single prompt input metadata cannot conflict");
        let RunPrimitive::StagedInput(staged) = &primitive else {
            panic!("expected staged input");
        };
        use meerkat_core::lifecycle::run_primitive::ConversationAppendRole as Role;
        let shapes = staged
            .appends
            .iter()
            .map(|append| (append.role, append.content.render_text()))
            .collect::<Vec<_>>();
        assert_eq!(
            shapes,
            vec![
                (Role::InjectedContext, "ambient alpha".to_string()),
                (Role::InjectedContext, "ambient beta".to_string()),
                (Role::User, "the prompt".to_string()),
            ],
        );
        // The extracted boundary prompt must not fold the injected context in
        // — it is delivered ALONGSIDE the user message, never inside it.
        assert_eq!(
            primitive.extract_content_input().text_content(),
            "the prompt"
        );
        // The promotion path's re-lowering projection recovers the entries in
        // delivery order.
        assert_eq!(
            primitive
                .injected_context_content_inputs()
                .iter()
                .map(meerkat_core::types::ContentInput::text_content)
                .collect::<Vec<_>>(),
            vec!["ambient alpha".to_string(), "ambient beta".to_string()],
        );
    }

    #[test]
    fn primitive_from_idle_peer_steer_normalizes_execution_handling_mode() {
        let mut input = make_peer_message("peer-steer", "urgent helper update");
        let Input::Peer(peer) = &mut input else {
            panic!("make_peer_message must build a peer input");
        };
        peer.handling_mode = Some(meerkat_core::types::HandlingMode::Steer);

        let primitive = input_to_primitive(&input, input.id().clone())
            .expect("single peer input metadata cannot conflict");
        let meta = primitive
            .turn_metadata()
            .expect("peer primitive should carry turn metadata");
        assert_eq!(
            meta.handling_mode,
            Some(meerkat_core::types::HandlingMode::Queue),
            "idle steer is already admitted into the steer lane; fresh turn execution must be queue-compatible"
        );
    }

    #[test]
    fn primitive_from_continuation_has_resume_pending() {
        let input = Input::Continuation(ContinuationInput::detached_background_op_completed());
        let id = input.id().clone();
        let primitive =
            input_to_primitive(&input, id).expect("single input metadata cannot conflict");
        let meta = primitive
            .turn_metadata()
            .expect("should have turn_metadata");
        assert_eq!(
            meta.execution_kind,
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending)
        );
    }

    #[test]
    fn admitted_input_primitive_uses_runtime_stamped_execution_kind() {
        let input = make_prompt("test prompt");
        let id = input.id().clone();
        let primitive = admitted_input_to_primitive(
            &input,
            id,
            crate::input::runtime_input_projection(&input),
            crate::ingress_types::RuntimeInputSemantics {
                boundary: RunApplyBoundary::RunStart,
                execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending,
                execution_handling_mode: None,
                peer_response_terminal_apply_intent: None,
                live_interrupt_required: false,
                live_boundary_delivery: None,
            },
        )
        .expect("single input metadata cannot conflict");
        let meta = primitive
            .turn_metadata()
            .expect("should have turn_metadata");
        assert_eq!(
            meta.execution_kind,
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending),
            "primitive construction must use the runtime-stamped execution kind, not the local input kind"
        );
    }

    #[test]
    fn primitive_from_peer_terminal_has_content_turn() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "p".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: "018f6f79-7a82-7c4e-a552-a3b86f9630f1".into(),
                status: ResponseTerminalStatus::Completed,
            }),
            content: "done".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let id = input.id().clone();
        let primitive =
            input_to_primitive(&input, id).expect("single input metadata cannot conflict");
        let meta = primitive
            .turn_metadata()
            .expect("should have turn_metadata");
        assert_eq!(
            meta.execution_kind,
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn)
        );
    }

    #[test]
    fn mixed_batch_execution_kind_conflict_is_rejected() {
        // Admission batches are already grouped by execution kind. A direct
        // helper batch that mixes kinds must fail instead of inventing a local
        // ContentTurn default.
        let peer = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "p".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::Message),
            content: "msg".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let continuation =
            Input::Continuation(ContinuationInput::detached_background_op_completed());
        let inputs = vec![
            (peer.id().clone(), peer),
            (continuation.id().clone(), continuation),
        ];
        let err = inputs_to_primitive_with_boundary(&inputs, RunApplyBoundary::RunCheckpoint)
            .expect_err("mixed execution kinds should be rejected");

        assert_eq!(err.field, "execution_kind");
    }

    #[test]
    fn batch_metadata_conflict_surfaces_typed_error() {
        let mut first = make_prompt("first");
        if let Input::Prompt(prompt) = &mut first {
            prompt.turn_metadata = Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    model: Some(meerkat_core::lifecycle::run_primitive::ModelId::new(
                        "model-a",
                    )),
                    ..Default::default()
                },
            );
        }
        let mut second = make_prompt("second");
        if let Input::Prompt(prompt) = &mut second {
            prompt.turn_metadata = Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    model: Some(meerkat_core::lifecycle::run_primitive::ModelId::new(
                        "model-b",
                    )),
                    ..Default::default()
                },
            );
        }
        let inputs = vec![(first.id().clone(), first), (second.id().clone(), second)];
        let semantics = fallback_batch_semantics(&inputs);

        let err =
            try_inputs_to_primitive_with_boundary(&inputs, RunApplyBoundary::RunStart, &semantics)
                .expect_err("conflicting batch metadata should be rejected");

        assert_eq!(err.field, "model");
    }

    /// Drive the generated machine into the state the `Completed` arm of
    /// [`machine_terminal_completion_error`] actually sees in the field, using
    /// nothing but real generated inputs.
    ///
    /// Every step below is a transition the runtime already applies in
    /// production, in the order it applies them:
    ///
    /// 1. `Prepare` binds a first run.
    /// 2. `RecoverRuntimeCompletionResultCorrelation` restores a durable
    ///    machine-failure terminal - what a process restart does after an
    ///    earlier run failed. It sets `terminal_cause_kind` without touching
    ///    `turn_phase`, which is the only way a cause can outlive its run.
    /// 3. `Prepare` binds a second run. It clears `turn_terminal_run_id` and
    ///    leaves the terminal facts alone.
    /// 4. `RunCompleted` closes that run. Because `turn_phase` is still
    ///    non-terminal it sets `terminal_outcome = Completed` - and it does not
    ///    clear `terminal_cause_kind`, so the recovered cause is now sitting
    ///    next to a completed outcome.
    /// 5. `Commit` returns the shell to `Idle`. It carries no terminal
    ///    coherence guard, so the pair survives the run boundary.
    /// 6. `Prepare` binds a third run: the skipped-turn-start class, which
    ///    inherits both stale terminal facts.
    /// 7. `RunFailed` fails that third run with a runtime apply failure. It
    ///    preserves the stale outcome and the stale cause, and records this
    ///    run's own apply-failure cause.
    ///
    /// Nothing is hand-set: each fact is placed by the transition that owns it.
    fn stale_completed_terminal_driver(
        stale_cause: crate::meerkat_machine::dsl::TurnTerminalCauseKind,
        runtime_apply_failure: Option<crate::meerkat_machine::dsl::RuntimeApplyFailureCause>,
        failure_message: &str,
    ) -> crate::meerkat_machine::driver::DriverEntry {
        use crate::meerkat_machine::dsl;

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
            crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new()),
        );
        let recovered_run = RunId::new();
        driver
            .contract_begin_run_authority(recovered_run.clone())
            .expect("the first run must bind through generated authority");
        let driver = crate::meerkat_machine::driver::DriverEntry::Ephemeral(driver);

        crate::meerkat_machine::driver::machine_recover_runtime_completion_result_correlation(
            &driver,
            &recovered_run,
            crate::input_state::RuntimeCompletionTerminalRecovery::MachineFailure {
                outcome: meerkat_core::TurnTerminalOutcome::Failed,
                cause: meerkat_core::TurnTerminalCauseKind::from(stale_cause),
            },
        )
        .expect("a durable machine-failure terminal must be recoverable");

        let completed_run = RunId::new();
        let failed_run = RunId::new();
        // Read once and hold no lock across an apply: the authority mutex is
        // not reentrant, and taking it inside an argument expression would
        // still be held when the closure below locks it again.
        let session_id = {
            let authority = driver.shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            authority
                .state()
                .session_id
                .clone()
                .expect("the fixture registered a session")
        };
        let apply = |input: dsl::MeerkatMachineInput, context: &str| {
            let authority = driver.shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            dsl::MeerkatMachineMutator::apply(&mut *authority, input)
                .unwrap_or_else(|err| panic!("generated machine rejected {context}: {err:?}"));
        };

        // The recovery correlation is declared `per_phase`, so it restores the
        // terminal facts without leaving `Running`. The run boundary is what
        // returns the shell to `Idle`, exactly as the runtime loop does it.
        apply(
            dsl::MeerkatMachineInput::Commit {
                input_id: dsl::InputId::from_domain(&InputId::new()),
                run_id: dsl::RunId::from_domain(&recovered_run),
            },
            "Commit(recovered run)",
        );
        apply(
            dsl::MeerkatMachineInput::Prepare {
                session_id: session_id.clone(),
                run_id: dsl::RunId::from_domain(&completed_run),
            },
            "Prepare(completed run)",
        );
        apply(
            dsl::MeerkatMachineInput::RunCompleted {
                run_id: dsl::RunId::from_domain(&completed_run),
            },
            "RunCompleted(completed run)",
        );
        apply(
            dsl::MeerkatMachineInput::Commit {
                input_id: dsl::InputId::from_domain(&InputId::new()),
                run_id: dsl::RunId::from_domain(&completed_run),
            },
            "Commit(completed run)",
        );
        apply(
            dsl::MeerkatMachineInput::Prepare {
                session_id,
                run_id: dsl::RunId::from_domain(&failed_run),
            },
            "Prepare(skipped turn-start run)",
        );
        apply(
            dsl::MeerkatMachineInput::RunFailed {
                run_id: dsl::RunId::from_domain(&failed_run),
                runtime_apply_failure_cause: runtime_apply_failure,
                runtime_apply_failure_message: runtime_apply_failure
                    .map(|_| failure_message.to_string()),
                machine_terminal_failure_observed: false,
                terminal_failure_source: None,
                error: failure_message.to_string(),
            },
            "RunFailed(skipped turn-start run)",
        );

        driver
    }

    fn assert_stale_completed_terminal_state(
        driver: &crate::meerkat_machine::driver::DriverEntry,
        expected_stale_cause: Option<crate::meerkat_machine::dsl::TurnTerminalCauseKind>,
    ) {
        let authority = driver.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        assert_eq!(
            state.terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Completed),
            "the fixture must reach the arm under test, not a different one"
        );
        assert_eq!(
            state.terminal_cause_kind, expected_stale_cause,
            "the stale cause the machine carries is the premise of this test"
        );
    }

    /// The cause the host is told must be this run's, not the one the machine
    /// happens to still be carrying.
    ///
    /// The machine's own coherence rule (`completed_terminal_is_coherent` on
    /// the `ServiceTurnCommitted*` transitions) says a `Completed` terminal
    /// carries no cause at all, so the `LlmFailure` visible here belongs to a
    /// run that ended before this one. Reporting it would be the same defect as
    /// the one this arm was written to fix, pointed the other way: a typed
    /// reason that names a failure that did not happen.
    ///
    /// `last_runtime_apply_failure_cause` is the run-scoped fact - `RunFailed`
    /// assigns it unconditionally - and it says this run failed applying its
    /// runtime turn.
    #[test]
    fn completed_terminal_reports_this_runs_cause_not_the_stale_one() {
        const DETAIL: &str = "run-boundary session save failed after the turn completed";
        let driver = stale_completed_terminal_driver(
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure,
            Some(crate::meerkat_machine::dsl::RuntimeApplyFailureCause::RuntimeTurn),
            DETAIL,
        );
        assert_stale_completed_terminal_state(
            &driver,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure),
        );

        let metadata = machine_terminal_completion_error(&driver, DETAIL.to_string())
            .expect("a completed terminal with a failed runtime completion must resolve")
            .expect("a failed runtime completion must carry typed metadata");

        assert_eq!(
            metadata.kind,
            meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure,
            "the host must be told the runtime apply failure that actually happened, not the \
             dead cause the machine still carries next to a completed outcome"
        );
        assert_ne!(
            metadata.kind,
            meerkat_core::TurnTerminalCauseKind::LlmFailure,
            "reporting the stale cause would name a failure this run never had"
        );
        assert_eq!(
            metadata.outcome,
            Some(meerkat_core::TurnTerminalOutcome::Failed),
            "the metadata describes the runtime completion being delivered, which is abandoned \
             work; durable machine-terminal recovery rejects any non-failure outcome outright"
        );
        assert_eq!(metadata.detail.as_deref(), Some(DETAIL));
        assert!(metadata.terminal);
    }

    /// The digest contract the durable path enforces, stated as an equality
    /// rather than trusted.
    ///
    /// `authorize_runtime_terminal_bundle` compares the delivered payload
    /// against the candidate the failed-run realization staged, which is
    /// `TurnErrorMetadata::runtime_apply_failure` over the same apply-failure
    /// message. The derived metadata must be that value exactly, or the durable
    /// batch resolves `AuthorityUnavailable` instead of a typed terminal.
    ///
    /// Both sides are produced independently: the left by driving the machine,
    /// the right by the constructor the staging site calls.
    #[test]
    fn completed_terminal_metadata_matches_the_staged_durable_candidate() {
        const DETAIL: &str = "run-boundary session save failed after the turn completed";
        let driver = stale_completed_terminal_driver(
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure,
            Some(crate::meerkat_machine::dsl::RuntimeApplyFailureCause::RuntimeTurn),
            DETAIL,
        );

        let metadata = machine_terminal_completion_error(&driver, DETAIL.to_string())
            .expect("a completed terminal with a failed runtime completion must resolve")
            .expect("a failed runtime completion must carry typed metadata");

        assert_eq!(
            metadata,
            meerkat_core::TurnErrorMetadata::runtime_apply_failure(DETAIL),
            "the delivered payload must digest identically to the staged candidate, or the \
             durable batch answers AuthorityUnavailable instead of this terminal"
        );
    }

    /// The same digest contract for an apply failure that keeps a typed
    /// reason: a scoped tool grant gate the session's build refused.
    ///
    /// The failed-run realization stages `runtime_apply_failure` over the
    /// cause's message with the cause's reason, so the metadata a waiter
    /// receives must carry that reason too. Without it the caller is told a
    /// generic runtime apply failure instead of the refusal, and a durable
    /// batch refuses the payload's digest.
    #[test]
    fn failed_run_metadata_carries_the_apply_failure_reason_as_staged() {
        const DETAIL: &str = "agent error: scoped tool grant gate refused";
        let (driver, failed_run) = bound_ephemeral_driver();
        crate::meerkat_machine::driver::machine_recover_runtime_completion_result_correlation(
            &driver,
            &failed_run,
            crate::input_state::RuntimeCompletionTerminalRecovery::MachineFailure {
                outcome: meerkat_core::TurnTerminalOutcome::Failed,
                cause: meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure,
            },
        )
        .expect("a durable machine-failure terminal must be recoverable");
        let failure = CoreApplyFailureCause::runtime_turn(DETAIL).with_reason(
            meerkat_core::event::AgentErrorReason::ToolGrantGateRefused {
                refusal: meerkat_core::tool_grant::GrantGateRefusal::UnknownFamily {
                    family: "shel".to_string(),
                },
            },
        );

        let metadata = machine_terminal_completion_error(
            &driver,
            RunFailureCompletionDetail::of_apply_failure(&failure),
        )
        .expect("a failed runtime completion must resolve")
        .expect("a failed runtime completion must carry typed metadata");

        let mut staged = meerkat_core::TurnErrorMetadata::runtime_apply_failure(DETAIL);
        staged.reason = failure.reason().cloned();
        assert!(
            staged.reason.is_some(),
            "the fixture's cause keeps a reason"
        );
        assert_eq!(
            metadata, staged,
            "the delivered payload must carry the staged candidate's typed reason"
        );
    }

    /// The `Completed` arm keeps the same contract: a runtime-failed run
    /// still holding a completed machine terminal resolves metadata that
    /// carries its apply failure's typed reason, exactly as the realization
    /// staged it.
    #[test]
    fn completed_terminal_metadata_carries_the_apply_failure_reason_as_staged() {
        const DETAIL: &str = "agent error: scoped tool grant gate refused";
        let driver = stale_completed_terminal_driver(
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure,
            Some(crate::meerkat_machine::dsl::RuntimeApplyFailureCause::RuntimeTurn),
            DETAIL,
        );
        let failure = CoreApplyFailureCause::runtime_turn(DETAIL).with_reason(
            meerkat_core::event::AgentErrorReason::ToolGrantGateRefused {
                refusal: meerkat_core::tool_grant::GrantGateRefusal::UnknownFamily {
                    family: "shel".to_string(),
                },
            },
        );

        let metadata = machine_terminal_completion_error(
            &driver,
            RunFailureCompletionDetail::of_apply_failure(&failure),
        )
        .expect("a completed terminal with a failed runtime completion must resolve")
        .expect("a failed runtime completion must carry typed metadata");

        let mut staged = meerkat_core::TurnErrorMetadata::runtime_apply_failure(DETAIL);
        staged.reason = failure.reason().cloned();
        assert!(
            staged.reason.is_some(),
            "the fixture's cause keeps a reason"
        );
        assert_eq!(
            metadata, staged,
            "the delivered payload must carry the staged candidate's typed reason"
        );
    }

    /// The fail-honest branch: a failed run that carries no runtime apply
    /// failure of its own.
    ///
    /// No production caller reaches this today - `fail_runtime_loop_run` always
    /// carries `Some(cause)` from `CoreExecutorError::apply_failure_cause`, and
    /// the machine-terminal route cannot hold a `Completed` outcome at all. It
    /// is pinned because the alternative is a branch that mints a confident
    /// `runtime_apply_failure` for a run that had none, which is what the
    /// hardcode did and what would silently return the moment `RunFailed`'s
    /// inputs widen.
    ///
    /// `Unknown` is the vocabulary's own "not classified", and the
    /// operator-facing detail still travels. It cannot become durable truth:
    /// the candidate digest rejects it before any receipt is written, so this
    /// branch fails closed at the waiter rather than persisting an
    /// unclassified terminal.
    #[test]
    fn completed_terminal_without_this_runs_apply_failure_reports_an_unknown_cause() {
        const DETAIL: &str = "runtime completion failed with no apply-failure cause of its own";
        let driver = stale_completed_terminal_driver(
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure,
            None,
            DETAIL,
        );
        assert_stale_completed_terminal_state(
            &driver,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure),
        );

        let metadata = machine_terminal_completion_error(&driver, DETAIL.to_string())
            .expect("a completed terminal with a failed runtime completion must resolve")
            .expect("a failed runtime completion must carry typed metadata");

        assert_eq!(
            metadata.kind,
            meerkat_core::TurnTerminalCauseKind::Unknown,
            "with no run-scoped apply failure and only an incoherent stale cause available, the \
             honest answer is that the cause is unclassified"
        );
        assert!(
            !metadata.kind.is_specific_failure_cause(),
            "an unclassified cause must not read as a specific one to a host keying off it"
        );
        assert_eq!(metadata.detail.as_deref(), Some(DETAIL));
    }

    fn apply_generated_input(
        driver: &crate::meerkat_machine::driver::DriverEntry,
        input: crate::meerkat_machine::dsl::MeerkatMachineInput,
        context: &str,
    ) {
        let authority = driver.shared_dsl_authority();
        let mut authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut *authority, input)
            .unwrap_or_else(|err| panic!("generated machine rejected {context}: {err:?}"));
    }

    fn generated_session_id(
        driver: &crate::meerkat_machine::driver::DriverEntry,
    ) -> crate::meerkat_machine::dsl::SessionId {
        let authority = driver.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        authority
            .state()
            .session_id
            .clone()
            .expect("the fixture registered a session")
    }

    fn bound_ephemeral_driver() -> (crate::meerkat_machine::driver::DriverEntry, RunId) {
        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
            crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new()),
        );
        let first_run = RunId::new();
        driver
            .contract_begin_run_authority(first_run.clone())
            .expect("the first run must bind through generated authority");
        (
            crate::meerkat_machine::driver::DriverEntry::Ephemeral(driver),
            first_run,
        )
    }

    fn assert_cancelled_terminal_with_cause(
        driver: &crate::meerkat_machine::driver::DriverEntry,
        expected_cause: crate::meerkat_machine::dsl::TurnTerminalCauseKind,
    ) {
        let authority = driver.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        assert_eq!(
            state.terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Cancelled),
            "the fixture must reach the arm under test, not a different one"
        );
        assert_eq!(
            state.terminal_cause_kind,
            Some(expected_cause),
            "a cancelled terminal carrying a failure cause is the premise of this test"
        );
    }

    /// Assert the generated machine accepts the same authority state the shell
    /// just resolved, and classifies it as a cancellation.
    ///
    /// This is the load-bearing half. A shell function that returns `Err` for a
    /// state its own authority accepts is the defect class this release exists
    /// to stop, so the test states the machine's answer rather than assuming
    /// the shell's is unopposed.
    fn assert_machine_classifies_cancelled(
        driver: &crate::meerkat_machine::driver::DriverEntry,
        run_id: &RunId,
    ) {
        let finalization = machine_failed_completion_finalization(driver);
        assert_eq!(
            finalization,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
            "a cancelled outcome is not a completed one, so the completion must still be \
             finalized under Succeeded"
        );
        let authority = crate::meerkat_machine::driver::machine_resolve_runtime_completion_result(
            driver,
            Some(run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
            finalization,
        )
        .expect(
            "the generated machine accepts this state: ResolveRuntimeCompletionResultCancelled \
             guards on the cancelled outcome and consults no cause at all",
        );
        assert_eq!(
            authority.result_class(),
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::Cancelled,
            "the machine's own result class for this state is Cancelled, so no error metadata \
             belongs in the shell's answer either"
        );
    }

    /// Drive the generated machine to a cancelled terminal that still carries
    /// an earlier run's failure cause, using nothing but real generated inputs.
    ///
    /// Every step is a transition the runtime already applies in production, in
    /// the order it applies them:
    ///
    /// 1. `Prepare` binds a first run.
    /// 2. `RecoverRuntimeCompletionResultCorrelation` restores a durable
    ///    machine-failure terminal - what a process restart does after an
    ///    earlier run failed. It sets `terminal_cause_kind` without touching
    ///    `turn_phase`, which is how a cause outlives its run.
    /// 3. `Commit` returns the shell to `Idle`.
    /// 4. `Prepare` binds a second run: the skipped-turn-start class, which
    ///    clears `turn_terminal_run_id` and inherits the stale cause. Only
    ///    `StartConversationRun*` / `StartImmediate*` would have cleared it.
    /// 5. `RunCancelled` cancels that run. It sets `terminal_outcome =
    ///    Cancelled` and does not touch `terminal_cause_kind`, so the dead
    ///    cause is now sitting next to a cancelled outcome.
    fn cancelled_terminal_inheriting_a_stale_cause_driver(
        stale_cause: crate::meerkat_machine::dsl::TurnTerminalCauseKind,
    ) -> (crate::meerkat_machine::driver::DriverEntry, RunId) {
        use crate::meerkat_machine::dsl;

        let (driver, recovered_run) = bound_ephemeral_driver();
        crate::meerkat_machine::driver::machine_recover_runtime_completion_result_correlation(
            &driver,
            &recovered_run,
            crate::input_state::RuntimeCompletionTerminalRecovery::MachineFailure {
                outcome: meerkat_core::TurnTerminalOutcome::Failed,
                cause: meerkat_core::TurnTerminalCauseKind::from(stale_cause),
            },
        )
        .expect("a durable machine-failure terminal must be recoverable");

        let session_id = generated_session_id(&driver);
        let cancelled_run = RunId::new();
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::Commit {
                input_id: dsl::InputId::from_domain(&InputId::new()),
                run_id: dsl::RunId::from_domain(&recovered_run),
            },
            "Commit(recovered run)",
        );
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::Prepare {
                session_id,
                run_id: dsl::RunId::from_domain(&cancelled_run),
            },
            "Prepare(skipped turn-start run)",
        );
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::RunCancelled {
                run_id: dsl::RunId::from_domain(&cancelled_run),
            },
            "RunCancelled(skipped turn-start run)",
        );
        (driver, cancelled_run)
    }

    /// The cancel-path sibling of the carrier wedge, pinned on a state a
    /// production caller reaches.
    ///
    /// PRODUCTION CALLER: [`realize_runtime_loop_terminal_owned`] with
    /// `OwnedRuntimeLoopTerminalization::Cancelled`. It calls this function
    /// after `cancel_runtime_loop_run` has applied `RunCancelled`, whenever the
    /// cancelled run retained non-directed completion waiters, and it turns an
    /// `Err` here into
    /// `OwnedRuntimeLoopTerminalizationOutcome::CleanupCarrierCorrupt` by
    /// short-circuiting its `and_then` chain. `process_queue` answers that
    /// outcome by returning, which ends the runtime loop task for the remaining
    /// life of the process.
    ///
    /// The reachability argument is inherited rather than new: it is the same
    /// skipped-turn-start class the `Completed` arm already relies on, and no
    /// cancel-producing transition clears `terminal_cause_kind`.
    #[test]
    fn cancelled_terminal_with_a_stale_cause_resolves_instead_of_wedging() {
        let (driver, cancelled_run) = cancelled_terminal_inheriting_a_stale_cause_driver(
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure,
        );
        assert_cancelled_terminal_with_cause(
            &driver,
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::LlmFailure,
        );

        let metadata =
            machine_terminal_completion_error(&driver, "runtime run cancelled".to_string()).expect(
                "a cancelled terminal carrying a dead cause must resolve; refusing it corrupts the \
             recovery carrier and ends the runtime loop",
            );

        assert_eq!(
            metadata, None,
            "a cancellation carries no failure metadata, and the stale cause is not this run's \
             to report"
        );
        assert_machine_classifies_cancelled(&driver, &cancelled_run);
    }

    /// The same arm reached from the other direction, with no recovery input
    /// anywhere in the fixture: an ordinary cancelled run, then a
    /// skipped-turn-start run that fails.
    ///
    /// PRODUCTION CALLERS: [`resolve_process_local_failed_run_waiters`] and
    /// [`resolve_machine_terminal_completion_waiters_under_authority`], both
    /// past `RunFailed`. The generated `RunFailed` update replaces
    /// `terminal_outcome` only when it is absent, so it preserves the stale
    /// `Cancelled` and fills `terminal_cause_kind` with this run's own
    /// `RuntimeApplyFailure`. The cause the old code refused was written by the
    /// machine one transition earlier.
    ///
    /// The shell must answer what the machine answers for this state, which is
    /// `Cancelled` with no error metadata: reporting the failure cause instead
    /// would contradict the generated result class, and refusing it wedges the
    /// carrier.
    #[test]
    fn failed_run_inheriting_a_cancelled_outcome_resolves_instead_of_wedging() {
        use crate::meerkat_machine::dsl;
        const DETAIL: &str = "run-boundary session save failed after an inherited cancellation";

        let (driver, cancelled_run) = bound_ephemeral_driver();
        let session_id = generated_session_id(&driver);
        let failed_run = RunId::new();
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::RunCancelled {
                run_id: dsl::RunId::from_domain(&cancelled_run),
            },
            "RunCancelled(first run)",
        );
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::Commit {
                input_id: dsl::InputId::from_domain(&InputId::new()),
                run_id: dsl::RunId::from_domain(&cancelled_run),
            },
            "Commit(cancelled run)",
        );
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::Prepare {
                session_id,
                run_id: dsl::RunId::from_domain(&failed_run),
            },
            "Prepare(skipped turn-start run)",
        );
        apply_generated_input(
            &driver,
            dsl::MeerkatMachineInput::RunFailed {
                run_id: dsl::RunId::from_domain(&failed_run),
                runtime_apply_failure_cause: Some(dsl::RuntimeApplyFailureCause::RuntimeTurn),
                runtime_apply_failure_message: Some(DETAIL.to_string()),
                machine_terminal_failure_observed: false,
                terminal_failure_source: None,
                error: DETAIL.to_string(),
            },
            "RunFailed(skipped turn-start run)",
        );
        assert_cancelled_terminal_with_cause(
            &driver,
            crate::meerkat_machine::dsl::TurnTerminalCauseKind::RuntimeApplyFailure,
        );

        let metadata = machine_terminal_completion_error(&driver, DETAIL.to_string()).expect(
            "a failed run holding an inherited cancelled outcome must resolve; refusing it \
             corrupts the recovery carrier and ends the runtime loop",
        );

        assert_eq!(
            metadata, None,
            "the machine classifies this state as a cancellation, so the shell must not attach \
             failure metadata the generated result class contradicts"
        );
        assert_machine_classifies_cancelled(&driver, &failed_run);
    }
}

#[cfg(test)]
mod controller_readiness_projection_tests {
    use super::*;

    #[test]
    fn controller_readiness_is_never_terminal_corruption() {
        for error in [
            crate::RuntimeDriverError::ControllerReadinessUnavailable {
                reason: crate::traits::ControllerReadinessFailure::Busy,
            },
            crate::RuntimeDriverError::ControllerInUse,
        ] {
            assert!(matches!(
                InteractionTerminalPublicationError::from_driver("fixture", error.clone()),
                InteractionTerminalPublicationError::Retryable(_)
            ));
            assert!(matches!(
                InteractionTerminalPublicationError::from_generated_authority("fixture", error),
                InteractionTerminalPublicationError::Retryable(_)
            ));
        }
    }
}
