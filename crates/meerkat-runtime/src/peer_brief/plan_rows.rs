//! What the machine plans at admission, pinned against the plans it gave
//! before a brief could supersede anything.
//!
//! Three admission transitions plan a supersede for a peer message whose
//! earlier input is tracked, in a work lane and not joined to a live
//! boundary. This row walks the whole admission vocabulary through the
//! machine, with no earlier input named and with one named, and compares a
//! digest of every plan with the digest recorded from the machine as it was
//! before that change. Without an earlier input every plan is unchanged.
//! With one, every plan is unchanged except a peer message's.
//!
//! One kind is recorded from a later machine: a continuation. A WorkGraph
//! attention continuation is planned with the supersede queue mode, and
//! with an earlier input named that still waits its plan names that input
//! to supersede. Its two lines are the digests of that machine; a brief
//! changes neither.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use meerkat_core::lifecycle::InputId;
use sha2::{Digest, Sha256};

use crate::accept::MachineAdmissionAuthority;
use crate::handles::HandleDslAuthority;
use crate::meerkat_machine::dsl as mm_dsl;

/// The digests of the plans of the machine before the change, one line for
/// each kind of input, first with no earlier input named and then with one
/// that is tracked and queued. Recorded by running this row against that
/// machine: the row prints its own table when it differs. The two
/// continuation lines are recorded from the machine that plans a WorkGraph
/// attention continuation with a supersede (see the module's words).
const PLANS_BEFORE: &str = "\
earlier=none kind=Prompt planned=64 refused=224 sha256=7dce943d2d261199c846276f04b13232f6ce988f72569603c2cc017a9499a849\n\
earlier=none kind=PeerMessage planned=64 refused=224 sha256=f6c10f279acd656d9b3bccfcdc3748d1053b3a46d9e85e741f76024ed7bd73ec\n\
earlier=none kind=PeerRequest planned=128 refused=160 sha256=c29bf8fb1428a307968a4e842e47d0a6ec9fd1c8dd46826f2e84eeac4ec7a945\n\
earlier=none kind=PeerResponseProgress planned=48 refused=240 sha256=421e1ff52c2958dd2d26fff64f7677e52f5bba9b04d723e3d5e014ba502df678\n\
earlier=none kind=PeerResponseTerminal planned=48 refused=240 sha256=0782824cb224d8410393f24ceb0e59b7e7ba60b5c56fd9479a10bdb0da5ec3e2\n\
earlier=none kind=FlowStep planned=64 refused=224 sha256=7dce943d2d261199c846276f04b13232f6ce988f72569603c2cc017a9499a849\n\
earlier=none kind=ExternalEvent planned=64 refused=224 sha256=7dce943d2d261199c846276f04b13232f6ce988f72569603c2cc017a9499a849\n\
earlier=none kind=Continuation planned=48 refused=240 sha256=50888a48c5dc6988975d3c6fc6a4905296b4b93c0a29ebbc22049dc2063c4bbf\n\
earlier=none kind=Operation planned=32 refused=256 sha256=cface0acaad9a1731037c0e46b6899a49066f5d266b3c8c031beb9ff3326df6c\n\
earlier=queued kind=Prompt planned=64 refused=224 sha256=7dce943d2d261199c846276f04b13232f6ce988f72569603c2cc017a9499a849\n\
earlier=queued kind=PeerMessage planned=64 refused=224 sha256=f6c10f279acd656d9b3bccfcdc3748d1053b3a46d9e85e741f76024ed7bd73ec\n\
earlier=queued kind=PeerRequest planned=128 refused=160 sha256=c29bf8fb1428a307968a4e842e47d0a6ec9fd1c8dd46826f2e84eeac4ec7a945\n\
earlier=queued kind=PeerResponseProgress planned=48 refused=240 sha256=5cf5bf1adea84232a824290dec2336e93b57a9e76615bb3cbf3e81a70c93c0ab\n\
earlier=queued kind=PeerResponseTerminal planned=48 refused=240 sha256=0782824cb224d8410393f24ceb0e59b7e7ba60b5c56fd9479a10bdb0da5ec3e2\n\
earlier=queued kind=FlowStep planned=64 refused=224 sha256=7dce943d2d261199c846276f04b13232f6ce988f72569603c2cc017a9499a849\n\
earlier=queued kind=ExternalEvent planned=64 refused=224 sha256=7dce943d2d261199c846276f04b13232f6ce988f72569603c2cc017a9499a849\n\
earlier=queued kind=Continuation planned=48 refused=240 sha256=73e94f804b3bb8fe48397a84748e1a3189415aceb98cb859f7969a44d7084423\n\
earlier=queued kind=Operation planned=32 refused=256 sha256=cface0acaad9a1731037c0e46b6899a49066f5d266b3c8c031beb9ff3326df6c\n";

