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

    /// What the told-through classification answers: where the asking run
    /// lists job ends from, and the sequence above which an end has been
    /// placed in no request.
    fn told_through(authority: &mut mm_dsl::MeerkatMachineAuthority, run: &RunId) -> (u64, u64) {
        mm_dsl::MeerkatMachineMutator::apply(
            authority,
            mm_dsl::MeerkatMachineInput::ClassifyAgentCompletionToldThrough {
                run_id: mm_dsl::RunId::from_domain(run),
            },
        )
        .expect("the classification is answered")
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::AgentCompletionToldThrough {
                cursor,
                first_told_after,
            } => Some((cursor, first_told_after)),
            _ => None,
        })
        .expect("the classification emits its answer")
    }

    /// A boundary of `run` carries the ends through `cursor`: the carried
    /// cursor the machine answers.
    fn carry(authority: &mut mm_dsl::MeerkatMachineAuthority, run: &RunId, cursor: u64) -> u64 {
        mm_dsl::MeerkatMachineMutator::apply(
            authority,
            mm_dsl::MeerkatMachineInput::CarryAgentCompletionCursor {
                run_id: mm_dsl::RunId::from_domain(run),
                cursor,
            },
        )
        .expect("the carry is taken")
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::AgentCompletionCursorCarried { cursor } => Some(cursor),
            _ => None,
        })
        .expect("the carry emits the carried cursor")
    }

    /// `run` commits as completed: the applied cursor the machine answers
    /// when that run carried, and none when it moved no cursor.
    fn commit_carried(authority: &mut mm_dsl::MeerkatMachineAuthority, run: &RunId) -> Option<u64> {
        let effects = mm_dsl::MeerkatMachineMutator::apply(
            authority,
            mm_dsl::MeerkatMachineInput::CommitAgentCarriedCompletions {
                run_id: mm_dsl::RunId::from_domain(run),
            },
        )
        .expect("the commit is answered")
        .into_effects();
        assert!(
            effects.len() <= 1,
            "a commit emits the advanced cursor or nothing: {effects:?}"
        );
        effects.into_iter().find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::AgentCompletionCursorAdvanced { cursor } => Some(cursor),
            _ => None,
        })
    }

    /// Whether an end is carried and taken by no completed run, as the
    /// machine answers the empty-resume verdict's question. The question is
    /// read-only: it emits its one answer and moves neither cursor nor the
    /// carrying run.
    fn carry_outstanding(authority: &mut mm_dsl::MeerkatMachineAuthority) -> bool {
        let members = |authority: &mm_dsl::MeerkatMachineAuthority| {
            let state = authority.state();
            (
                state.completion_agent_applied_cursor,
                state.completion_agent_carried_cursor,
                state.completion_agent_carried_run.clone(),
            )
        };
        let before = members(authority);
        let effects = mm_dsl::MeerkatMachineMutator::apply(
            authority,
            mm_dsl::MeerkatMachineInput::ClassifyAgentCompletionCarryOutstanding,
        )
        .expect("the classification is answered")
        .into_effects();
        assert_eq!(
            members(authority),
            before,
            "the classification moved a cursor or the carrying run"
        );
        assert_eq!(
            effects.len(),
            1,
            "the classification emits one answer: {effects:?}"
        );
        effects
            .into_iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::AgentCompletionCarryOutstandingClassified {
                    outstanding,
                } => Some(outstanding),
                _ => None,
            })
            .expect("the classification emits its answer")
    }

    /// A job end is carried by the run whose boundary placed it in a
    /// request. That run has been told through its carry, so it lists each
    /// end once. Every other run lists from the applied cursor, which a
    /// carry does not move: it is told each end no completed run has taken.
    /// A carry never lowers the carried cursor, and another run's carry
    /// takes the uncommitted carry over. The same in an idle registration
    /// and in one with a run in flight.
    #[test]
    fn the_told_through_answer_is_the_carry_only_for_the_run_that_carries() {
        for runtime_idle in [true, false] {
            let mut authority = projection_authority(runtime_idle).expect("authority");
            let first = RunId::new();
            let second = RunId::new();
            assert_eq!(told_through(&mut authority, &first), (0, 0));

            assert_eq!(carry(&mut authority, &first, 5), 5);
            assert_eq!(
                told_through(&mut authority, &first),
                (5, 5),
                "the run that carries lists from its carry"
            );
            assert_eq!(
                told_through(&mut authority, &second),
                (0, 5),
                "another run lists from the applied cursor and is told the ends again"
            );
            assert_eq!(authority.state().completion_agent_applied_cursor, 0);

            assert_eq!(
                carry(&mut authority, &first, 3),
                5,
                "a carry never lowers the carried cursor"
            );
            assert_eq!(carry(&mut authority, &first, 7), 7);
            assert_eq!(told_through(&mut authority, &first), (7, 7));
            assert_eq!(told_through(&mut authority, &second), (0, 7));

            // The first run never commits. The second run's carry takes
            // the carry over: the first run no longer carries.
            assert_eq!(carry(&mut authority, &second, 7), 7);
            assert_eq!(told_through(&mut authority, &second), (7, 7));
            assert_eq!(told_through(&mut authority, &first), (0, 7));
            assert_eq!(
                authority.state().completion_agent_carried_run,
                Some(mm_dsl::RunId::from_domain(&second))
            );
            assert_eq!(
                authority.state().completion_agent_applied_cursor,
                0,
                "no carry takes an end (idle {runtime_idle})"
            );
        }
    }

    /// Only the run that carries takes: its commit raises the applied cursor
    /// to the carried cursor and closes the carry. A commit of another run,
    /// a commit with nothing carried and a repeated commit move no cursor
    /// and emit nothing.
    #[test]
    fn a_commit_for_another_run_moves_no_cursor() {
        let mut authority = projection_authority(true).expect("authority");
        let carrying = RunId::new();
        let other = RunId::new();
        assert_eq!(
            commit_carried(&mut authority, &other),
            None,
            "nothing carried"
        );

        assert_eq!(carry(&mut authority, &carrying, 5), 5);
        assert_eq!(commit_carried(&mut authority, &other), None);
        assert_eq!(authority.state().completion_agent_applied_cursor, 0);
        assert_eq!(
            authority.state().completion_agent_carried_run,
            Some(mm_dsl::RunId::from_domain(&carrying)),
            "another run's commit leaves the carry open"
        );
        assert_eq!(told_through(&mut authority, &other), (0, 5));

        assert_eq!(commit_carried(&mut authority, &carrying), Some(5));
        assert_eq!(authority.state().completion_agent_applied_cursor, 5);
        assert_eq!(authority.state().completion_agent_carried_run, None);
        assert_eq!(told_through(&mut authority, &other), (5, 5));
        assert_eq!(told_through(&mut authority, &carrying), (5, 5));

        assert_eq!(
            commit_carried(&mut authority, &carrying),
            None,
            "a repeated commit finds nothing carried"
        );
        assert_eq!(authority.state().completion_agent_applied_cursor, 5);
    }

    /// An end a boundary placed in a request is owed to the next run until
    /// a completed run takes it: the empty-resume verdict keeps the
    /// registration that long. Nothing carried owes nothing; a carry owes;
    /// another run's commit takes nothing and the end stays owed; the take
    /// over by a later run keeps it owed; the carrying run's commit settles
    /// it; and the direct advance through the carried cursor settles it
    /// too. The same in an idle registration and in one with a run in
    /// flight.
    #[test]
    fn a_carried_end_is_outstanding_until_a_completed_run_takes_it() {
        for runtime_idle in [true, false] {
            let mut authority = projection_authority(runtime_idle).expect("authority");
            let carrying = RunId::new();
            let other = RunId::new();
            assert!(
                !carry_outstanding(&mut authority),
                "nothing carried owes nothing (idle {runtime_idle})"
            );

            assert_eq!(carry(&mut authority, &carrying, 5), 5);
            assert!(
                carry_outstanding(&mut authority),
                "an end carried and not taken is owed (idle {runtime_idle})"
            );
            assert_eq!(commit_carried(&mut authority, &other), None);
            assert!(
                carry_outstanding(&mut authority),
                "another run's commit takes nothing"
            );
            assert_eq!(carry(&mut authority, &other, 5), 5);
            assert!(
                carry_outstanding(&mut authority),
                "the run that takes the carry over has not committed"
            );
            assert_eq!(commit_carried(&mut authority, &other), Some(5));
            assert!(
                !carry_outstanding(&mut authority),
                "the carrying run's completed commit settles the end"
            );

            // A later end, carried and then passed by the direct advance.
            assert_eq!(carry(&mut authority, &carrying, 7), 7);
            assert!(carry_outstanding(&mut authority));
            mm_dsl::MeerkatMachineMutator::apply(
                &mut authority,
                mm_dsl::MeerkatMachineInput::AdvanceAgentCompletionCursor { cursor: 7 },
            )
            .expect("the direct advance is taken");
            assert!(
                !carry_outstanding(&mut authority),
                "an applied cursor at the carried cursor owes nothing"
            );
        }
    }

    /// The verdict one empty-resume input answers for a session-owned
    /// registration. The verdict is pure: the machine's state after the
    /// input is its state before.
    fn empty_resume_verdict(
        authority: &mut mm_dsl::MeerkatMachineAuthority,
        input: mm_dsl::MeerkatMachineInput,
    ) -> mm_dsl::EmptyResumeRetirementVerdict {
        assert_eq!(
            authority.state().residency_owner,
            mm_dsl::SessionResidencyOwner::Session,
            "the row's registration is session-owned"
        );
        let before = authority.state().clone();
        let effects = mm_dsl::MeerkatMachineMutator::apply(authority, input)
            .expect("the verdict is answered")
            .into_effects();
        assert_eq!(
            authority.state(),
            &before,
            "the verdict wrote machine state"
        );
        assert_eq!(
            effects.len(),
            1,
            "the verdict emits one answer: {effects:?}"
        );
        effects
            .into_iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::EmptyResumeRetirementResolved { verdict } => {
                    Some(verdict)
                }
                _ => None,
            })
            .expect("the verdict emits its answer")
    }

    /// The released empty-resume input with nothing queued.
    fn released_empty_resume() -> mm_dsl::MeerkatMachineInput {
        mm_dsl::MeerkatMachineInput::ResolveEmptyResumeRetirement {
            queued_input_present: false,
        }
    }

    /// A job end that a run carried and no completed run took keeps a
    /// session-owned registration serving by an input of its own. The three
    /// verdicts side by side, on one registration with nothing queued: the
    /// released input retires it; the carried end's input keeps it serving;
    /// the released input retires it again, so the keep input left nothing
    /// behind. No verdict writes machine state. The same in an idle
    /// registration and in one with a run in flight.
    #[test]
    fn an_empty_resume_keeps_serving_while_a_carried_job_end_is_taken_by_no_completed_run() {
        for runtime_idle in [true, false] {
            let mut authority = projection_authority(runtime_idle).expect("authority");
            assert_eq!(
                empty_resume_verdict(&mut authority, released_empty_resume()),
                mm_dsl::EmptyResumeRetirementVerdict::Retire,
                "idle {runtime_idle}: the released input retires"
            );
            assert_eq!(
                empty_resume_verdict(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::KeepEmptyResumeForCarriedJobEnd,
                ),
                mm_dsl::EmptyResumeRetirementVerdict::KeepServing,
                "idle {runtime_idle}: the carried end's input keeps serving"
            );
            assert_eq!(
                empty_resume_verdict(&mut authority, released_empty_resume()),
                mm_dsl::EmptyResumeRetirementVerdict::Retire,
                "idle {runtime_idle}: the released input retires again"
            );
        }
    }

    /// The carried end's input reads no carry: whether an end is outstanding
    /// is the classification's answer (`carry_outstanding`), and the input
    /// keeps serving with an end carried and untaken and after a completed
    /// run took it. The released input retires in both, so nothing but the
    /// choice of input keeps the registration.
    #[test]
    fn the_carried_ends_keep_input_answers_the_same_whatever_is_carried() {
        for runtime_idle in [true, false] {
            let mut authority = projection_authority(runtime_idle).expect("authority");
            let carrying = RunId::new();
            assert_eq!(carry(&mut authority, &carrying, 5), 5);
            assert!(carry_outstanding(&mut authority));
            assert_eq!(
                empty_resume_verdict(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::KeepEmptyResumeForCarriedJobEnd,
                ),
                mm_dsl::EmptyResumeRetirementVerdict::KeepServing,
                "idle {runtime_idle}: an end carried and untaken"
            );
            assert_eq!(
                empty_resume_verdict(&mut authority, released_empty_resume()),
                mm_dsl::EmptyResumeRetirementVerdict::Retire,
                "idle {runtime_idle}: the released input reads no carry either"
            );
            assert_eq!(commit_carried(&mut authority, &carrying), Some(5));
            assert!(!carry_outstanding(&mut authority));
            assert_eq!(
                empty_resume_verdict(
                    &mut authority,
                    mm_dsl::MeerkatMachineInput::KeepEmptyResumeForCarriedJobEnd,
                ),
                mm_dsl::EmptyResumeRetirementVerdict::KeepServing,
                "idle {runtime_idle}: the end taken"
            );
        }
    }

    /// The two keep inputs beside each other on one registration: each fact
    /// has an input of its own, neither reads the other, and after both the
    /// released input still retires.
    #[test]
    fn the_two_keep_inputs_of_an_empty_resume_answer_beside_each_other() {
        for runtime_idle in [true, false] {
            let mut authority = projection_authority(runtime_idle).expect("authority");
            for input in [
                mm_dsl::MeerkatMachineInput::KeepEmptyResumeForStarterJob,
                mm_dsl::MeerkatMachineInput::KeepEmptyResumeForCarriedJobEnd,
                mm_dsl::MeerkatMachineInput::KeepEmptyResumeForStarterJob,
            ] {
                assert_eq!(
                    empty_resume_verdict(&mut authority, input),
                    mm_dsl::EmptyResumeRetirementVerdict::KeepServing,
                    "idle {runtime_idle}"
                );
            }
            assert_eq!(
                empty_resume_verdict(&mut authority, released_empty_resume()),
                mm_dsl::EmptyResumeRetirementVerdict::Retire,
                "idle {runtime_idle}: the released input retires after both"
            );
        }
    }

    /// No input lowers the applied cursor or the carried cursor, and the
    /// told-through answer never lists below what completed runs have taken:
    /// every sequence of four inputs out of the direct advance, the recovery
    /// of stored cursors, the carry and the commit, for two runs and three
    /// cursor values, checked after each input. After each input the
    /// classification's `first_told_after` is the larger of the two cursors,
    /// the carrying run lists from it and every other run from the applied
    /// cursor.
    #[test]
    fn no_input_lowers_the_applied_cursor() {
        #[derive(Clone, Copy, Debug)]
        enum Step {
            Advance(u64),
            Recover(u64),
            Carry(usize, u64),
            Commit(usize),
        }
        let runs = [RunId::new(), RunId::new()];
        let mut steps = Vec::new();
        for cursor in 1..=3 {
            steps.push(Step::Advance(cursor));
            steps.push(Step::Recover(cursor));
            for run in 0..runs.len() {
                steps.push(Step::Carry(run, cursor));
            }
        }
        for run in 0..runs.len() {
            steps.push(Step::Commit(run));
        }

        fn walk(
            authority: &mut mm_dsl::MeerkatMachineAuthority,
            runs: &[RunId; 2],
            steps: &[Step],
            path: &mut Vec<Step>,
            depth: usize,
            visited: &mut usize,
        ) {
            if depth == 0 {
                return;
            }
            for step in steps {
                let before = authority.snapshot();
                let applied_before = authority.state().completion_agent_applied_cursor;
                let carried_before = authority.state().completion_agent_carried_cursor;
                path.push(*step);
                match *step {
                    Step::Advance(cursor) => {
                        mm_dsl::MeerkatMachineMutator::apply(
                            authority,
                            mm_dsl::MeerkatMachineInput::AdvanceAgentCompletionCursor { cursor },
                        )
                        .expect("the direct advance is taken");
                    }
                    Step::Recover(cursor) => {
                        mm_dsl::MeerkatMachineMutator::apply(
                            authority,
                            mm_dsl::MeerkatMachineInput::RecoverCompletionConsumerCursors {
                                agent_applied_cursor: cursor,
                                runtime_observed_cursor: 0,
                                runtime_injected_cursor: 0,
                            },
                        )
                        .expect("the recovery is taken");
                    }
                    Step::Carry(run, cursor) => {
                        carry(authority, &runs[run], cursor);
                    }
                    Step::Commit(run) => {
                        commit_carried(authority, &runs[run]);
                    }
                }
                *visited += 1;
                let applied = authority.state().completion_agent_applied_cursor;
                let carried = authority.state().completion_agent_carried_cursor;
                assert!(
                    applied >= applied_before,
                    "the applied cursor fell from {applied_before} to {applied} after {path:?}"
                );
                assert!(
                    carried >= carried_before,
                    "the carried cursor fell from {carried_before} to {carried} after {path:?}"
                );
                let carried_run = authority.state().completion_agent_carried_run.clone();
                for run in runs {
                    let (cursor, first_told_after) = told_through(authority, run);
                    assert_eq!(
                        first_told_after,
                        applied.max(carried),
                        "the first-told mark after {path:?}"
                    );
                    let expected = if carried_run == Some(mm_dsl::RunId::from_domain(run)) {
                        applied.max(carried)
                    } else {
                        applied
                    };
                    assert_eq!(cursor, expected, "where a run lists from after {path:?}");
                }
                let outstanding = carry_outstanding(authority);
                assert_eq!(
                    outstanding,
                    carried > applied,
                    "whether a carried end is owed after {path:?}"
                );
                assert!(
                    !outstanding || carried_run.is_some(),
                    "an owed end names no carrying run after {path:?}"
                );
                walk(authority, runs, steps, path, depth - 1, visited);
                path.pop();
                authority.restore_snapshot(before);
            }
        }

        let mut authority = projection_authority(true).expect("authority");
        let mut visited = 0;
        walk(
            &mut authority,
            &runs,
            &steps,
            &mut Vec::new(),
            4,
            &mut visited,
        );
        let per_step = steps.len();
        assert_eq!(
            visited,
            per_step + per_step.pow(2) + per_step.pow(3) + per_step.pow(4),
            "every sequence of up to four inputs was walked"
        );
    }
}
