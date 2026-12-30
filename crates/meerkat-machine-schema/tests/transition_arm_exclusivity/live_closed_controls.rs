//! Declared live-close invariant: conditional pair proof, writer induction,
//! and the exact recovery boundary. Full states are not durable store images.
use super::*;
use meerkat_machine_schema::{InvariantSchema, Quantifier};

const CLOSED: &str = "live_close_status_by_channel";
const REVOKED: &str = "live_revoked_execution_channels";
const BOUND: &str = "live_channel_session_by_channel";
fn field(name: &str) -> Expr {
    Expr::Field(FieldId::parse(name).expect("field"))
}

const INVARIANT: &str = "live_closed_channels_are_revoked_and_unbound";

fn declared(schema: &MachineSchema) -> InvariantSchema {
    schema
        .invariants
        .iter()
        .find(|i| i.name == INVARIANT)
        .expect("live-close invariant must be declared in the canonical schema")
        .clone()
}

fn separates(
    schema: &MachineSchema,
    invariant: &InvariantSchema,
    first: &TransitionSchema,
    second: &TransitionSchema,
    subject: Expr,
) -> bool {
    let refuter = Refuter {
        helpers: &schema.helpers,
    };
    let Expr::Quantified {
        quantifier: Quantifier::All,
        binding,
        over,
        body,
    } = &invariant.expr
    else {
        return false;
    };
    assert_eq!(over.as_ref(), &Expr::MapKeys(Box::new(field(CLOSED))));
    let mut facts = refuter.arm_facts(first);
    facts.extend(refuter.arm_facts(second));
    if !schema.invariants.iter().any(|i| i.name == INVARIANT) {
        return refuter.refutes(&facts, &[]);
    }
    let present = Expr::MapContainsKey {
        map: Box::new(field(CLOSED)),
        key: Box::new(subject.clone()),
    };
    if !refuter.refutes(&facts, &[Expr::Not(Box::new(present))]) {
        return false;
    }
    facts.extend(refuter.facts(&substitute(body, &[(binding.clone(), subject)])));
    refuter.refutes(&facts, &[])
}
#[test]
fn live_closed_declared_separates_three_actual_pairs_only_with_unbound_premise() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let invariant = declared(&schema);
    for phase in ["Idle", "Attached", "Running"] {
        let lookup = |family: &str| {
            schema
                .transitions
                .iter()
                .find(|t| t.name.as_str() == format!("{family}{phase}"))
                .expect("arm")
        };
        let fresh = lookup("RevokeLiveChannelCloseCustody");
        let replay = lookup("RevokeLiveChannelCloseCustodyClosedReplay");
        let refuter = Refuter {
            helpers: &schema.helpers,
        };
        assert!(!refuter.refutes(&refuter.arm_facts(fresh), &refuter.arm_facts(replay)));
        assert!(
            separates(
                &schema,
                &invariant,
                fresh,
                replay,
                Expr::Binding("channel_id".into())
            ),
            "{phase}"
        );
        assert!(!separates(
            &schema,
            &invariant,
            fresh,
            replay,
            Expr::Binding("other_channel".into())
        ));
        let mut undeclared = schema.clone();
        undeclared.invariants.retain(|i| i.name != INVARIANT);
        assert!(!separates(
            &undeclared,
            &invariant,
            fresh,
            replay,
            Expr::Binding("channel_id".into())
        ));

        for which in 0..2 {
            let mut pair = [fresh.clone(), replay.clone()];
            let removed = if which == 0 {
                "session_and_receipt_match_machine_custody"
            } else {
                "closed_tombstone_matches"
            };
            pair[which].guards.retain(|g| g.name != removed);
            assert!(!separates(
                &schema,
                &invariant,
                &pair[0],
                &pair[1],
                Expr::Binding("channel_id".into())
            ));
        }
        for clause in 0..2 {
            let mut weakened = invariant.clone();
            let Expr::Quantified { body, .. } = &mut weakened.expr else {
                unreachable!()
            };
            let Expr::Or(branches) = body.as_mut() else {
                unreachable!()
            };
            let Expr::And(clauses) = &mut branches[1] else {
                unreachable!()
            };
            clauses[clause] = Expr::Bool(true);
            // Revocation makes the invariant inductive; the absence of the
            // binding is what separates these particular dispatch arms.
            assert_eq!(
                separates(
                    &schema,
                    &weakened,
                    fresh,
                    replay,
                    Expr::Binding("channel_id".into())
                ),
                clause == 0
            );
        }
    }
}