const KINDS: [mm_dsl::AdmissionInputKind; 9] = [
    mm_dsl::AdmissionInputKind::Prompt,
    mm_dsl::AdmissionInputKind::PeerMessage,
    mm_dsl::AdmissionInputKind::PeerRequest,
    mm_dsl::AdmissionInputKind::PeerResponseProgress,
    mm_dsl::AdmissionInputKind::PeerResponseTerminal,
    mm_dsl::AdmissionInputKind::FlowStep,
    mm_dsl::AdmissionInputKind::ExternalEvent,
    mm_dsl::AdmissionInputKind::Continuation,
    mm_dsl::AdmissionInputKind::Operation,
];

/// A machine with a registered session, running a run or not.
fn machine(running: bool) -> Arc<HandleDslAuthority> {
    let authority = Arc::new(HandleDslAuthority::ephemeral());
    let session_id = meerkat_core::types::SessionId::new();
    authority
        .apply_signal(
            mm_dsl::MeerkatMachineSignal::Initialize,
            "plan_rows_initialize",
        )
        .expect("the machine initializes");
    authority
        .apply_input(
            mm_dsl::MeerkatMachineInput::RegisterSession {
                session_id: mm_dsl::SessionId::from_domain(&session_id),
                runtime_epoch_id: None,
                initial_run_start_holds: std::collections::BTreeSet::new(),
            },
            "plan_rows_register",
        )
        .expect("the session registers");
    if running {
        authority
            .apply_input(
                mm_dsl::MeerkatMachineInput::Prepare {
                    session_id: mm_dsl::SessionId::from_domain(&session_id),
                    run_id: mm_dsl::RunId::from_domain(&meerkat_core::lifecycle::RunId::new()),
                },
                "plan_rows_prepare",
            )
            .expect("the machine starts a run");
    }
    authority
}

/// Admits a peer message and queues it, so the machine tracks it in a lane.
fn queued_earlier_input(authority: &HandleDslAuthority, running: bool) -> InputId {
    let earlier = InputId::from_uuid(uuid::Uuid::from_u128(0xE1));
    let admission = MachineAdmissionAuthority::new(
        earlier.to_string(),
        mm_dsl::AdmissionInputKind::PeerMessage,
        None,
        mm_dsl::AdmissionContinuationKind::Ordinary,
        mm_dsl::AdmissionTurnAppendShape::InTurnEligible,
        false,
        None,
        running,
        false,
        false,
    );
    authority
        .apply_input(admission.to_dsl_input(), "plan_rows_admit_earlier")
        .expect("the earlier input is admitted");
    authority
        .apply_input(
            mm_dsl::MeerkatMachineInput::QueueAccepted {
                input_id: earlier.to_string(),
            },
            "plan_rows_queue_earlier",
        )
        .expect("the earlier input is queued");
    earlier
}

/// One line for each kind: how many admissions the machine planned, how
/// many it refused, and a digest of every plan and refusal in order.
fn plans(earlier_named: bool) -> (String, BTreeMap<String, Vec<String>>) {
    let mut table = String::new();
    let mut plans_of = BTreeMap::new();
    for kind in KINDS {
        let mut digest = Sha256::new();
        let (mut planned, mut refused) = (0_u32, 0_u32);
        let mut kept = Vec::new();
        for running in [false, true] {
            let authority = machine(running);
            let earlier = earlier_named.then(|| queued_earlier_input(&authority, running));
            let mut next = 0_u32;
            for lane in [
                None,
                Some(mm_dsl::InputLane::Queue),
                Some(mm_dsl::InputLane::Steer),
            ] {
                for continuation in [
                    mm_dsl::AdmissionContinuationKind::Ordinary,
                    mm_dsl::AdmissionContinuationKind::WorkgraphAttention,
                ] {
                    for shape in [
                        mm_dsl::AdmissionTurnAppendShape::FollowUpOnly,
                        mm_dsl::AdmissionTurnAppendShape::Untyped,
                        mm_dsl::AdmissionTurnAppendShape::InTurnEligible,
                    ] {
                        for flags in 0_u8..8 {
                            next += 1;
                            let admission = MachineAdmissionAuthority::new(
                                format!("plan-row-{next}"),
                                kind,
                                lane,
                                continuation,
                                shape,
                                flags & 1 != 0,
                                earlier.clone(),
                                running,
                                flags & 2 != 0,
                                flags & 4 != 0,
                            );
                            let line = match authority
                                .apply_input_with_transition(admission.to_dsl_input(), "plan_rows")
                            {
                                Ok(transition) => {
                                    planned += 1;
                                    format!("{:?}", transition.effects())
                                }
                                Err(_) => {
                                    refused += 1;
                                    "refused".to_string()
                                }
                            };
                            digest.update(line.as_bytes());
                            digest.update(b"\n");
                            kept.push(line);
                        }
                    }
                }
            }
        }
        let mut hex = String::new();
        for byte in digest.finalize() {
            let _ = write!(hex, "{byte:02x}");
        }
        let earlier = if earlier_named { "queued" } else { "none" };
        let _ = writeln!(
            table,
            "earlier={earlier} kind={kind:?} planned={planned} refused={refused} sha256={hex}"
        );
        plans_of.insert(format!("{kind:?}"), kept);
    }
    (table, plans_of)
}

