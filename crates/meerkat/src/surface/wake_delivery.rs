//! The part of a wake's delivery every session host shares.
//!
//! A schedule host writes some wakes itself, outside any fired occurrence
//! (the wake a WorkGraph wait owes its waiter or the item's owner). A
//! session host delivers such a wake through
//! [`SurfaceScheduleSessionHost::deliver_wake_prompt`](super::SurfaceScheduleSessionHost::deliver_wake_prompt):
//! it readies the session as it does for a scheduled prompt, then admits
//! one runtime prompt input under the wake's own key. This module builds
//! that input and reads the admission, so each host types only what is its
//! own.

use meerkat_schedule::{ScheduleDeliveryIdentity, ScheduleDomainError};

use super::{ScheduleAdmissionOutcome, ScheduledPromptDispatch, schedule_runtime_correlation_id};

/// The runtime prompt input of a wake: the dispatch's prompt as a system
/// prompt input, with the dispatch's request-only context, under the wake's
/// own idempotency key and correlation id. The same wake gives the same key
/// each time, so the runtime admits it at most once.
pub fn wake_prompt_runtime_input(
    identity: &ScheduleDeliveryIdentity,
    dispatch: ScheduledPromptDispatch,
) -> Result<meerkat_runtime::Input, ScheduleDomainError> {
    let turn_metadata = meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
        skill_references: (!dispatch.skill_refs.is_empty()).then(|| {
            dispatch
                .skill_refs
                .iter()
                .map(|skill_ref| skill_ref.key().clone())
                .collect()
        }),
        additional_instructions: (!dispatch.additional_instructions.is_empty()).then(|| {
            dispatch
                .additional_instructions
                .iter()
                .map(
                    |body| meerkat_core::lifecycle::run_primitive::TurnInstruction {
                        kind: meerkat_core::lifecycle::run_primitive::TurnInstructionKind::Host,
                        body: body.clone(),
                    },
                )
                .collect()
        }),
        system_prompts: dispatch.system_prompt.into_iter().collect(),
        transient_turn_context: dispatch.transient_turn_context,
        render_metadata: dispatch.render_metadata,
        ..Default::default()
    };
    let mut prompt_input =
        meerkat_runtime::PromptInput::from_content_input(dispatch.prompt, Some(turn_metadata));
    prompt_input.header.source = meerkat_runtime::InputOrigin::System;
    prompt_input.header.idempotency_key = Some(meerkat_runtime::IdempotencyKey::new(
        identity.idempotency_key.clone(),
    ));
    prompt_input.header.correlation_id = Some(schedule_runtime_correlation_id(identity)?);
    Ok(meerkat_runtime::Input::Prompt(prompt_input))
}

/// Admit a wake through `accept`, the host's own admission of a runtime
/// input into the session, and answer what the runtime did with it.
///
/// An admission can fail after its input committed: the exact same input is
/// offered once more and then finds the first one. A second failure, or a
/// rejection, admits nothing this call can prove and is an error: the
/// caller keeps the wake owed and delivers it again under the same key.
pub async fn admit_wake_prompt<F, Fut, E>(
    identity: &ScheduleDeliveryIdentity,
    dispatch: ScheduledPromptDispatch,
    mut accept: F,
) -> Result<ScheduleAdmissionOutcome, ScheduleDomainError>
where
    F: FnMut(meerkat_runtime::Input) -> Fut,
    Fut: std::future::Future<
            Output = Result<
                (
                    meerkat_runtime::AcceptOutcome,
                    Option<meerkat_runtime::CompletionHandle>,
                ),
                E,
            >,
        >,
    E: std::fmt::Display,
{
    let input = wake_prompt_runtime_input(identity, dispatch)?;
    let redrive = input.clone();
    let (outcome, _completion) = match accept(input).await {
        Ok(accepted) => accepted,
        Err(_) => accept(redrive)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?,
    };
    match outcome {
        meerkat_runtime::AcceptOutcome::Accepted { .. } => Ok(ScheduleAdmissionOutcome::Accepted),
        meerkat_runtime::AcceptOutcome::Deduplicated { .. } => {
            Ok(ScheduleAdmissionOutcome::Deduplicated)
        }
        meerkat_runtime::AcceptOutcome::Rejected { reason } => Err(ScheduleDomainError::Internal(
            format!("the runtime rejected the wake: {reason}"),
        )),
        _ => Err(ScheduleDomainError::Internal(
            "the runtime returned an unknown admission outcome for the wake".to_string(),
        )),
    }
}

/// Whether the session a wake is owed to is durably gone, as a persistent
/// session service states it: the answer a session host over that service
/// gives in
/// [`SurfaceScheduleSessionHost::wake_session_standing`](super::SurfaceScheduleSessionHost::wake_session_standing).
///
/// It is the service's own observation of the session's durable source: a
/// committed archive says the session is durably gone; a committed session
/// is present, live or not. A session the store holds no record of gets no
/// such fact (it may be live and not committed yet, or another host's).
#[cfg(feature = "session-store")]
pub async fn observed_wake_session_standing<B>(
    service: &crate::PersistentSessionService<B>,
    session_id: &meerkat_core::types::SessionId,
) -> Result<super::WakeSessionStanding, ScheduleDomainError>
where
    B: crate::SessionAgentBuilder + 'static,
{
    use super::WakeSessionStanding;
    match service.observe_live_durable_source(session_id).await {
        Ok(meerkat_session::LiveDurableSourceObservation::Archived) => {
            Ok(WakeSessionStanding::Ended {
                detail: format!("session {session_id} is archived"),
            })
        }
        Ok(meerkat_session::LiveDurableSourceObservation::Committed { .. }) => {
            Ok(WakeSessionStanding::Present)
        }
        Ok(_) => Ok(WakeSessionStanding::Unclassified),
        Err(error) => Err(ScheduleDomainError::Internal(format!(
            "failed to observe the durable source of session {session_id}: {error}"
        ))),
    }
}
