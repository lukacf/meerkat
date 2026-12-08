//! Execute the debug overlap diagnostic, including strict-read dispatch.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::eq_op,
    unused_variables,
    dead_code
)]
use meerkat_machine_dsl::machine;

// A later guard must never compare this payload in ordinary/release dispatch.
#[derive(Debug, Clone, Copy, Eq)]
pub struct GuardProbe;
impl PartialEq for GuardProbe {
    fn eq(&self, _: &Self) -> bool {
        panic!("a later guard was evaluated");
    }
}

machine! {
    machine ExclusivityProbe {
        version: 1,
        rust: "machine-dsl-tests" / "transition_exclusivity",
        state {
            lifecycle_phase: ProbePhase,
            chosen: u64,
            left: Map<String, u64>,
            right: Map<String, u64>,
        }
        init(Open) { chosen = 0, left = EmptyMap, right = EmptyMap, }
        terminal []
        phase ProbePhase { Open, Closed, }
        input ProbeInput {
            Overlap { value: u64 },
            Exclusive { value: u64 },
            BlockGuards { value: u64, flag: bool },
            StrictBlockGuards { key: String, value: u64, flag: bool },
            Seed { key: String, on_left: bool },
            Strict { key: String },
            Fallback { enabled: bool },
            StrictFallback { key: String },
            Hygiene { __arm_0: bool },
            Lazy { probe: GuardProbe },
            Shared,
            Close,
        }
        signal ProbeSignal { Overlap { value: u64 }, Shared, }
        effect ProbeEffect { Chosen { value: u64 }, }
        disposition Chosen => local seam NoOwnerRealization,

        transition OverlapFirst {
            per_phase [Open]
            on input Overlap { value }
            guard { value >= 1 }
            update { self.chosen = 1; }
            to Open
            emit Chosen { value: 1 }
        }
        transition OverlapSecond {
            per_phase [Open]
            on input Overlap { value }
            guard { value <= 1 }
            update { self.chosen = 2; }
            to Open
            emit Chosen { value: 2 }
        }
        transition ExclusiveFirst {
            per_phase [Open]
            on input Exclusive { value }
            guard { value == 0 }
            update { self.chosen = 1; }
            to Open
        }
        transition ExclusiveSecond {
            per_phase [Open]
            on input Exclusive { value }
            guard { value == 1 }
            update { self.chosen = 2; }
            to Open
        }
        transition BlockGuardsFirst {
            on input BlockGuards { value, flag }
            guard { if value == 0 { true } else { false } }
            guard { flag }
            update { self.chosen = 1; }
            to Open
        }
        transition BlockGuardsSecond {
            on input BlockGuards { value, flag }
            guard { value == 1 }
            guard { flag }
            update { self.chosen = 2; }
            to Open
        }
        transition StrictBlockGuardsFirst {
            on input StrictBlockGuards { key, value, flag }
            guard { if value == 0 { true } else { false } }
            guard { flag }
            guard { self.left.get_copied(key).get("value") == 1 }
            update { self.chosen = 1; }
            to Open
        }
        transition StrictBlockGuardsSecond {
            on input StrictBlockGuards { key, value, flag }
            guard { value == 1 }
            guard { flag }
            guard { self.left.get_copied(key).get("value") == 1 }
            update { self.chosen = 2; }
            to Open
        }
        transition SeedRow {
            on input Seed { key, on_left }
            update {
                if on_left { self.left.insert(key, 1); }
                else { self.right.insert(key, 1); }
            }
            to Open
        }
        transition StrictFirst {
            on input Strict { key }
            guard { self.left.get_copied(key).get("value") == 1 }
            update { self.chosen = 1; }
            to Open
        }
        transition StrictSecond {
            on input Strict { key }
            guard { self.right.get_copied(key).get("value") == 1 }
            update { self.chosen = 2; }
            to Open
        }
        transition GuardedFallback {
            on input Fallback { enabled }
            guard { enabled }
            update { self.chosen = 1; }
            to Open
        }
        transition UnguardedFallback {
            on input Fallback { enabled }
            update { self.chosen = 2; }
            to Open
        }
        transition StrictGuardedFallback {
            on input StrictFallback { key }
            guard { self.left.get_copied(key).get("value") == 1 }
            update { self.chosen = 1; }
            to Open
        }
        transition StrictUnguardedFallback {
            on input StrictFallback { key }
            update { self.chosen = 2; }
            to Open
        }
        transition HygieneFirst {
            on input Hygiene { __arm_0 }
            guard { !__arm_0 }
            update { self.chosen = 1; }
            to Open
        }
        transition HygieneSecond {
            on input Hygiene { __arm_0 }
            guard { __arm_0 }
            update { self.chosen = 2; }
            to Open
        }
        transition SignalFirst {
            per_phase [Open]
            on signal Overlap { value }
            guard { value >= 1 }
            update { self.chosen = 1; }
            to Open
        }
        transition LazyFirst {
            on input Lazy { probe }
            guard { true }
            update { self.chosen = 1; }
            to Open
        }
        transition LazySecond {
            on input Lazy { probe }
            guard { probe == probe }
            update { self.chosen = 2; }
            to Open
        }
        transition SignalSecond {
            per_phase [Open]
            on signal Overlap { value }
            guard { value <= 1 }
            update { self.chosen = 2; }
            to Open
        }
        transition InputShared {
            on input Shared
            update { self.chosen = 1; }
            to Open
        }
        transition SignalShared {
            on signal Shared
            update { self.chosen = 2; }
            to Open
        }
        transition Close {
            on input Close
            update {}
            to Closed
        }
    }
}