/// Every admission without an earlier input is planned exactly as before;
/// with one, every kind but a peer message is planned exactly as before,
/// and a peer message's plans differ only by naming the input to supersede.
#[test]
fn admission_plans_are_the_plans_before_except_a_peer_messages_supersede() {
    let (without_earlier, _) = plans(false);
    let (with_earlier, plans_with_earlier) = plans(true);
    let now = format!("{without_earlier}{with_earlier}");

    let before: Vec<&str> = PLANS_BEFORE.lines().collect();
    let after: Vec<&str> = now.lines().collect();
    assert_eq!(
        before.len(),
        after.len(),
        "one line for each kind, twice; the table now:\n{now}"
    );
    for (before, after) in before.iter().zip(&after) {
        let a_peer_message_with_an_earlier_input =
            after.starts_with("earlier=queued kind=PeerMessage ");
        if a_peer_message_with_an_earlier_input {
            assert_ne!(
                before, after,
                "a peer message with a queued earlier input is planned with a supersede"
            );
        } else {
            assert_eq!(before, after, "the table now:\n{now}");
        }
    }

    // What changed for a peer message: the plan names the earlier input to
    // supersede wherever the machine admits the message, and nothing else.
    let earlier = InputId::from_uuid(uuid::Uuid::from_u128(0xE1)).to_string();
    let (_, plans_without_earlier) = plans(false);
    let with = &plans_with_earlier["PeerMessage"];
    let without = &plans_without_earlier["PeerMessage"];
    assert_eq!(with.len(), without.len());
    let mut superseding = 0_u32;
    for (with, without) in with.iter().zip(without) {
        if with == "refused" || without == "refused" {
            assert_eq!(with, without, "the same admissions are refused");
            continue;
        }
        superseding += 1;
        let as_before = with
            .replace("existing_action: Supersede", "existing_action: None")
            .replace(
                &format!("existing_input_id: Some(\"{earlier}\")"),
                "existing_input_id: None",
            );
        assert_ne!(with, without, "the plan names the input to supersede");
        assert_eq!(
            &as_before, without,
            "the plan differs from the plan before only by the supersede"
        );
    }
    assert!(superseding > 0, "the machine admits peer messages");
}

/// A peer message's admission with a queued earlier input named.
fn admission_naming(
    authority: &HandleDslAuthority,
    input_id: &str,
    earlier: &InputId,
) -> Result<String, String> {
    let admission = MachineAdmissionAuthority::new(
        input_id.to_string(),
        mm_dsl::AdmissionInputKind::PeerMessage,
        None,
        mm_dsl::AdmissionContinuationKind::Ordinary,
        mm_dsl::AdmissionTurnAppendShape::InTurnEligible,
        false,
        Some(earlier.clone()),
        false,
        false,
        false,
    );
    authority
        .apply_input_with_transition(admission.to_dsl_input(), "plan_rows_admit_naming")
        .map(|transition| format!("{:?}", transition.effects()))
        .map_err(|error| format!("{error:?}"))
}

/// A SUPERSEDE IS PLANNED ONLY FOR AN INPUT THAT IS NOT TRACKED YET. The
/// accept step of an input applies its plan to supersede or drops it, and a
/// tracked input has no accept step left. So an admission of an input the
/// machine already tracks is planned no supersede, whatever earlier input it
/// names: no plan is written that nothing would remove. The first admission
/// of the same input, before it was tracked, is planned the supersede.
#[test]
fn an_input_that_is_already_tracked_is_planned_no_supersede() {
    let authority = machine(false);
    let earlier = queued_earlier_input(&authority, false);
    let later = "plan-row-later";

    let first = admission_naming(&authority, later, &earlier).expect("the later input is admitted");
    assert!(
        first.contains("existing_action: Supersede"),
        "an input that is not tracked yet is planned the supersede: {first}"
    );
    authority
        .apply_input(
            mm_dsl::MeerkatMachineInput::QueueAccepted {
                input_id: later.to_string(),
            },
            "plan_rows_queue_later",
        )
        .expect("the later input is queued");

    // A third input waits, so that a plan would have a target.
    let another = InputId::from_uuid(uuid::Uuid::from_u128(0xE2));
    let admission = MachineAdmissionAuthority::new(
        another.to_string(),
        mm_dsl::AdmissionInputKind::PeerMessage,
        None,
        mm_dsl::AdmissionContinuationKind::Ordinary,
        mm_dsl::AdmissionTurnAppendShape::InTurnEligible,
        false,
        None,
        false,
        false,
        false,
    );
    authority
        .apply_input(admission.to_dsl_input(), "plan_rows_admit_another")
        .expect("another input is admitted");
    authority
        .apply_input(
            mm_dsl::MeerkatMachineInput::QueueAccepted {
                input_id: another.to_string(),
            },
            "plan_rows_queue_another",
        )
        .expect("another input is queued");

    // A refusal of the second admission plans nothing either.
    if let Ok(plan) = admission_naming(&authority, later, &another) {
        assert!(
            !plan.contains("Supersede"),
            "an input that is already tracked is planned no supersede: {plan}"
        );
    }
}
