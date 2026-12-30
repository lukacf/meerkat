use super::batch_handling::{
    AnnouncementHandlingMachineAuthority as Owner, AnnouncementHandlingMachineMutator,
    HandlingEffect as E, HandlingInput as I,
};

fn step(owner: &mut Owner, i: I) -> E {
    let [effect] = <[_; 1]>::try_from(owner.apply(i).unwrap().into_effects()).unwrap();
    effect
}

fn reading(peer: bool) -> Owner {
    let mut owner = Owner::new();
    assert!(owner.apply(I::Consumed).is_err());
    assert_eq!(step(&mut owner, I::BeginProbe { peer, limit: 4 }), E::Read);
    assert!(owner.apply(I::BeginCommit).is_err());
    owner
}

#[test]
fn the_receipt_and_its_outcome_remain_independent_evidence() {
    for opaque in [false, true] {
        for resumed in [false, true] {
            let success = step(&mut reading(false), I::Success { opaque, resumed });
            assert_eq!(
                success,
                if opaque || resumed {
                    E::Opaque
                } else {
                    E::Confirmed
                }
            );
            let failure = step(&mut reading(false), I::Failure { opaque, resumed });
            assert_eq!(
                failure,
                if opaque {
                    E::Opaque
                } else if resumed {
                    E::HeldFailure
                } else {
                    E::Failed
                }
            );
        }
    }
}

#[test]
fn the_machine_limits_lookup_and_rescheduling() {
    for peer in [false, true] {
        let mut probe = reading(peer);
        for followed in 0..=4 {
            assert!(
                probe
                    .apply(I::BeginProbe {
                        peer: false,
                        limit: 4
                    })
                    .is_err()
            );
            let effect = step(&mut probe, I::Absorbed);
            if peer || followed == 4 {
                assert_eq!(effect, E::Opaque);
                assert!(probe.apply(I::Consumed).is_err());
                break;
            }
            assert_eq!(effect, E::Follow);
        }
    }
    for expired in [false, true] {
        let mut probe = reading(false);
        assert_eq!(step(&mut probe, I::Unavailable), E::Wait);
        assert!(probe.apply(I::BeginCommit).is_err());
        assert_eq!(
            step(&mut probe, I::Recheck { expired }),
            if expired { E::Opaque } else { E::Repeat }
        );
    }
}

#[test]
fn only_a_new_failure_can_move_items_and_it_must_close_the_transaction() {
    for held in [false, true] {
        let mut owner = Owner::new();
        assert!(owner.apply(I::Hold).is_err());
        assert_eq!(step(&mut owner, I::BeginCommit), E::Accept);
        assert_eq!(step(&mut owner, I::RecordFailure { held }), E::InspectItems);
        assert!(owner.apply(I::BeginCommit).is_err());
        assert_eq!(step(&mut owner, I::NotRetained), E::Gap);
        assert_eq!(step(&mut owner, I::Gone), E::Skip);
        assert_eq!(step(&mut owner, I::Report), E::Skip);
        assert_eq!(step(&mut owner, I::Hold), E::HoldItem);
        for count in 0..=3 {
            assert_eq!(
                step(&mut owner, I::Redeliver { count, limit: 2 }),
                if held || count >= 2 {
                    E::HoldItem
                } else {
                    E::Requeue
                }
            );
        }
        assert_eq!(step(&mut owner, I::Finish), E::Save);
        let mut restored = Owner::recover_from_state(owner.state().clone()).unwrap();
        assert!(restored.apply(I::Hold).is_err());
        assert_eq!(step(&mut restored, I::BeginCommit), E::Unchanged);
        assert!(restored.apply(I::RecordHandled).is_err());
    }
}

#[test]
fn the_complete_evidence_vocabulary_drives_live_obligations() {
    for (input, effect) in [
        (I::Consumed, E::Unverified),
        (I::PendingReceipt, E::Wait),
        (I::CallbackPending, E::Wait),
        (I::OutcomeUnknown, E::HeldFailure),
        (I::Unsupported, E::Opaque),
        (I::Retired, E::Failed),
        (I::Stopped, E::Failed),
        (I::Destroyed, E::Failed),
        (I::Cancelled, E::Failed),
        (I::Exhausted, E::Failed),
        (I::NeverExecuted, E::Failed),
        (I::RequeueExpired, E::Failed),
        (I::Reset, E::HeldFailure),
        (I::ToolProcessInterrupted, E::HeldFailure),
        (I::ResumeRefused, E::HeldFailure),
        (I::ResumedRunFailed, E::HeldFailure),
    ] {
        assert_eq!(step(&mut reading(false), input), effect);
    }
    for (input, effect) in [
        (I::RecordUnverified, E::Save),
        (I::RecordUnknown, E::Save),
        (I::Again, E::Schedule),
    ] {
        let mut owner = Owner::new();
        assert_eq!(step(&mut owner, I::BeginCommit), E::Accept);
        assert_eq!(step(&mut owner, input), effect);
        assert_eq!(
            step(&mut owner, I::BeginCommit),
            if effect == E::Schedule {
                E::Accept
            } else {
                E::Unchanged
            }
        );
    }
}

#[test]
fn the_service_and_the_item_transaction_consume_generated_dispositions() {
    let owner = include_str!("../../src/mob_announcements/owner.rs");
    let store = include_str!("../../src/mob_announcements/sqlite.rs");
    let handling = include_str!("../../src/mob_announcements/handling.rs");
    let native = include_str!("../../src/mob_announcements/native.rs");
    let service = owner
        .split_once("async fn handling_read(")
        .unwrap()
        .1
        .split_once("fn settle_pause_ms")
        .unwrap()
        .0;
    assert!(service.contains("HandlingProbe::begin(") && service.contains("Probe::Follow"));
    assert!(service.contains("probe.observe("));
    assert!(!service.contains("followed") && !service.contains("MAX_FOLLOW"));
    assert!(!service.contains("HandlingRead::"));
    let transaction = store
        .split_once("fn record_handling_in(")
        .unwrap()
        .1
        .split_once("fn load_mark(")
        .unwrap()
        .0;
    assert!(transaction.contains("current.decide(") && transaction.contains("items.decide("));
    assert!(!transaction.contains("HandlingRead::") && !transaction.contains("held_cause"));
    assert!(!handling.contains("KNOWN_ABANDON_REASONS"));
    let read = native
        .split_once("async fn admitted_input(")
        .unwrap()
        .1
        .split_once("pub enum IdentityService")
        .unwrap()
        .0;
    assert!(read.contains("InputReading::from_runtime("));
    assert_eq!(
        read.matches(".input_terminal_receipt_observation(").count(),
        1
    );
    assert!(!read.contains(".input_terminal_completion(") && !read.contains(".input_state("));
    assert!(!native.contains("to_value(outcome)"));
    let reading = include_str!("../../src/mob_announcements/handling/reading.rs");
    assert!(reading.contains("Known(CompletionClass)"));
    assert!(reading.contains("Receipt::Known(summary.class())"));
    assert!(!reading.contains("enum Tag"));
}

#[test]
fn a_probe_or_an_item_scan_must_return_to_the_owner() {
    // The remaining effects write the transaction. Only Finish can close a scan.
    for effect in
        &super::batch_handling::AnnouncementHandlingMachineState::schema().effect_dispositions
    {
        let name = effect.effect_variant.as_str();
        assert_eq!(
            effect.seam_classification
                == meerkat_machine_schema::SeamClassification::OwnerRealizationPlusFeedback,
            matches!(name, "Read" | "Wait" | "Follow" | "Accept" | "InspectItems"),
            "{name}",
        );
    }
}