fn apply(authority: &mut ExclusivityProbeAuthority, input: ProbeInput) {
    ExclusivityProbeMutator::apply(authority, input).expect("accepted input");
}

fn seeded(left: bool, right: bool) -> ExclusivityProbeAuthority {
    let mut authority = ExclusivityProbeAuthority::new();
    for (enabled, on_left) in [(left, true), (right, false)] {
        if enabled {
            apply(
                &mut authority,
                ProbeInput::Seed {
                    key: "k".into(),
                    on_left,
                },
            );
        }
    }
    authority
}

fn assert_overlap(
    mut authority: ExclusivityProbeAuthority,
    invoke: impl FnOnce(&mut ExclusivityProbeAuthority),
    names: &[&str],
) {
    let before = authority.state().clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| invoke(&mut authority)));
    if cfg!(all(
        debug_assertions,
        feature = "transition-exclusivity-checks"
    )) {
        let payload = result.expect_err("debug builds must diagnose overlap");
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .expect("panic text");
        for expected in ["ambiguous transitions", "ExclusivityProbe", "Open"]
            .into_iter()
            .chain(names.iter().copied())
        {
            assert!(message.contains(expected), "{message} must name {expected}");
        }
        assert_eq!(
            authority.state(),
            &before,
            "assert before any state mutation"
        );
    } else {
        result.expect("ordinary and release builds keep first-match behavior");
        assert_eq!(authority.state().chosen, 1);
    }
}

#[test]
fn input_and_signal_overlaps_are_checked_before_mutation() {
    assert_overlap(
        ExclusivityProbeAuthority::new(),
        |a| apply(a, ProbeInput::Overlap { value: 1 }),
        &["input::Overlap", "OverlapFirstOpen", "OverlapSecondOpen"],
    );
    assert_overlap(
        ExclusivityProbeAuthority::new(),
        |a| {
            a.apply_signal(ProbeSignal::Overlap { value: 1 })
                .expect("signal");
        },
        &["signal::Overlap", "SignalFirstOpen", "SignalSecondOpen"],
    );
}

#[test]
fn exclusive_and_unmatched_guards_keep_their_dispatch_result() {
    for (value, chosen) in [(0, 1), (1, 2)] {
        let mut a = ExclusivityProbeAuthority::new();
        apply(&mut a, ProbeInput::Exclusive { value });
        assert_eq!(a.state().chosen, chosen);
    }
    let mut a = ExclusivityProbeAuthority::new();
    assert!(matches!(
        ExclusivityProbeMutator::apply(&mut a, ProbeInput::Exclusive { value: 2 }),
        Err(ExclusivityProbeTransitionError::GuardRejected { .. })
    ));
    apply(&mut a, ProbeInput::Close);
    assert!(matches!(
        ExclusivityProbeMutator::apply(&mut a, ProbeInput::Overlap { value: 1 }),
        Err(ExclusivityProbeTransitionError::GuardRejected { .. })
    ));
    assert_eq!(a.state().chosen, 0);
}

