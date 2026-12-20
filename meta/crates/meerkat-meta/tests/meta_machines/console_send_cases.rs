//! A governed Console send can bind its session while a build edit is
//! draining the old registration. Exercise both generated authorities at
//! that boundary. The actor supplies the registration observation and the
//! native admission result. Neither one can be inferred from a run ending.

use super::send::{
    ConsoleSendMachineAuthority as Console, ConsoleSendMachineMutator, SendInput, SendPlan,
    SendState,
};
use meerkat_machine_schema::catalog::dsl::mob_machine::{
    AgentIdentity, AgentRuntimeId, FenceToken, Generation,
    MemberMaterializationReleaseOutcome as Release, MemberWakeCause, MobMachineAuthority as Mob,
    MobMachineEffect as Effect, MobMachineInput as Input, MobMachineMutator,
    MobMachineSignal as Signal, PeerInputClass, SessionId, SpawnPolicyRuntimeMode,
    WorkContentAttribution, WorkId, WorkOrigin,
};

fn submitted() -> Console {
    let mut send = Console::new();
    send.apply(SendInput::Reserve {
        expected_revision: 0,
    })
    .unwrap();
    send.apply(SendInput::Begin {
        expected_revision: 1,
    })
    .unwrap();
    assert_eq!(
        send.apply(SendInput::Bound {
            expected_revision: 2
        })
        .unwrap()
        .into_effects(),
        [SendPlan::RecordBinding]
    );
    send
}

#[test]
fn an_immediate_follow_up_keeps_its_one_bound_dispatch_through_build_release() {
    let mut mob = Mob::new();
    let member = AgentIdentity("desk".into());
    let runtime = AgentRuntimeId("desk:0".into());
    let session = SessionId("bound".into());
    let fence = FenceToken(7);
    let work = WorkId("follow-up".into());
    mob.apply_signal(Signal::RecoverRosterMember {
        agent_identity: member.clone(),
        agent_runtime_id: runtime.clone(),
        fence_token: fence,
        generation: Generation(0),
        profile_name: "worker".into(),
        runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
        external_addressable: true,
    })
    .unwrap();
    mob.apply_signal(Signal::RecoverMemberSessionBinding {
        agent_identity: member.clone(),
        agent_runtime_id: runtime.clone(),
        bridge_session_id: session.clone(),
        replacing: None,
    })
    .unwrap();
    mob.apply(Input::WakeMember {
        agent_identity: member.clone(),
        cause: MemberWakeCause::HostDelivery,
        observed_missing: false,
        input_class: PeerInputClass::Content,
        sender_waking: false,
    })
    .unwrap();
    let attempt = mob.state().member_wake_attempts[&member];
    mob.apply_signal(Signal::ResolveMemberRevivalBound {
        agent_identity: member.clone(),
        attempt,
    })
    .unwrap();
    mob.apply_signal(Signal::ResolveMemberRevivalSucceeded {
        agent_identity: member.clone(),
        attempt,
    })
    .unwrap();
    let mut send = submitted();
    let pending = |mob: &mut Mob| {
        let before = mob.state().clone();
        let observation = mob
            .apply(Input::ClassifyMemberBuildDelivery {
                agent_identity: member.clone(),
                build_release_owed: true,
                registered: true,
            })
            .unwrap();
        assert!(matches!(
            observation.effects(),
            [Effect::MemberBuildDeliveryClassified { agent_identity, release_pending: true }]
                if agent_identity == &member
        ));
        assert_eq!(mob.state(), &before);
    };
    pending(&mut mob);
    mob.apply(Input::BeginMemberReleaseClose {
        agent_identity: member.clone(),
        agent_runtime_id: runtime.clone(),
        fence_token: fence,
    })
    .unwrap();
    let close = |agent_runtime_id| Input::ResolveMemberReleaseClosed {
        agent_identity: member.clone(),
        agent_runtime_id,
    };
    // A stale runtime closing cannot release this send. A fresh
    // probe again emits only its verdict, with no runtime ingress.
    assert!(
        mob.apply(close(AgentRuntimeId("desk:stale".into())))
            .unwrap()
            .effects()
            .is_empty()
    );
    assert_eq!(
        mob.state().member_release_closing.get(&member),
        Some(&runtime)
    );
    pending(&mut mob);
    let closed = mob.apply(close(runtime.clone())).unwrap();
    assert!(matches!(
        closed.effects(),
        [
            Effect::MemberMaterializationReleased {
                outcome: Release::Released,
                ..
            },
            Effect::OwedMemberWakesRecorded
        ]
    ));
    assert!(!mob.state().member_release_closing.contains_key(&member));

    // The row can still owe release while the old registration has gone.
    // The same delivery may now wake the member. A different session or
    // fence must fail even if the name and delivery key are unchanged.
    assert!(matches!(
        mob.apply(Input::ClassifyMemberBuildDelivery {
            agent_identity: member.clone(),
            build_release_owed: true,
            registered: false,
        })
        .unwrap()
        .effects(),
        [Effect::MemberBuildDeliveryClassified {
            release_pending: false,
            ..
        }]
    ));
    let submit = |expected, token| Input::SubmitWork {
        agent_identity: member.clone(),
        agent_runtime_id: runtime.clone(),
        fence_token: token,
        expected_session_id: Some(expected),
        work_id: work.clone(),
        origin: WorkOrigin::Internal,
        content_attribution: WorkContentAttribution::HostHuman,
    };
    assert!(mob.apply(submit(session.clone(), FenceToken(8))).is_err());
    // Closing and submitting are separate actor steps. A rebind between
    // the two keeps the incarnation and fence, so the session must travel
    // on the command that actually reaches the actor.
    let mut rebound = Mob::recover_from_state(mob.state().clone()).unwrap();
    rebound
        .apply_signal(Signal::RecoverMemberSessionBinding {
            agent_identity: member.clone(),
            agent_runtime_id: runtime.clone(),
            bridge_session_id: SessionId("replacement".into()),
            replacing: Some(session.clone()),
        })
        .unwrap();
    assert!(rebound.apply(submit(session.clone(), fence)).is_err());
    let ingress = mob.apply(submit(session.clone(), fence)).unwrap();
    assert!(matches!(
        ingress.effects(),
        [Effect::RequestRuntimeIngress {
            work_id, session_id, agent_runtime_id, fence_token,
            generation: Some(Generation(0)),
            content_attribution: WorkContentAttribution::HostHuman, ..
        }] if work_id == &work && session_id == &session
            && agent_runtime_id == &runtime && *fence_token == fence
    ));
    assert_eq!(
        send.apply(SendInput::Accept {
            expected_revision: 3
        })
        .unwrap()
        .into_effects(),
        [SendPlan::RecordAndEmit]
    );
    assert_eq!(send.state().send_phase, SendState::Delivered);
}

