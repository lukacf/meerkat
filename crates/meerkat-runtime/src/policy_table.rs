//! Generated admission-policy projection facade.
//!
//! Policy/default facts are resolved by `MeerkatMachine::ResolveAdmissionPlan`.
//! This module remains as a compatibility facade for tests and older callers
//! that ask for a `PolicyDecision` directly.

use crate::identifiers::{InputKind, KindId, PolicyVersion};
use crate::ingress_types::RuntimeInputSemantics;
use crate::input::Input;
use crate::meerkat_machine::dsl as mm_dsl;
use crate::policy::PolicyDecision;
use meerkat_core::lifecycle::RunId;
use meerkat_core::types::SessionId;

pub struct DefaultPolicyTable;

impl DefaultPolicyTable {
    #[allow(clippy::expect_used)]
    pub fn resolve(input: &Input, runtime_idle: bool) -> PolicyDecision {
        Self::try_resolve(input, runtime_idle)
            .expect("generated admission authority must resolve compatibility policy projection")
    }

    pub fn try_resolve(input: &Input, runtime_idle: bool) -> Result<PolicyDecision, String> {
        generated_admission_projection_for_input(input, runtime_idle)
            .map(|projection| projection.policy)
    }

    #[allow(clippy::expect_used)]
    pub fn resolve_by_kind(kind: KindId, runtime_idle: bool) -> PolicyDecision {
        Self::try_resolve_by_kind(kind, runtime_idle)
            .expect("generated admission authority must resolve compatibility policy projection")
    }

    pub fn try_resolve_by_kind(kind: KindId, runtime_idle: bool) -> Result<PolicyDecision, String> {
        generated_admission_projection_for_kind(kind, runtime_idle)
            .map(|projection| projection.policy)
    }
}

pub fn generated_default_policy_version() -> PolicyVersion {
    DefaultPolicyTable::resolve_by_kind(KindId::new(InputKind::Prompt), true).policy_version
}

pub(crate) struct GeneratedAdmissionProjection {
    pub policy: PolicyDecision,
    pub runtime_semantics: RuntimeInputSemantics,
}

pub(crate) fn generated_admission_projection_for_input(
    input: &Input,
    runtime_idle: bool,
) -> Result<GeneratedAdmissionProjection, String> {
    // The shell mirrors the machine's emitted projection: it threads the typed
    // input facts (kind, requested lane, continuation kind) into
    // `ResolveAdmissionPlan` and returns whatever lane/runtime-semantics the
    // machine emits. No shell-side reclassification or override.
    generated_admission_projection(
        input.id().to_string(),
        input.kind(),
        input.handling_mode().map(mm_dsl::InputLane::from),
        mm_dsl::AdmissionContinuationKind::from(input.continuation_kind()),
        crate::input::admission_turn_append_shape(input),
        runtime_idle,
    )
}

pub(crate) fn generated_admission_projection_for_kind(
    kind: KindId,
    runtime_idle: bool,
) -> Result<GeneratedAdmissionProjection, String> {
    generated_admission_projection(
        format!("policy-projection:{:?}", kind.kind()),
        kind.kind(),
        None,
        mm_dsl::AdmissionContinuationKind::Ordinary,
        kind_projection_turn_append_shape(kind.kind()),
        runtime_idle,
    )
}

/// The turn-append shape a per-kind projection reports, with no input at
/// hand: admission refuses `Untyped` for a content kind and a typed shape for
/// any other kind, so a content kind reports the fail-closed `FollowUpOnly`
/// and every other kind `Untyped`.
fn kind_projection_turn_append_shape(kind: InputKind) -> mm_dsl::AdmissionTurnAppendShape {
    match kind {
        InputKind::Prompt
        | InputKind::PeerMessage
        | InputKind::PeerRequest
        | InputKind::FlowStep
        | InputKind::ExternalEvent => mm_dsl::AdmissionTurnAppendShape::FollowUpOnly,
        InputKind::PeerResponseProgress
        | InputKind::PeerResponseTerminal
        | InputKind::Continuation
        | InputKind::Operation => mm_dsl::AdmissionTurnAppendShape::Untyped,
    }
}