#[test]
fn leading_block_guard_combines_with_following_guards() {
    for (value, chosen) in [(0, 1), (1, 2)] {
        let mut a = ExclusivityProbeAuthority::new();
        apply(&mut a, ProbeInput::BlockGuards { value, flag: true });
        assert_eq!(a.state().chosen, chosen);
    }
    for (value, flag) in [(0, false), (1, false), (2, true)] {
        let mut a = ExclusivityProbeAuthority::new();
        assert!(matches!(
            ExclusivityProbeMutator::apply(&mut a, ProbeInput::BlockGuards { value, flag }),
            Err(ExclusivityProbeTransitionError::GuardRejected { .. })
        ));
        assert_eq!(a.state().chosen, 0);
    }
}

#[test]
fn leading_block_guard_preserves_strict_read_refusal() {
    for (value, chosen) in [(0, 1), (1, 2)] {
        let input = || ProbeInput::StrictBlockGuards {
            key: "k".into(),
            value,
            flag: true,
        };
        let mut a = seeded(true, false);
        apply(&mut a, input());
        assert_eq!(a.state().chosen, chosen);
        let mut absent = seeded(false, false);
        assert!(matches!(
            ExclusivityProbeMutator::apply(&mut absent, input()),
            Err(ExclusivityProbeTransitionError::AbsentMapKey { field: "left", .. })
        ));
        assert_eq!(absent.state().chosen, 0);
    }
    let mut a = seeded(false, false);
    assert!(matches!(
        ExclusivityProbeMutator::apply(
            &mut a,
            ProbeInput::StrictBlockGuards {
                key: "k".into(),
                value: 0,
                flag: false
            }
        ),
        Err(ExclusivityProbeTransitionError::GuardRejected { .. })
    ));
    assert_eq!(a.state().chosen, 0);
}

#[test]
fn strict_reads_preserve_absent_key_refusal_and_ignore_undefined_siblings() {
    let mut absent = seeded(false, false);
    assert!(matches!(
        ExclusivityProbeMutator::apply(&mut absent, ProbeInput::Strict { key: "k".into() }),
        Err(ExclusivityProbeTransitionError::AbsentMapKey { field: "left", .. })
    ));
    for (left, right, chosen) in [(true, false, 1), (false, true, 2)] {
        let mut a = seeded(left, right);
        apply(&mut a, ProbeInput::Strict { key: "k".into() });
        assert_eq!(a.state().chosen, chosen);
    }
    assert_overlap(
        seeded(true, true),
        |a| apply(a, ProbeInput::Strict { key: "k".into() }),
        &["StrictFirst", "StrictSecond"],
    );
}

#[test]
fn unguarded_arms_count_as_enabled_like_the_schema() {
    let mut a = ExclusivityProbeAuthority::new();
    apply(&mut a, ProbeInput::Fallback { enabled: false });
    assert_eq!(a.state().chosen, 2);
    assert_overlap(
        ExclusivityProbeAuthority::new(),
        |a| apply(a, ProbeInput::Fallback { enabled: true }),
        &["GuardedFallback", "UnguardedFallback"],
    );
    let mut a = seeded(false, false);
    apply(&mut a, ProbeInput::StrictFallback { key: "k".into() });
    assert_eq!(a.state().chosen, 2);
    assert_overlap(
        seeded(true, false),
        |a| apply(a, ProbeInput::StrictFallback { key: "k".into() }),
        &["StrictGuardedFallback", "StrictUnguardedFallback"],
    );
}

#[test]
fn generated_bindings_do_not_capture_input_fields() {
    for (flag, chosen) in [(false, 1), (true, 2)] {
        let mut a = ExclusivityProbeAuthority::new();
        apply(&mut a, ProbeInput::Hygiene { __arm_0: flag });
        assert_eq!(a.state().chosen, chosen);
    }
}

#[test]
fn input_and_signal_names_are_separate_dispatch_groups() {
    let mut a = ExclusivityProbeAuthority::new();
    apply(&mut a, ProbeInput::Shared);
    assert_eq!(a.state().chosen, 1);
    a.apply_signal(ProbeSignal::Shared).expect("signal");
    assert_eq!(a.state().chosen, 2);
}

#[test]
#[cfg(not(all(debug_assertions, feature = "transition-exclusivity-checks")))]
fn ordinary_and_release_builds_do_not_evaluate_later_guards() {
    let mut a = ExclusivityProbeAuthority::new();
    // Evaluating LazySecond would panic, even without debug assertions.
    apply(&mut a, ProbeInput::Lazy { probe: GuardProbe });
    assert_eq!(a.state().chosen, 1);
}