fn preserves(
    updates: &[meerkat_machine_schema::Update],
    guards: &[Expr],
    refuter: &Refuter<'_>,
    nested: bool,
) -> Result<(usize, usize), String> {
    use meerkat_machine_schema::Update as U;
    let mut closes = 0;
    let mut binds = 0;
    for update in updates {
        match update {
            U::Conditional {
                then_updates,
                else_updates,
                ..
            } => {
                preserves(then_updates, guards, refuter, true)?;
                preserves(else_updates, guards, refuter, true)?;
                continue;
            }
            U::ForEach { updates, .. } => {
                preserves(updates, guards, refuter, true)?;
                continue;
            }
            _ => {}
        }
        let f = match update {
            U::Assign { field, .. }
            | U::Increment { field, .. }
            | U::Decrement { field, .. }
            | U::MapInsert { field, .. }
            | U::MapIncrement { field, .. }
            | U::MapDecrement { field, .. }
            | U::MapRemove { field, .. }
            | U::SetInsert { field, .. }
            | U::SetRemove { field, .. }
            | U::SeqAppend { field, .. }
            | U::SeqPrepend { field, .. }
            | U::SeqPopFront { field, .. }
            | U::SeqRemoveValue { field, .. }
            | U::SeqRemoveAll { field, .. } => field.as_str(),
            _ => unreachable!(),
        };
        if ![CLOSED, REVOKED, BOUND].contains(&f) {
            continue;
        }
        match update {
            U::MapRemove { .. } if f == CLOSED || f == BOUND => {}
            U::Assign {
                expr: Expr::EmptyMap,
                ..
            } if f == CLOSED || f == BOUND => {}
            U::SetInsert { .. } if f == REVOKED => {}
            U::MapInsert {
                key,
                value: Expr::NamedVariant { enum_name, variant },
                ..
            } if f == CLOSED
                && !nested
                && enum_name.as_str() == "LiveClosePublicStatus"
                && variant.as_str() == "Closed" =>
            {
                if !matches!(key, Expr::Binding(_)) {
                    return Err("non-input close key".into());
                }
                if !updates
                    .iter()
                    .any(|u| matches!(u,U::MapRemove{field,key:k} if field.as_str()==BOUND&&k==key))
                {
                    return Err("close lacks same-key unbind".into());
                }
                if !updates.iter().any(
                    |u| matches!(u,U::SetInsert{field,value:k} if field.as_str()==REVOKED&&k==key),
                ) {
                    return Err("close lacks same-key revoke".into());
                }
                closes += 1;
            }
            U::MapInsert { key, .. } if f == BOUND && !nested => {
                if !matches!(key, Expr::Binding(_)) {
                    return Err("non-input bind key".into());
                }
                let revoked = Expr::Contains {
                    collection: Box::new(field(REVOKED)),
                    value: Box::new(key.clone()),
                };
                if !refuter.refutes(guards, &[revoked]) {
                    return Err("binding does not exclude revoked key".into());
                }
                binds += 1;
            }
            _ => return Err(format!("unsupported update {update:?}")),
        }
    }
    // The guard is evaluated against the old revoked set. A transition
    // that both closes and binds could pass it before revoking the key and
    // then reinsert the binding after the close's removal. The narrow proof
    // admits one insertion only; mixed or repeated writes need a stronger
    // argument about update ordering and identity.
    if closes + binds > 1 {
        return Err("multiple close/bind insertions need a stronger proof".into());
    }
    Ok((closes, binds))
}