fn generated_admission_projection(
    input_id: String,
    input_kind: InputKind,
    requested_lane: Option<mm_dsl::InputLane>,
    continuation_kind: mm_dsl::AdmissionContinuationKind,
    turn_append_shape: mm_dsl::AdmissionTurnAppendShape,
    runtime_idle: bool,
) -> Result<GeneratedAdmissionProjection, String> {
    let mut authority = projection_authority(runtime_idle)?;
    generated_admission_projection_on(
        &mut authority,
        input_id,
        input_kind,
        requested_lane,
        continuation_kind,
        turn_append_shape,
        runtime_idle,
    )
}

/// Resolve one admission on `authority`, which keeps what the machine wrote
/// for it: the counted facts of later admissions build on earlier ones.
fn generated_admission_projection_on(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    input_id: String,
    input_kind: InputKind,
    requested_lane: Option<mm_dsl::InputLane>,
    continuation_kind: mm_dsl::AdmissionContinuationKind,
    turn_append_shape: mm_dsl::AdmissionTurnAppendShape,
    runtime_idle: bool,
) -> Result<GeneratedAdmissionProjection, String> {
    let transition = mm_dsl::MeerkatMachineMutator::apply(
        authority,
        mm_dsl::MeerkatMachineInput::ResolveAdmissionPlan {
            authority_binding: None,
            authority_batch_key: None,
            input_id: input_id.clone(),
            input_kind: mm_dsl::AdmissionInputKind::from(input_kind),
            requested_lane,
            continuation_kind,
            turn_append_shape,
            silent_intent_match: false,
            existing_superseded_input_id: None,
            runtime_running: !runtime_idle,
            active_turn_boundary_available: false,
            without_wake: false,
        },
    )
    .map_err(|err| {
        format!("generated admission authority rejected policy projection for '{input_id}': {err}")
    })?;

    transition
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::AdmissionResolved {
                input_id: effect_input_id,
                policy_version,
                policy_apply_mode,
                policy_wake_mode,
                policy_queue_mode,
                policy_consume_point,
                policy_drain_policy,
                policy_routing_disposition,
                runtime_boundary,
                runtime_execution_kind,
                runtime_peer_response_terminal_apply_intent,
                record_transcript,
                execution_handling_mode,
                live_interrupt_required,
                live_boundary_delivery,
                ..
            } if effect_input_id == input_id => {
                let apply_mode: crate::policy::ApplyMode = policy_apply_mode.into();
                let boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary =
                    runtime_boundary.into();
                let routing_disposition: crate::policy::RoutingDisposition =
                    policy_routing_disposition.into();
                // #24: read the machine-emitted idle-steer normalization directly
                // (`Option<InputLane>` -> `HandlingMode`); the shell normalizer
                // `idle_steer_execution_handling_mode` is deleted.
                let execution_handling_mode = execution_handling_mode.map(|lane| match lane {
                    mm_dsl::InputLane::Queue => meerkat_core::types::HandlingMode::Queue,
                    mm_dsl::InputLane::Steer => meerkat_core::types::HandlingMode::Steer,
                });
                Some(GeneratedAdmissionProjection {
                    policy: PolicyDecision {
                        apply_mode,
                        wake_mode: policy_wake_mode.into(),
                        queue_mode: policy_queue_mode.into(),
                        consume_point: policy_consume_point.into(),
                        drain_policy: policy_drain_policy.into(),
                        routing_disposition,
                        record_transcript,
                        emit_operator_content: record_transcript,
                        policy_version: PolicyVersion(policy_version),
                    },
                    runtime_semantics: RuntimeInputSemantics {
                        boundary,
                        execution_kind: runtime_execution_kind.into(),
                        execution_handling_mode,
                        peer_response_terminal_apply_intent:
                            runtime_peer_response_terminal_apply_intent.map(Into::into),
                        live_interrupt_required,
                        live_boundary_delivery: live_boundary_delivery.map(Into::into),
                    },
                })
            }
            _ => None,
        })
        .ok_or_else(|| {
            format!("generated admission authority emitted no policy projection for '{input_id}'")
        })
}

