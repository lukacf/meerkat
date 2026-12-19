//! Traces at the transport boundary. No second pair-state table.
use super::relay::{
    OrderRelayMachineAuthority, OrderRelayMachineMutator, RelayEffect as E, RelayInput as I,
};

fn step(owner: &mut OrderRelayMachineAuthority, input: I, expected: E) {
    assert_eq!(owner.apply(input).unwrap().into_effects(), vec![expected]);
}

fn offer(recall: bool, expired: bool) -> OrderRelayMachineAuthority {
    let mut relay = OrderRelayMachineAuthority::new();
    step(&mut relay, I::Offer { recall, expired }, E::Find);
    relay
}

#[test]
fn no_receiving_half_and_no_reply_never_attest_a_delivery() {
    for (recall, expired, effect) in [
        (false, false, E::Publish),
        (false, true, E::ExpireUnsent),
        (true, false, E::HonorUnsent),
        (true, true, E::HonorUnsent),
    ] {
        let mut relay = offer(recall, expired);
        step(&mut relay, I::Missing, effect);
        step(
            &mut relay,
            I::Blocked,
            E::Backlog {
                await_roster: false,
                chain_exhausted: false,
                offer: true,
                carried: false,
            },
        );
        assert!(relay.apply(I::Written).is_err());
    }
    let mut relay = offer(false, false);
    step(&mut relay, I::Missing, E::Publish);
    // The pass did not observe a pair. Only a fresh read can report one.
    step(&mut relay, I::Written, E::Complete { carried: false });
    let mut replay = offer(false, false);
    step(&mut replay, I::Present, E::Inspect);
    step(&mut replay, I::Offered, E::ReadSeats);
    step(&mut replay, I::NoRoster, E::Complete { carried: true });
}

#[test]
fn refusal_requires_a_read_and_cannot_erase_a_racing_accept() {
    let mut relay = offer(true, true);
    step(&mut relay, I::Present, E::Inspect);
    step(&mut relay, I::Offered, E::TakeBack);
    assert!(relay.apply(I::Withdrawn).is_err());
    step(
        &mut relay,
        I::Refused {
            facts_unavailable: true,
        },
        E::Refresh,
    );
    step(&mut relay, I::Accepted, E::Accept);
    step(&mut relay, I::Written, E::Complete { carried: true });
    assert!(relay.apply(I::Written).is_err());

    let mut replay = offer(true, false);
    step(&mut replay, I::Present, E::Inspect);
    step(&mut replay, I::Offered, E::TakeBack);
    step(
        &mut replay,
        I::Refused {
            facts_unavailable: false,
        },
        E::Refresh,
    );
    step(&mut replay, I::Offered, E::ReadSeats);
    step(
        &mut replay,
        I::Seats {
            receiving_ended: false,
            sending_ended: false,
        },
        E::Backlog {
            await_roster: false,
            chain_exhausted: false,
            offer: false,
            carried: true,
        },
    );
}

#[test]
fn a_seat_withdrawal_must_commit_before_the_decline_and_replay_observes_it() {
    let mut before = offer(false, false);
    step(&mut before, I::Present, E::Inspect);
    step(&mut before, I::Offered, E::ReadSeats);
    step(
        &mut before,
        I::Seats {
            receiving_ended: true,
            sending_ended: false,
        },
        E::WithdrawSeat { receiving: true },
    );
    step(&mut before, I::Written, E::DeclineSeat { receiving: true });
    // The write on the receiving side committed, and the pass stopped.
    let mut after = offer(false, false);
    step(&mut after, I::Present, E::Inspect);
    step(&mut after, I::Withdrawn, E::DeclineWithdrawal);
    step(
        &mut after,
        I::Blocked,
        E::Backlog {
            await_roster: false,
            chain_exhausted: false,
            offer: false,
            carried: true,
        },
    );
}

#[test]
fn a_chain_is_followed_only_after_acceptance_and_reported_from_its_end() {
    let mut first = offer(false, false);
    step(&mut first, I::Present, E::Inspect);
    step(&mut first, I::Closed { handed_on: true }, E::Accept);
    step(&mut first, I::Written, E::Complete { carried: true });
    for loaded in [false, true] {
        let mut relay = OrderRelayMachineAuthority::new();
        step(&mut relay, I::Acceptance { handovers: 3 }, E::Find);
        step(&mut relay, I::Present, E::Inspect);
        for _ in 0..3 {
            step(&mut relay, I::Closed { handed_on: true }, E::Follow);
        }
        step(
            &mut relay,
            I::Closed { handed_on: false },
            E::Close { successor: true },
        );
        if loaded {
            step(&mut relay, I::Written, E::Complete { carried: false });
        } else {
            step(
                &mut relay,
                I::Blocked,
                E::Backlog {
                    await_roster: false,
                    chain_exhausted: false,
                    offer: false,
                    carried: false,
                },
            );
        }
    }
}

#[test]
fn holder_feedback_is_specific_to_the_paired_half() {
    let mut relay = OrderRelayMachineAuthority::new();
    step(&mut relay, I::Acceptance { handovers: 3 }, E::Find);
    step(&mut relay, I::Present, E::Inspect);
    step(&mut relay, I::Accepted, E::ReadHolder);
    step(&mut relay, I::Holder { ended: true }, E::SeverHolder);
    step(&mut relay, I::Written, E::Refresh);
    assert!(relay.apply(I::Accepted).is_err(), "never sever twice");
    step(
        &mut relay,
        I::Severed {
            seat: true,
            accepted: true,
        },
        E::Sever,
    );
    step(
        &mut relay,
        I::Refused {
            facts_unavailable: false,
        },
        E::Backlog {
            await_roster: false,
            chain_exhausted: false,
            offer: false,
            carried: false,
        },
    );
    let mut replay = OrderRelayMachineAuthority::new();
    step(&mut replay, I::Acceptance { handovers: 3 }, E::Find);
    step(&mut replay, I::Present, E::Inspect);
    step(&mut replay, I::Closed { handed_on: true }, E::Follow);
    step(&mut replay, I::Accepted, E::Complete { carried: false });
}