#[test]
fn live_closed_declared_induction_refuses_mixed_and_repeated_insertions() {
    use meerkat_machine_schema::Update as U;
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let refuter = Refuter {
        helpers: &schema.helpers,
    };
    let close = schema
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "RecordLiveCloseClosedIdle")
        .expect("close arm");
    let bind = schema
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "ResolveLiveOpenAdmissionAcceptedIdle")
        .expect("bind arm");
    let insertion = |arm: &TransitionSchema, name: &str| {
        arm.updates
            .iter()
            .find(|update| matches!(update, U::MapInsert { field, .. } if field.as_str() == name))
            .expect("insertion")
            .clone()
    };
    let old_unrevoked = Expr::Not(Box::new(Expr::Contains {
        collection: Box::new(field(REVOKED)),
        value: Box::new(Expr::Binding("channel_id".into())),
    }));
    let guards = refuter.facts(&old_unrevoked);
    for (arm, name, added) in [
        (close, "close followed by bind", insertion(bind, BOUND)),
        (close, "two close writes", insertion(close, CLOSED)),
        (bind, "two binding writes", insertion(bind, BOUND)),
    ] {
        assert!(preserves(&arm.updates, &guards, &refuter, false).is_ok());
        let mut updates = arm.updates.clone();
        updates.push(added);
        assert!(
            preserves(&updates, &guards, &refuter, false).is_err(),
            "{name}"
        );
    }
}
#[test]
fn live_closed_declared_induction_checks_every_update_and_required_guard() {
    use meerkat_machine_schema::Update as U;
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    for (name, empty) in [
        (CLOSED, Expr::EmptyMap),
        (BOUND, Expr::EmptyMap),
        (REVOKED, Expr::EmptySet),
    ] {
        let init = schema
            .state
            .init
            .fields
            .iter()
            .find(|i| i.field.as_str() == name)
            .expect("initializer");
        assert_eq!(init.expr, empty);
    }
    let refuter = Refuter {
        helpers: &schema.helpers,
    };
    let (mut closes, mut binds, mut mutants) = (0, 0, 0);
    for arm in &schema.transitions {
        let guards = refuter.arm_facts(arm);
        let (c, b) = preserves(&arm.updates, &guards, &refuter, false)
            .unwrap_or_else(|e| panic!("{}: {e}", arm.name));
        closes += c;
        binds += b;
        if c + b > 0 {
            eprintln!("live-close writer {}: close={c}, bind={b}", arm.name);
        }
        if c > 0 {
            for missing in [BOUND, REVOKED] {
                let mut updates = arm.updates.clone();
                updates.retain(|u|!matches!(u,U::MapRemove{field,..}|U::SetInsert{field,..} if field.as_str()==missing));
                assert!(preserves(&updates, &guards, &refuter, false).is_err());
                mutants += 1;
                let mut updates = arm.updates.clone();
                for u in &mut updates {
                    match u {
                        U::MapRemove { field, key } if field.as_str() == missing => {
                            *key = Expr::Binding("other_channel".into());
                        }
                        U::SetInsert { field, value } if field.as_str() == missing => {
                            *value = Expr::Binding("other_channel".into());
                        }
                        _ => {}
                    }
                }
                assert!(preserves(&updates, &guards, &refuter, false).is_err());
                mutants += 1;
            }
        }
        if b > 0 {
            let mut changed = arm.clone();
            changed
                .guards
                .retain(|g| g.name != "channel_id_not_revoked");
            assert!(
                preserves(
                    &changed.updates,
                    &refuter.arm_facts(&changed),
                    &refuter,
                    false
                )
                .is_err()
            );
            mutants += 1;
        }
    }
    assert_eq!((closes, binds, mutants), (5, 3, 23));
    eprintln!(
        "closed declared induction: {} transitions, {closes} close writers, {binds} guarded binding writers, {mutants} rejected mutants",
        schema.transitions.len()
    );
}

// The retained pre-declaration control accepted all64 states. The declared
// contract admits exactly25 and rejects39 by this invariant, without repair.
// These synthetic full states are not serialized durable-store fixtures.
#[test]
fn live_closed_declared_recovery_boundary_is_25_accepted_39_rejected() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        LiveClosePublicStatus, LiveExecutionChannelPhase, MeerkatMachineAuthority,
        MeerkatMachineInput, MeerkatMachineMutator, MeerkatMachineSignal,
        MeerkatMachineTransitionError, SessionId,
    };
    let mut authority = MeerkatMachineAuthority::new();
    authority
        .apply_signal(MeerkatMachineSignal::Initialize)
        .expect("initialize");
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::RegisterSession {
            session_id: SessionId("session-1".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: Default::default(),
        },
    )
    .expect("register");
    let (mut accepted, mut rejected) = (0, 0);
    for bits in 0u8..64 {
        let member = |set: usize, key: usize| bits & (1 << (2 * set + key)) != 0;
        let mut state = authority.state().clone();
        for (key, channel) in ["channel-a", "channel-b"].into_iter().enumerate() {
            if member(0, key) {
                state
                    .live_close_status_by_channel
                    .insert(channel.into(), LiveClosePublicStatus::Closed);
            }
            if member(1, key) {
                state.live_revoked_execution_channels.insert(channel.into());
                state
                    .live_execution_phase_by_channel
                    .insert(channel.into(), LiveExecutionChannelPhase::Revoked);
            }
            if member(2, key) {
                state
                    .live_channel_session_by_channel
                    .insert(channel.into(), "session-1".into());
            }
        }
        let valid = (0..2).all(|key| !member(0, key) || (member(1, key) && !member(2, key)));
        match MeerkatMachineAuthority::recover_from_state(state) {
            Ok(_) if valid => accepted += 1,
            Err(MeerkatMachineTransitionError::RecoveredStateInvariantRejected {
                invariant,
                ..
            }) if !valid => {
                assert_eq!(
                    invariant, INVARIANT,
                    "state {bits}: reject for the exact new invariant"
                );
                rejected += 1;
            }
            Ok(_) => panic!("state {bits}: inconsistent closed custody was accepted"),
            Err(error) => panic!("state {bits}: unexpected recovery rejection: {error}"),
        }
    }
    assert_eq!((accepted, rejected), (25, 39));
    eprintln!("live-close recovery boundary: {accepted} accepted, {rejected} rejected");
}