fn projection_authority(runtime_idle: bool) -> Result<mm_dsl::MeerkatMachineAuthority, String> {
    let session_id = SessionId::new();
    let mut authority =
        crate::meerkat_machine::dsl_authority::new_registered_authority_without_runtime_entry(
            &session_id,
        )
        .map_err(|err| format!("generated admission authority registration failed: {err}"))?;
    if !runtime_idle {
        mm_dsl::MeerkatMachineMutator::apply(
            &mut authority,
            mm_dsl::MeerkatMachineInput::Prepare {
                session_id: mm_dsl::SessionId::from_domain(&session_id),
                run_id: mm_dsl::RunId::from_domain(&RunId::new()),
            },
        )
        .map_err(|err| format!("generated admission authority prepare failed: {err}"))?;
    }
    Ok(authority)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{ApplyMode, WakeMode};

    #[test]
    fn compatibility_projection_uses_generated_admission_authority() {
        let idle = DefaultPolicyTable::resolve_by_kind(KindId::new(InputKind::PeerMessage), true);
        let running =
            DefaultPolicyTable::resolve_by_kind(KindId::new(InputKind::PeerMessage), false);

        assert_eq!(idle.apply_mode, ApplyMode::StageRunStart);
        assert_eq!(idle.wake_mode, WakeMode::WakeIfIdle);
        assert_eq!(running.apply_mode, ApplyMode::StageRunStart);
        assert_eq!(running.wake_mode, WakeMode::InterruptYielding);
        assert_eq!(generated_default_policy_version(), idle.policy_version);
    }

    /// Admission pairs the turn-append shape with the input kind: a content
    /// kind (prompt, peer message, request or lifecycle notice, external
    /// event, flow step) carries a typed shape, every other kind `Untyped`.
    /// A content kind admitted `Untyped` would resolve request-only as a
    /// steer and reach one model request without a transcript row.
    #[test]
    fn admission_refuses_an_untyped_shape_for_a_content_kind() {
        use mm_dsl::{AdmissionContinuationKind, AdmissionTurnAppendShape, InputLane};
        let admit = |kind: InputKind,
                     lane: Option<InputLane>,
                     shape: AdmissionTurnAppendShape,
                     runtime_idle: bool| {
            generated_admission_projection(
                format!("shape-guard:{kind:?}:{lane:?}:{shape:?}:{runtime_idle}"),
                kind,
                lane,
                AdmissionContinuationKind::Ordinary,
                shape,
                runtime_idle,
            )
        };
        for runtime_idle in [true, false] {
            for kind in [
                InputKind::Prompt,
                InputKind::PeerMessage,
                InputKind::PeerRequest,
                InputKind::ExternalEvent,
                InputKind::FlowStep,
            ] {
                for lane in [None, Some(InputLane::Queue), Some(InputLane::Steer)] {
                    assert!(
                        admit(kind, lane, AdmissionTurnAppendShape::Untyped, runtime_idle).is_err(),
                        "{kind:?} on {lane:?} (idle {runtime_idle}) admitted Untyped"
                    );
                    for shape in [
                        AdmissionTurnAppendShape::FollowUpOnly,
                        AdmissionTurnAppendShape::InTurnEligible,
                    ] {
                        assert!(
                            admit(kind, lane, shape, runtime_idle).is_ok(),
                            "{kind:?} on {lane:?} (idle {runtime_idle}) refused {shape:?}"
                        );
                    }
                }
            }
            for kind in [
                InputKind::PeerResponseProgress,
                InputKind::PeerResponseTerminal,
                InputKind::Continuation,
                InputKind::Operation,
            ] {
                assert!(
                    admit(kind, None, AdmissionTurnAppendShape::Untyped, runtime_idle).is_ok(),
                    "{kind:?} (idle {runtime_idle}) refused Untyped"
                );
                for shape in [
                    AdmissionTurnAppendShape::FollowUpOnly,
                    AdmissionTurnAppendShape::InTurnEligible,
                ] {
                    assert!(
                        admit(kind, None, shape, runtime_idle).is_err(),
                        "{kind:?} (idle {runtime_idle}) admitted {shape:?}"
                    );
                }
            }
        }
    }

    /// A background job's end gives the agent that started it a content turn
    /// while no turn is active, and the machine counts such turns: eight in a
    /// row, then the next is admitted with the policy and semantics of the
    /// ordinary detached wake (no turn of its own) until the chain is reset.
    /// No admitted input resets it by itself: the driver hands every admitted
    /// input's kind and origin to `ResetStarterContinuationChain`, whose
    /// guards hold the rule (a content kind that is not the system's own).
    #[test]
    fn a_chain_of_starter_job_ended_turns_is_bounded_and_only_the_reset_input_restarts_it() {
        use meerkat_core::lifecycle::RuntimeExecutionKind;
        use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
        use mm_dsl::{AdmissionContinuationKind, AdmissionTurnAppendShape, InputLane};

        // Each input is admitted as its producer builds it: the ordinary
        // detached wake asks for the steer lane
        // (`ContinuationInput::detached_background_op_completed`), the
        // starter continuation for the queue lane
        // (`ContinuationInput::starter_job_ended`), every other input names
        // no lane.
        fn admit(
            authority: &mut mm_dsl::MeerkatMachineAuthority,
            name: &str,
            kind: InputKind,
            continuation_kind: AdmissionContinuationKind,
            runtime_idle: bool,
        ) -> Result<GeneratedAdmissionProjection, String> {
            let shape = match kind {
                InputKind::Prompt
                | InputKind::PeerMessage
                | InputKind::PeerRequest
                | InputKind::ExternalEvent
                | InputKind::FlowStep => AdmissionTurnAppendShape::FollowUpOnly,
                _ => AdmissionTurnAppendShape::Untyped,
            };
            generated_admission_projection_on(
                authority,
                name.to_string(),
                kind,
                match (kind, continuation_kind) {
                    (InputKind::Continuation, AdmissionContinuationKind::StarterJobEnded) => {
                        Some(InputLane::Queue)
                    }
                    (InputKind::Continuation, _) => Some(InputLane::Steer),
                    _ => None,
                },
                continuation_kind,
                shape,
                runtime_idle,
            )
        }
        let starter = |authority: &mut mm_dsl::MeerkatMachineAuthority, name: &str| {
            admit(
                authority,
                name,
                InputKind::Continuation,
                AdmissionContinuationKind::StarterJobEnded,
                true,
            )
            .unwrap_or_else(|error| panic!("{name} was refused: {error}"))
        };
        let ordinary_wake = |runtime_idle: bool| {
            admit(
                &mut projection_authority(runtime_idle).expect("authority"),
                "ordinary",
                InputKind::Continuation,
                AdmissionContinuationKind::Ordinary,
                runtime_idle,
            )
            .expect("the ordinary wake is admitted")
        };
        assert_eq!(
            ordinary_wake(true).runtime_semantics.execution_kind,
            RuntimeExecutionKind::ResumePending
        );

        let mut authority = projection_authority(true).expect("authority");
        for n in 0..8 {
            let semantics = starter(&mut authority, &format!("starter-{n}")).runtime_semantics;
            assert_eq!(
                semantics.execution_kind,
                RuntimeExecutionKind::ContentTurn,
                "starter turn {n} of the chain is a turn of its own"
            );
            assert_eq!(semantics.boundary, RunApplyBoundary::RunStart);
            // No admitted input resets the chain by itself: not an ordinary
            // continuation, not a peer response, not a content input.
            for (name, kind) in [
                ("ordinary", InputKind::Continuation),
                ("peer-response", InputKind::PeerResponseTerminal),
                ("prompt", InputKind::Prompt),
                ("peer-message", InputKind::PeerMessage),
                ("external-event", InputKind::ExternalEvent),
                ("flow-step", InputKind::FlowStep),
            ] {
                admit(
                    &mut authority,
                    &format!("{name}-{n}"),
                    kind,
                    AdmissionContinuationKind::Ordinary,
                    true,
                )
                .unwrap_or_else(|error| panic!("{name}-{n} was refused: {error}"));
            }
        }
        for n in 8..11 {
            let withheld = starter(&mut authority, &format!("starter-{n}"));
            assert_eq!(
                withheld.runtime_semantics,
                ordinary_wake(true).runtime_semantics,
                "past the bound, starter continuation {n} is today's notice-only wake"
            );
            assert_eq!(withheld.policy, ordinary_wake(true).policy);
        }
        let reset = |authority: &mut mm_dsl::MeerkatMachineAuthority,
                     name: &str,
                     input_kind: mm_dsl::AdmissionInputKind,
                     input_origin: mm_dsl::AdmissionInputOriginKind| {
            mm_dsl::MeerkatMachineMutator::apply(
                authority,
                mm_dsl::MeerkatMachineInput::ResetStarterContinuationChain {
                    input_id: name.to_string(),
                    input_kind,
                    input_origin,
                },
            )
            .unwrap_or_else(|error| panic!("{name} was refused: {error:?}"));
        };
        // The reset is taken only for an input this machine admitted: an id
        // that holds no admitted plan is refused, whatever its kind and
        // origin, and the chain stays where it is.
        assert!(
            mm_dsl::MeerkatMachineMutator::apply(
                &mut authority,
                mm_dsl::MeerkatMachineInput::ResetStarterContinuationChain {
                    input_id: "never-admitted".to_string(),
                    input_kind: mm_dsl::AdmissionInputKind::Prompt,
                    input_origin: mm_dsl::AdmissionInputOriginKind::Operator,
                },
            )
            .is_err(),
            "a reset for an input that was never admitted was taken"
        );
        // The system's own prompt (a job's completion record) and an
        // operator-origin continuation keep the chain where it is. Each id
        // is one this authority admitted above.
        reset(
            &mut authority,
            "prompt-7",
            mm_dsl::AdmissionInputKind::Prompt,
            mm_dsl::AdmissionInputOriginKind::System,
        );
        reset(
            &mut authority,
            "ordinary-7",
            mm_dsl::AdmissionInputKind::Continuation,
            mm_dsl::AdmissionInputOriginKind::Operator,
        );
        assert_eq!(
            starter(&mut authority, "starter-after-kept-chain").runtime_semantics,
            ordinary_wake(true).runtime_semantics,
            "neither the system's prompt nor a continuation restarts the chain"
        );
        reset(
            &mut authority,
            "prompt-6",
            mm_dsl::AdmissionInputKind::Prompt,
            mm_dsl::AdmissionInputOriginKind::Operator,
        );
        assert_eq!(
            starter(&mut authority, "starter-after-reset")
                .runtime_semantics
                .execution_kind,
            RuntimeExecutionKind::ContentTurn,
            "the reset input did not restart the chain"
        );
    }

    /// The rule that restarts the chain of job-end turns, read on the machine
    /// for every input kind and origin: a prompt, a peer message, a peer
    /// request, an external event or a flow step restarts it unless its
    /// origin is the system; every other pair is accepted and keeps it.
    #[test]
    fn the_job_end_chain_is_reset_by_a_content_kind_whose_origin_is_not_the_system() {
        use mm_dsl::{
            AdmissionContinuationKind, AdmissionInputKind as Kind,
            AdmissionInputOriginKind as Origin, AdmissionTurnAppendShape, InputLane,
        };
        let kinds = [
            Kind::Prompt,
            Kind::PeerMessage,
            Kind::PeerRequest,
            Kind::PeerResponseProgress,
            Kind::PeerResponseTerminal,
            Kind::FlowStep,
            Kind::ExternalEvent,
            Kind::Continuation,
            Kind::Operation,
        ];
        let origins = [
            Origin::Operator,
            Origin::Peer,
            Origin::Flow,
            Origin::System,
            Origin::External,
        ];
        let mut restarted = Vec::new();
        for kind in kinds {
            for origin in origins {
                let mut authority = projection_authority(true).expect("authority");
                for n in 0..2 {
                    generated_admission_projection_on(
                        &mut authority,
                        format!("starter-{n}"),
                        InputKind::Continuation,
                        Some(InputLane::Queue),
                        AdmissionContinuationKind::StarterJobEnded,
                        AdmissionTurnAppendShape::Untyped,
                        true,
                    )
                    .expect("a job-end turn below the bound is admitted");
                }
                assert_eq!(authority.state().starter_continuation_chain, 2);
                mm_dsl::MeerkatMachineMutator::apply(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::ResetStarterContinuationChain {
                        // An id this authority admitted (the second job-end
                        // turn above): the reset is refused for any other.
                        input_id: "starter-1".to_string(),
                        input_kind: kind,
                        input_origin: origin,
                    },
                )
                .unwrap_or_else(|error| {
                    panic!("{kind:?} of origin {origin:?} was refused: {error:?}")
                });
                match authority.state().starter_continuation_chain {
                    0 => restarted.push((kind, origin)),
                    2 => {}
                    other => panic!("{kind:?} of origin {origin:?} left the chain at {other}"),
                }
            }
        }
        let content = [
            Kind::Prompt,
            Kind::PeerMessage,
            Kind::PeerRequest,
            Kind::FlowStep,
            Kind::ExternalEvent,
        ];
        let expected: Vec<(Kind, Origin)> = content
            .into_iter()
            .flat_map(|kind| {
                [
                    Origin::Operator,
                    Origin::Peer,
                    Origin::Flow,
                    Origin::External,
                ]
                .into_iter()
                .map(move |origin| (kind, origin))
            })
            .collect();
        assert_eq!(restarted, expected);
    }

    /// A job-end turn that the retained-work carrier delivers is reserved
    /// under the job-end continuation arm's own rules: eight in a row, then
    /// nothing is handed over; with a run in flight below the bound no arm
    /// answers, so the wake keeps the completion and asks again. A reserved
    /// turn counts in the same chain as an admitted job-end continuation.
    #[test]
    fn a_job_end_turn_for_the_carrier_is_reserved_under_the_same_bound_and_idle_rule() {
        let reserve = |authority: &mut mm_dsl::MeerkatMachineAuthority, runtime_running: bool| {
            mm_dsl::MeerkatMachineMutator::apply(
                authority,
                mm_dsl::MeerkatMachineInput::ReserveStarterJobEndedTurn { runtime_running },
            )
            .map(|transition| {
                transition
                    .into_effects()
                    .into_iter()
                    .find_map(|effect| match effect {
                        mm_dsl::MeerkatMachineEffect::StarterJobEndedTurnReservation {
                            reserved,
                        } => Some(reserved),
                        _ => None,
                    })
                    .expect("the reservation answers")
            })
        };

        let mut authority = projection_authority(true).expect("authority");
        assert!(
            reserve(&mut authority, true).is_err(),
            "a reservation while a run is in flight was answered"
        );
        assert_eq!(authority.state().starter_continuation_chain, 0);
        for n in 1..=8 {
            assert_eq!(
                reserve(&mut authority, false).ok(),
                Some(true),
                "reservation {n} below the bound"
            );
            assert_eq!(authority.state().starter_continuation_chain, n);
        }
        assert_eq!(
            reserve(&mut authority, false).ok(),
            Some(false),
            "the ninth reservation is withheld"
        );
        assert_eq!(
            reserve(&mut authority, true).ok(),
            Some(false),
            "at the bound the answer does not depend on a run in flight"
        );
        assert_eq!(authority.state().starter_continuation_chain, 8);

        // A wake that committed no new delivery gives its place back: the
        // chain goes down by one, and a chain already at zero (a prompt
        // restarted it in between) stays there. A given-back place can be
        // taken again.
        let release = |authority: &mut mm_dsl::MeerkatMachineAuthority| {
            mm_dsl::MeerkatMachineMutator::apply(
                authority,
                mm_dsl::MeerkatMachineInput::ReleaseStarterJobEndedTurn,
            )
            .map(|_| ())
        };
        let mut given_back = projection_authority(true).expect("authority");
        assert_eq!(reserve(&mut given_back, false).ok(), Some(true));
        assert_eq!(reserve(&mut given_back, false).ok(), Some(true));
        assert_eq!(given_back.state().starter_continuation_chain, 2);
        assert!(release(&mut given_back).is_ok());
        assert_eq!(given_back.state().starter_continuation_chain, 1);
        assert!(release(&mut given_back).is_ok());
        assert!(
            release(&mut given_back).is_ok(),
            "a release at zero was refused"
        );
        assert_eq!(given_back.state().starter_continuation_chain, 0);
        for n in 1..=8 {
            assert_eq!(reserve(&mut given_back, false).ok(), Some(true));
            assert_eq!(given_back.state().starter_continuation_chain, n);
        }
        assert_eq!(reserve(&mut given_back, false).ok(), Some(false));
        // At the bound a place given back is one more wake's place.
        assert!(release(&mut authority).is_ok());
        assert_eq!(authority.state().starter_continuation_chain, 7);
        assert_eq!(reserve(&mut authority, false).ok(), Some(true));
        assert_eq!(authority.state().starter_continuation_chain, 8);

        // The chain is one chain: a job-end continuation after eight
        // reservations is withheld too.
        let withheld = generated_admission_projection_on(
            &mut authority,
            "starter-after-reservations".to_string(),
            InputKind::Continuation,
            Some(mm_dsl::InputLane::Queue),
            mm_dsl::AdmissionContinuationKind::StarterJobEnded,
            mm_dsl::AdmissionTurnAppendShape::Untyped,
            true,
        )
        .expect("the continuation is admitted without a turn of its own");
        assert_eq!(
            withheld.runtime_semantics.execution_kind,
            meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending
        );
    }

    /// The job-end turn is a turn of its own only while no turn is active.
    /// Below the bound with a run in flight, or with an active turn boundary,
    /// no arm admits it: the feed wake keeps the completion and asks again.
    #[test]
    fn a_starter_job_ended_turn_is_refused_while_a_turn_is_active() {
        use mm_dsl::{AdmissionContinuationKind, AdmissionTurnAppendShape, InputLane};
        let resolve = |authority: &mut mm_dsl::MeerkatMachineAuthority,
                       runtime_running: bool,
                       active_turn_boundary_available: bool| {
            mm_dsl::MeerkatMachineMutator::apply(
                authority,
                mm_dsl::MeerkatMachineInput::ResolveAdmissionPlan {
                    authority_binding: None,
                    authority_batch_key: None,
                    input_id: "starter".to_string(),
                    input_kind: mm_dsl::AdmissionInputKind::Continuation,
                    requested_lane: Some(InputLane::Queue),
                    continuation_kind: AdmissionContinuationKind::StarterJobEnded,
                    turn_append_shape: AdmissionTurnAppendShape::Untyped,
                    silent_intent_match: false,
                    existing_superseded_input_id: None,
                    runtime_running,
                    active_turn_boundary_available,
                    without_wake: false,
                },
            )
            .map(|_| ())
        };
        assert!(
            resolve(
                &mut projection_authority(true).expect("authority"),
                false,
                false
            )
            .is_ok(),
            "idle with no active turn boundary: admitted"
        );
        assert!(
            resolve(
                &mut projection_authority(false).expect("authority"),
                true,
                false
            )
            .is_err(),
            "a run in flight: refused"
        );
        assert!(
            resolve(
                &mut projection_authority(true).expect("authority"),
                false,
                true
            )
            .is_err(),
            "an active turn boundary: refused"
        );
    }

    /// Every kind still resolves its per-kind policy projection.
    #[test]
    fn every_kind_resolves_its_policy_projection() {
        for kind in [
            InputKind::Prompt,
            InputKind::PeerMessage,
            InputKind::PeerRequest,
            InputKind::PeerResponseProgress,
            InputKind::PeerResponseTerminal,
            InputKind::FlowStep,
            InputKind::ExternalEvent,
            InputKind::Continuation,
            InputKind::Operation,
        ] {
            for runtime_idle in [true, false] {
                assert!(
                    DefaultPolicyTable::try_resolve_by_kind(KindId::new(kind), runtime_idle)
                        .is_ok(),
                    "{kind:?} (idle {runtime_idle})"
                );
            }
        }
    }
}