#[test]
fn recovery_during_release_or_after_a_lost_answer_never_starts_a_second_dispatch() {
    for lost in [false, true] {
        let mut send = submitted();
        if lost {
            send.apply(SendInput::Ambiguous {
                expected_revision: 3,
            })
            .unwrap();
        }
        let saved = send.state().clone();
        let rev = saved.revision;
        for mut recovered in [Console::recover_from_state(saved.clone()).unwrap(), send] {
            for input in [
                SendInput::AbsentKeyed {
                    expected_revision: rev,
                },
                SendInput::Resume {
                    expected_revision: rev,
                    pre_submission: true,
                },
                SendInput::Bound {
                    expected_revision: rev,
                },
                SendInput::Hold {
                    expected_revision: rev,
                },
            ] {
                assert!(recovered.apply(input).is_err());
                assert_eq!(recovered.state(), &saved);
            }
            assert_eq!(
                recovered
                    .apply(SendInput::AbsentAfterSubmit {
                        expected_revision: rev,
                        unresolved_here: true,
                    })
                    .unwrap()
                    .into_effects(),
                [SendPlan::AwaitEvidence]
            );
            assert_eq!(recovered.state(), &saved);
            assert_eq!(
                recovered
                    .apply(SendInput::NativeAdmission {
                        expected_revision: rev
                    })
                    .unwrap()
                    .into_effects(),
                [SendPlan::RecordAndEmit]
            );
            assert_eq!(recovered.state().send_phase, SendState::Delivered);
        }
        let mut restarted = Console::recover_from_state(saved).unwrap();
        assert_eq!(
            restarted
                .apply(SendInput::AbsentAfterSubmit {
                    expected_revision: rev,
                    unresolved_here: false,
                })
                .unwrap()
                .into_effects(),
            [SendPlan::RecordFailure]
        );
        assert_eq!(restarted.state().send_phase, SendState::DeliveryFailed);
    }
}