#[test]
fn order_state_is_read_only_at_the_two_single_order_adapters() {
    use syn::visit::{self, Visit};
    #[derive(Default)]
    struct Reads(Vec<String>);
    impl<'ast> Visit<'ast> for Reads {
        fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
            if let syn::Member::Named(name) = &field.member
                && name == "state"
            {
                let syn::Expr::Path(path) = field.base.as_ref() else {
                    panic!("indirect state read")
                };
                self.0.push(path.path.get_ident().unwrap().to_string());
            }
            visit::visit_expr_field(self, field);
        }
    }
    let file = syn::parse_file(include_str!(
        "../../src/unified_runtime/work_order_carrier.rs"
    ))
    .unwrap();
    let mut reads = Reads::default();
    for item in &file.items {
        let mut local = Reads::default();
        local.visit_item(item);
        if !local.0.is_empty() {
            let syn::Item::Fn(function) = item else {
                panic!("order state read outside an adapter")
            };
            assert!(matches!(
                function.sig.ident.to_string().as_str(),
                "sending_observation" | "receiving_observation"
            ));
            assert_eq!(local.0.len(), 1);
            reads.0.extend(local.0);
        }
    }
    reads.0.sort();
    assert_eq!(reads.0, ["order", "sent"]);
}

#[test]
fn the_pass_replays_a_lapse_in_order_and_never_promotes_a_decline() {
    let mut outside = offer(false, false);
    step(&mut outside, I::Outside, E::Complete { carried: false });
    for (observed, next) in [
        (I::Declined, E::Decline),
        (I::Expired, E::DeclineExpired),
        (I::Lapsed, E::Accept),
    ] {
        let mut relay = offer(false, false);
        step(&mut relay, I::Present, E::Inspect);
        step(&mut relay, observed, next);
        step(&mut relay, I::Written, E::Complete { carried: true });
    }
    let mut replay = OrderRelayMachineAuthority::new();
    step(&mut replay, I::Acceptance { handovers: 3 }, E::Find);
    step(&mut replay, I::Present, E::Inspect);
    step(&mut replay, I::Lapsed, E::HolderGone);
}

#[test]
fn the_accepted_half_owns_the_budget_of_the_whole_handover_chain() {
    for handovers in [0, 1, 64] {
        let mut relay = OrderRelayMachineAuthority::new();
        step(&mut relay, I::Acceptance { handovers }, E::Find);
        step(&mut relay, I::Present, E::Inspect);
        for _ in 0..handovers {
            step(&mut relay, I::Closed { handed_on: true }, E::Follow);
        }
        assert!(relay.apply(I::Acceptance { handovers }).is_err());
        step(
            &mut relay,
            I::Closed { handed_on: true },
            E::Backlog {
                await_roster: false,
                offer: false,
                carried: false,
                chain_exhausted: true,
            },
        );
        assert!(relay.apply(I::Accepted).is_err());
    }
}

#[test]
fn only_a_completed_pass_or_a_backlog_may_end_the_relay() {
    // Every read or write returns an observation, including an unavailable route.
    for effect in &super::relay::OrderRelayMachineState::schema().effect_dispositions {
        let name = effect.effect_variant.as_str();
        assert_eq!(
            effect.seam_classification
                == meerkat_machine_schema::SeamClassification::OwnerRealizationPlusFeedback,
            !matches!(name, "Complete" | "Backlog"),
            "{name}",
        );
    }
}

#[test]
fn a_roster_wake_belongs_to_the_outstanding_write_only() {
    for facts_unavailable in [true, false] {
        let mut publish = offer(false, false);
        step(&mut publish, I::Missing, E::Publish);
        step(
            &mut publish,
            I::Refused { facts_unavailable },
            E::Backlog {
                offer: true,
                carried: false,
                chain_exhausted: false,
                await_roster: facts_unavailable,
            },
        );

        let refused_recall = || {
            let mut recall = offer(true, false);
            step(&mut recall, I::Present, E::Inspect);
            step(&mut recall, I::Offered, E::TakeBack);
            step(&mut recall, I::Refused { facts_unavailable }, E::Refresh);
            recall
        };
        let mut outstanding = refused_recall();
        step(&mut outstanding, I::Offered, E::ReadSeats);
        step(
            &mut outstanding,
            I::Seats {
                receiving_ended: false,
                sending_ended: false,
            },
            E::Backlog {
                offer: false,
                carried: true,
                chain_exhausted: false,
                await_roster: facts_unavailable,
            },
        );

        // An intervening acceptance supersedes the recall. Its refusal
        // alone can ask for another pass, even with the opposite answer.
        let mut changed = refused_recall();
        step(&mut changed, I::Accepted, E::Accept);
        step(
            &mut changed,
            I::Refused {
                facts_unavailable: !facts_unavailable,
            },
            E::Backlog {
                offer: false,
                carried: true,
                chain_exhausted: false,
                await_roster: !facts_unavailable,
            },
        );

        let mut unreadable = refused_recall();
        step(
            &mut unreadable,
            I::Blocked,
            E::Backlog {
                offer: false,
                carried: true,
                chain_exhausted: false,
                await_roster: false,
            },
        );
    }
}
