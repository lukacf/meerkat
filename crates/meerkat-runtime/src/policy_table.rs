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
    // machine emits. No shell-side reclassification or override. A job-end
    // continuation is asked as `ResolveStarterJobEndAdmissionPlan`.
    generated_admission_projection(
        input.id().to_string(),
        input.kind(),
        input.handling_mode().map(mm_dsl::InputLane::from),
        mm_dsl::AdmissionContinuationKind::from(input.continuation_kind()),
        input.is_starter_job_end(),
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
        false,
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
    starter_job_end: bool,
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
        starter_job_end,
        turn_append_shape,
        runtime_idle,
    )
}

/// Resolve one admission on `authority`, which keeps what the machine wrote
/// for it: the counted facts of later admissions build on earlier ones.
#[allow(clippy::too_many_arguments)]
fn generated_admission_projection_on(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    input_id: String,
    input_kind: InputKind,
    requested_lane: Option<mm_dsl::InputLane>,
    continuation_kind: mm_dsl::AdmissionContinuationKind,
    starter_job_end: bool,
    turn_append_shape: mm_dsl::AdmissionTurnAppendShape,
    runtime_idle: bool,
) -> Result<GeneratedAdmissionProjection, String> {
    // A job-end continuation's plan is asked as its own input; the shell
    // reports only that the input is one, read from its typed turn append.
    let question = if starter_job_end {
        mm_dsl::MeerkatMachineInput::ResolveStarterJobEndAdmissionPlan {
            authority_binding: None,
            authority_batch_key: None,
            input_id: input_id.clone(),
            existing_superseded_input_id: None,
            runtime_running: !runtime_idle,
            active_turn_boundary_available: false,
            without_wake: false,
        }
    } else {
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
        }
    };
    let transition = mm_dsl::MeerkatMachineMutator::apply(authority, question).map_err(|err| {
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
                false,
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
        // no lane. `starter_job_end` is what the shell reads from a job-end
        // continuation's typed turn append: its plan is asked as
        // `ResolveStarterJobEndAdmissionPlan`.
        fn admit(
            authority: &mut mm_dsl::MeerkatMachineAuthority,
            name: &str,
            kind: InputKind,
            starter_job_end: bool,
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
                match (kind, starter_job_end) {
                    (InputKind::Continuation, true) => Some(InputLane::Queue),
                    (InputKind::Continuation, false) => Some(InputLane::Steer),
                    _ => None,
                },
                AdmissionContinuationKind::Ordinary,
                starter_job_end,
                shape,
                runtime_idle,
            )
        }
        let starter = |authority: &mut mm_dsl::MeerkatMachineAuthority, name: &str| {
            admit(authority, name, InputKind::Continuation, true, true)
                .unwrap_or_else(|error| panic!("{name} was refused: {error}"))
        };
        let ordinary_wake = |runtime_idle: bool| {
            admit(
                &mut projection_authority(runtime_idle).expect("authority"),
                "ordinary",
                InputKind::Continuation,
                false,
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
                admit(&mut authority, &format!("{name}-{n}"), kind, false, true)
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
                        AdmissionContinuationKind::Ordinary,
                        true,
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
    /// and then settled. Reserved and settled as committed it takes one
    /// place of the chain: eight in a row, then nothing is handed over. With
    /// a run in flight below the bound no arm answers, so the wake keeps the
    /// completion and asks again. A reserved turn counts in the same chain
    /// as an admitted job-end continuation.
    ///
    /// The reservation is OPEN until its settle, and a settle names the
    /// reservation's serial. A settle that did not commit gives back that
    /// one place and no other. A settle with no open reservation, a
    /// repeated settle and a late settle of an earlier reservation are
    /// refused by the machine, so no settle takes back the place of a turn
    /// that ran. A reservation its wake never settled stays counted, and
    /// the next reserve counts a new place. A content input's reset keeps
    /// the place of a reservation that is open. So at every state the chain
    /// is the job-end turns since the last reset plus the open place, and
    /// there is no ninth job-end turn before a content reset.
    #[test]
    fn a_job_end_turn_for_the_carrier_is_reserved_under_the_same_bound_and_idle_rule() {
        // `Some(serial)`: reserved. `None`: withheld at the bound.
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
                            reservation,
                        } => Some(reserved.then_some(reservation)),
                        _ => None,
                    })
                    .expect("the reservation answers")
            })
        };
        let settle =
            |authority: &mut mm_dsl::MeerkatMachineAuthority, reservation: u64, committed: bool| {
                mm_dsl::MeerkatMachineMutator::apply(
                    authority,
                    mm_dsl::MeerkatMachineInput::SettleStarterJobEndedTurnReservation {
                        reservation,
                        committed,
                    },
                )
                .map(|_| ())
            };
        fn reserved<E: std::fmt::Debug>(answer: Result<Option<u64>, E>, what: &str) -> u64 {
            match answer {
                Ok(Some(reservation)) => reservation,
                Ok(None) => panic!("{what}: the reservation was withheld"),
                Err(error) => panic!("{what}: the reservation was refused: {error:?}"),
            }
        }
        // One job-end turn admitted as the continuation: `true` when it is
        // a turn of its own, `false` when it is withheld at the bound.
        let continuation_turn = |authority: &mut mm_dsl::MeerkatMachineAuthority, name: &str| {
            generated_admission_projection_on(
                authority,
                name.to_string(),
                InputKind::Continuation,
                Some(mm_dsl::InputLane::Queue),
                mm_dsl::AdmissionContinuationKind::Ordinary,
                true,
                mm_dsl::AdmissionTurnAppendShape::Untyped,
                true,
            )
            .unwrap_or_else(|error| panic!("{name} was refused: {error}"))
            .runtime_semantics
            .execution_kind
                == meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn
        };
        // A prompt of the operator is admitted and restarts the chain.
        let content_reset = |authority: &mut mm_dsl::MeerkatMachineAuthority, name: &str| {
            generated_admission_projection_on(
                authority,
                name.to_string(),
                InputKind::Prompt,
                None,
                mm_dsl::AdmissionContinuationKind::Ordinary,
                false,
                mm_dsl::AdmissionTurnAppendShape::FollowUpOnly,
                true,
            )
            .unwrap_or_else(|error| panic!("{name} was refused: {error}"));
            mm_dsl::MeerkatMachineMutator::apply(
                authority,
                mm_dsl::MeerkatMachineInput::ResetStarterContinuationChain {
                    input_id: name.to_string(),
                    input_kind: mm_dsl::AdmissionInputKind::Prompt,
                    input_origin: mm_dsl::AdmissionInputOriginKind::Operator,
                },
            )
            .unwrap_or_else(|error| panic!("the reset by {name} was refused: {error:?}"));
        };

        let mut authority = projection_authority(true).expect("authority");
        assert!(
            reserve(&mut authority, true).is_err(),
            "a reservation while a run is in flight was answered"
        );
        assert_eq!(authority.state().starter_continuation_chain, 0);
        assert!(
            settle(&mut authority, 0, false).is_err() && settle(&mut authority, 0, true).is_err(),
            "a settle with no open reservation was taken"
        );
        // Eight governed turns: each reserved, then settled as committed.
        // A wake that committed nothing may come anywhere between them: it
        // takes a place and gives exactly that place back.
        for n in 1..=8 {
            let gave_back = reserved(
                reserve(&mut authority, false),
                "a wake that commits nothing",
            );
            assert!(settle(&mut authority, gave_back, false).is_ok());
            assert_eq!(
                authority.state().starter_continuation_chain,
                n - 1,
                "a wake that committed nothing kept a place"
            );
            assert!(
                settle(&mut authority, gave_back, false).is_err(),
                "a repeated settle took back the place of a turn that ran"
            );
            let kept = reserved(
                reserve(&mut authority, false),
                "a reservation below the bound",
            );
            assert!(authority.state().starter_turn_reservation_open);
            assert!(
                settle(&mut authority, gave_back, false).is_err(),
                "a late settle of an earlier reservation closed a later one"
            );
            assert!(settle(&mut authority, kept, true).is_ok());
            assert!(!authority.state().starter_turn_reservation_open);
            assert_eq!(authority.state().starter_continuation_chain, n);
            assert!(
                settle(&mut authority, kept, false).is_err(),
                "a repeated settle gave back a kept place"
            );
        }
        assert_eq!(
            reserve(&mut authority, false).ok(),
            Some(None),
            "the ninth reservation is withheld"
        );
        assert_eq!(
            reserve(&mut authority, true).ok(),
            Some(None),
            "at the bound the answer does not depend on a run in flight"
        );
        // At the bound nothing is open: no settle, for any serial this
        // machine ever answered, makes room for a ninth turn.
        for serial in 0..=authority.state().starter_turn_reservation_serial + 1 {
            assert!(settle(&mut authority, serial, false).is_err());
            assert!(settle(&mut authority, serial, true).is_err());
        }
        assert_eq!(authority.state().starter_continuation_chain, 8);
        assert_eq!(reserve(&mut authority, false).ok(), Some(None));
        // The chain is one chain: a job-end continuation after eight
        // reservations is withheld too.
        assert!(!continuation_turn(
            &mut authority,
            "starter-after-reservations"
        ));

        // A wake that ended before it settled does not block the next
        // reservation: the next reserve counts a NEW place, because the
        // machine cannot know whether that wake committed, and the earlier
        // reservation can no longer be settled, before or after the later
        // wake commits. Its place stays counted: it frees nothing.
        let mut unsettled = projection_authority(true).expect("authority");
        let died = reserved(
            reserve(&mut unsettled, false),
            "the wake that ends unsettled",
        );
        assert_eq!(unsettled.state().starter_continuation_chain, 1);
        let later = reserved(reserve(&mut unsettled, false), "the wake after it");
        assert_ne!(died, later);
        assert_eq!(
            unsettled.state().starter_continuation_chain,
            2,
            "the unsettled reservation's place is still counted"
        );
        assert!(
            settle(&mut unsettled, died, false).is_err(),
            "a late settle closed the later wake's open reservation"
        );
        assert!(unsettled.state().starter_turn_reservation_open);
        assert!(settle(&mut unsettled, later, true).is_ok());
        assert!(
            settle(&mut unsettled, died, false).is_err(),
            "a late settle took back a counted place"
        );
        assert_eq!(unsettled.state().starter_continuation_chain, 2);
        // With the eighth place left open by a wake that never settled,
        // the next reserve is withheld; that wake's own settle still gives
        // its place back.
        for _ in 3..=7 {
            let kept = reserved(reserve(&mut unsettled, false), "below the bound");
            assert!(settle(&mut unsettled, kept, true).is_ok());
        }
        let eighth = reserved(reserve(&mut unsettled, false), "the eighth place");
        assert_eq!(unsettled.state().starter_continuation_chain, 8);
        assert_eq!(reserve(&mut unsettled, false).ok(), Some(None));
        assert!(settle(&mut unsettled, eighth, false).is_ok());
        assert_eq!(unsettled.state().starter_continuation_chain, 7);

        // Eight reservations in a row that no wake settled withhold the
        // ninth: each stays counted. A content reset restores the places,
        // all but the one of the reservation that is still open, which the
        // reset after that restores once nothing is open.
        let mut never_settled = projection_authority(true).expect("authority");
        for n in 1..=8 {
            reserved(
                reserve(&mut never_settled, false),
                "a wake that never settles",
            );
            assert_eq!(never_settled.state().starter_continuation_chain, n);
        }
        assert_eq!(
            reserve(&mut never_settled, false).ok(),
            Some(None),
            "a ninth reservation after eight unsettled ones"
        );
        content_reset(&mut never_settled, "prompt-after-unsettled-wakes");
        assert_eq!(never_settled.state().starter_continuation_chain, 1);
        for _ in 2..=8 {
            let kept = reserved(reserve(&mut never_settled, false), "after the reset");
            assert!(settle(&mut never_settled, kept, true).is_ok());
        }
        assert_eq!(never_settled.state().starter_continuation_chain, 8);
        assert_eq!(reserve(&mut never_settled, false).ok(), Some(None));
        content_reset(&mut never_settled, "prompt-with-nothing-open");
        assert_eq!(never_settled.state().starter_continuation_chain, 0);

        // A content reset while a reservation is open keeps that place:
        // the chain restarts at one. Then a turn that runs after the reset
        // is not freed by the open reservation's not-committed settle, and
        // eight job-end turns after the reset are the bound.
        let mut reset_then_released = projection_authority(true).expect("authority");
        let open = reserved(
            reserve(&mut reset_then_released, false),
            "open across a reset",
        );
        content_reset(&mut reset_then_released, "prompt-while-open");
        assert_eq!(
            reset_then_released.state().starter_continuation_chain,
            1,
            "the reset dropped the open reservation's place"
        );
        assert!(continuation_turn(
            &mut reset_then_released,
            "turn-after-the-reset"
        ));
        assert_eq!(reset_then_released.state().starter_continuation_chain, 2);
        assert!(settle(&mut reset_then_released, open, false).is_ok());
        assert_eq!(
            reset_then_released.state().starter_continuation_chain,
            1,
            "the settle took back more than the open place"
        );
        for n in 2..=8 {
            assert!(
                continuation_turn(
                    &mut reset_then_released,
                    &format!("turn-{n}-after-the-reset")
                ),
                "job-end turn {n} after the reset was withheld"
            );
        }
        assert!(
            !continuation_turn(&mut reset_then_released, "ninth-after-the-reset"),
            "a ninth job-end turn ran with no content reset before it"
        );

        // Reserve, content reset, settle not committed, with no turn in
        // between: the chain is back at zero, and eight job-end turns fit.
        let mut reset_then_given_back = projection_authority(true).expect("authority");
        let open = reserved(
            reserve(&mut reset_then_given_back, false),
            "open across a reset",
        );
        content_reset(&mut reset_then_given_back, "prompt-while-open");
        assert_eq!(reset_then_given_back.state().starter_continuation_chain, 1);
        assert!(settle(&mut reset_then_given_back, open, false).is_ok());
        assert_eq!(reset_then_given_back.state().starter_continuation_chain, 0);
        assert!(!reset_then_given_back.state().starter_turn_reservation_open);
        for n in 1..=8 {
            assert!(
                continuation_turn(
                    &mut reset_then_given_back,
                    &format!("turn-{n}-after-the-reset")
                ),
                "job-end turn {n} after the reset was withheld"
            );
        }
        assert!(!continuation_turn(
            &mut reset_then_given_back,
            "ninth-after-the-reset"
        ));

        // The same with the open reservation settled as committed: its
        // turn is the first job-end turn after the reset, and seven more
        // fit.
        let mut reset_then_kept = projection_authority(true).expect("authority");
        let open = reserved(reserve(&mut reset_then_kept, false), "open across a reset");
        content_reset(&mut reset_then_kept, "prompt-while-open");
        assert!(settle(&mut reset_then_kept, open, true).is_ok());
        assert_eq!(reset_then_kept.state().starter_continuation_chain, 1);
        for n in 2..=8 {
            assert!(
                continuation_turn(&mut reset_then_kept, &format!("turn-{n}-after-the-reset")),
                "job-end turn {n} after the reset was withheld"
            );
        }
        assert!(
            !continuation_turn(&mut reset_then_kept, "ninth-after-the-reset"),
            "a ninth job-end turn ran with no content reset before it"
        );
        // With nothing open the reset restarts the chain at zero.
        content_reset(&mut reset_then_kept, "prompt-with-nothing-open");
        assert_eq!(reset_then_kept.state().starter_continuation_chain, 0);
    }

    /// The job-end turn is a turn of its own only while no turn is active.
    /// Below the bound with a run in flight, or with an active turn boundary,
    /// no arm admits it: the feed wake keeps the completion and asks again.
    #[test]
    fn a_starter_job_ended_turn_is_refused_while_a_turn_is_active() {
        let resolve = |authority: &mut mm_dsl::MeerkatMachineAuthority,
                       runtime_running: bool,
                       active_turn_boundary_available: bool| {
            mm_dsl::MeerkatMachineMutator::apply(
                authority,
                mm_dsl::MeerkatMachineInput::ResolveStarterJobEndAdmissionPlan {
                    authority_binding: None,
                    authority_batch_key: None,
                    input_id: "starter".to_string(),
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

    /// A retired runtime is what a committed archive leaves, and the
    /// registration of the archived session can still be loaded when the end
    /// of a job its agent started lands. The retired phase has no arm for
    /// that end: neither the job-end admission nor the reservation of a
    /// governed starter's turn answers, with or without a run reported in
    /// flight or an active turn boundary, below the bound and at it. So
    /// nothing admits a turn for it, and the chain is left as it was.
    #[test]
    fn a_retired_runtime_has_no_arm_for_a_job_end_turn() {
        // Eight governed job-end turns in a row, each reserved and settled
        // as committed: the chain is at its bound.
        fn eight_turns(authority: &mut mm_dsl::MeerkatMachineAuthority) {
            for turn in 1..=8 {
                let reservation = mm_dsl::MeerkatMachineMutator::apply(
                    authority,
                    mm_dsl::MeerkatMachineInput::ReserveStarterJobEndedTurn {
                        runtime_running: false,
                    },
                )
                .unwrap_or_else(|error| panic!("turn {turn} was not reserved: {error:?}"))
                .into_effects()
                .into_iter()
                .find_map(|effect| match effect {
                    mm_dsl::MeerkatMachineEffect::StarterJobEndedTurnReservation {
                        reserved: true,
                        reservation,
                    } => Some(reservation),
                    _ => None,
                })
                .expect("a reservation below the bound");
                mm_dsl::MeerkatMachineMutator::apply(
                    authority,
                    mm_dsl::MeerkatMachineInput::SettleStarterJobEndedTurnReservation {
                        reservation,
                        committed: true,
                    },
                )
                .unwrap_or_else(|error| panic!("turn {turn} was not settled: {error:?}"));
            }
        }
        for at_the_bound in [false, true] {
            let session_id = SessionId::new();
            let mut authority =
            crate::meerkat_machine::dsl_authority::new_registered_authority_without_runtime_entry(
                &session_id,
            )
            .expect("authority");
            if at_the_bound {
                eight_turns(&mut authority);
            }
            mm_dsl::MeerkatMachineMutator::apply(
                &mut authority,
                mm_dsl::MeerkatMachineInput::Retire {
                    session_id: mm_dsl::SessionId::from_domain(&session_id),
                },
            )
            .expect("the idle runtime retires");
            assert_eq!(
                format!("{:?}", authority.state().lifecycle_phase),
                "Retired"
            );
            let chain = authority.state().starter_continuation_chain;
            assert_eq!(chain, if at_the_bound { 8 } else { 0 });
            // The contrast: the same two requests on a runtime with the same
            // chain that was not retired are answered (below the bound a
            // turn is admitted and a place reserved; at the bound each is
            // answered by its withheld arm).
            let mut live =
            crate::meerkat_machine::dsl_authority::new_registered_authority_without_runtime_entry(
                &SessionId::new(),
            )
            .expect("authority");
            if at_the_bound {
                eight_turns(&mut live);
            }
            assert_eq!(live.state().starter_continuation_chain, chain);
            assert!(
                mm_dsl::MeerkatMachineMutator::apply(
                    &mut live,
                    mm_dsl::MeerkatMachineInput::ResolveStarterJobEndAdmissionPlan {
                        authority_binding: None,
                        authority_batch_key: None,
                        input_id: "job-end-on-a-live-runtime".to_string(),
                        existing_superseded_input_id: None,
                        runtime_running: false,
                        active_turn_boundary_available: false,
                        without_wake: false,
                    },
                )
                .is_ok(),
                "contrast: a runtime that is not retired admits the job-end continuation"
            );
            assert!(
                mm_dsl::MeerkatMachineMutator::apply(
                    &mut live,
                    mm_dsl::MeerkatMachineInput::ReserveStarterJobEndedTurn {
                        runtime_running: false,
                    },
                )
                .is_ok(),
                "contrast: a runtime that is not retired answers the reservation"
            );
            for runtime_running in [false, true] {
                for active_turn_boundary_available in [false, true] {
                    for without_wake in [false, true] {
                        let admitted = mm_dsl::MeerkatMachineMutator::apply(
                            &mut authority,
                            mm_dsl::MeerkatMachineInput::ResolveStarterJobEndAdmissionPlan {
                                authority_binding: None,
                                authority_batch_key: None,
                                input_id: "job-end-after-the-archive".to_string(),
                                existing_superseded_input_id: None,
                                runtime_running,
                                active_turn_boundary_available,
                                without_wake,
                            },
                        );
                        assert!(
                            admitted.is_err(),
                            "a retired runtime admitted a job-end continuation (chain {chain}, \
                             running {runtime_running}, boundary \
                             {active_turn_boundary_available}, without wake {without_wake})"
                        );
                    }
                }
                let reserved = mm_dsl::MeerkatMachineMutator::apply(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::ReserveStarterJobEndedTurn { runtime_running },
                );
                assert!(
                    reserved.is_err(),
                    "a retired runtime answered a reservation of a job-end turn (chain {chain}, \
                     running {runtime_running})"
                );
            }
            assert_eq!(authority.state().starter_continuation_chain, chain);
            assert_eq!(
                format!("{:?}", authority.state().lifecycle_phase),
                "Retired"
            );
        }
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

    /// An empty resume of a session-owned registration with nothing queued
    /// retires it. While a job of the session's own agent is still owed its
    /// end's turn the runtime asks the other question,
    /// `KeepEmptyResumeForStarterJob`, whose one answer keeps the
    /// registration serving. Exactly one of the two is asked per verdict
    /// and neither changes the chain of job-end turns or the phase, so no
    /// reader can see a state between them. The released input keeps its
    /// one member.
    #[test]
    fn an_empty_resume_keeps_serving_while_a_job_of_the_agent_is_owed_its_end() {
        use mm_dsl::EmptyResumeRetirementVerdict as Verdict;
        fn verdict(
            authority: &mut mm_dsl::MeerkatMachineAuthority,
            input: mm_dsl::MeerkatMachineInput,
        ) -> Verdict {
            mm_dsl::MeerkatMachineMutator::apply(authority, input)
                .unwrap_or_else(|error| panic!("the verdict was refused: {error:?}"))
                .into_effects()
                .into_iter()
                .find_map(|effect| match effect {
                    mm_dsl::MeerkatMachineEffect::EmptyResumeRetirementResolved { verdict } => {
                        Some(verdict)
                    }
                    _ => None,
                })
                .expect("the empty-resume verdict is emitted")
        }
        for runtime_idle in [true, false] {
            let mut authority = projection_authority(runtime_idle).expect("authority");
            let phase = authority.state().lifecycle_phase;
            let chain = authority.state().starter_continuation_chain;
            assert_eq!(
                verdict(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::ResolveEmptyResumeRetirement {
                        queued_input_present: false,
                    },
                ),
                Verdict::Retire,
                "nothing queued, session-owned: the released input retires (idle {runtime_idle})"
            );
            assert_eq!(
                verdict(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::KeepEmptyResumeForStarterJob,
                ),
                Verdict::KeepServing,
                "a job owed its end keeps the registration serving (idle {runtime_idle})"
            );
            assert_eq!(
                verdict(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::ResolveEmptyResumeRetirement {
                        queued_input_present: false,
                    },
                ),
                Verdict::Retire,
                "the question about the job left nothing behind: the released input answers as before"
            );
            assert_eq!(authority.state().lifecycle_phase, phase);
            assert_eq!(authority.state().starter_continuation_chain, chain);
        }
    }
}
