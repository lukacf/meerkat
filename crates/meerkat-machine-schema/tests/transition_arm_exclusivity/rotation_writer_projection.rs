//! Source-derived finite projection supporting the algebraic writer proof.
//! Unknown unrelated guards are weakened, never assumed false. Every update
//! touching the three invariant fields must have an explicitly handled shape.
use meerkat_machine_schema::{Expr, MachineSchema, TransitionSchema, Update};
use std::collections::{BTreeMap, BTreeSet};
const ID: &str = "supervisor_rotation_operation_id";
const PHASE: &str = "supervisor_rotation_phase";
const HISTORY: &str = "supervisor_rotation_terminal_phases";
const INVARIANT: &str = "supervisor_rotation_pending_excludes_terminal_receipt";
#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Bool(bool),
    Atom(String),
    Optional(Option<String>),
    Map(BTreeMap<String, String>),
}
#[derive(Clone, Debug)]
struct Projection {
    id: Option<String>,
    phase: Option<String>,
    route: Option<(&'static str, &'static str)>,
    history: BTreeMap<String, String>,
}
fn protected(field: &str) -> bool {
    [ID, PHASE, HISTORY].contains(&field)
}
fn atom(value: Value) -> String {
    let Value::Atom(value) = value else {
        panic!("expected atom")
    };
    value
}
fn truth(value: Option<Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(v)) => Some(v),
        None => None,
        other => panic!("expected bool: {other:?}"),
    }
}
fn evaluate(expr: &Expr, state: &Projection, input_id: &str, input_phase: &str) -> Option<Value> {
    let eval = |e| evaluate(e, state, input_id, input_phase);
    Some(match expr {
        Expr::Bool(v) => Value::Bool(*v),
        Expr::String(v) | Expr::Variant(v) => Value::Atom(v.clone()),
        Expr::NamedVariant { variant, .. } => Value::Atom(variant.as_str().into()),
        Expr::Binding(name) => Value::Atom(
            match name.as_str() {
                "operation_id" => input_id,
                "phase" => input_phase,
                "name" if state.route.is_some() => "new-name",
                "address" if state.route.is_some() => "new-address",
                _ => return None,
            }
            .into(),
        ),
        Expr::Field(field) => match field.as_str() {
            ID => Value::Optional(state.id.clone()),
            PHASE => Value::Optional(state.phase.clone()),
            HISTORY => Value::Map(state.history.clone()),
            "supervisor_bound_name" => Value::Optional(Some(state.route?.0.into())),
            "supervisor_bound_address" => Value::Optional(Some(state.route?.1.into())),
            _ => return None,
        },
        Expr::None => Value::Optional(None),
        Expr::Some(e) => Value::Optional(Some(atom(eval(e)?))),
        Expr::FieldAccess { base, field } if field.as_str() == "value" => {
            let Value::Optional(value) = eval(base)? else {
                panic!("option payload")
            };
            Value::Atom(value?)
        }
        Expr::MapGet { map, key } => {
            let value = eval(map)?;
            match value {
                Value::Optional(value) if eval(key) == Some(Value::Atom("value".into())) => {
                    Value::Atom(value?)
                }
                _ => return None,
            }
        }
        Expr::Eq(a, b) => Value::Bool(eval(a)? == eval(b)?),
        Expr::Neq(a, b) => Value::Bool(eval(a)? != eval(b)?),
        Expr::Not(e) => Value::Bool(!truth(eval(e))?),
        Expr::And(parts) | Expr::Or(parts) => {
            let and = matches!(expr, Expr::And(_));
            let mut unknown = false;
            for part in parts {
                match truth(eval(part)) {
                    Some(value) if value != and => return Some(Value::Bool(!and)),
                    Some(_) => {}
                    None => unknown = true,
                }
            }
            if unknown {
                return None;
            }
            Value::Bool(and)
        }
        Expr::MapContainsKey { map, key } => {
            let Value::Map(map) = eval(map)? else {
                panic!("map membership")
            };
            Value::Bool(map.contains_key(&atom(eval(key)?)))
        }
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => eval(if truth(eval(condition))? {
            then_expr
        } else {
            else_expr
        })?,
        _ => return None,
    })
}
fn touched(updates: &[Update]) -> BTreeSet<String> {
    let mut fields = BTreeSet::new();
    for update in updates {
        match update {
            Update::Conditional {
                then_updates,
                else_updates,
                ..
            } => {
                fields.extend(touched(then_updates));
                fields.extend(touched(else_updates));
            }
            Update::ForEach { updates, .. } => fields.extend(touched(updates)),
            Update::Assign { field, .. }
            | Update::Increment { field, .. }
            | Update::Decrement { field, .. }
            | Update::MapInsert { field, .. }
            | Update::MapIncrement { field, .. }
            | Update::MapDecrement { field, .. }
            | Update::MapRemove { field, .. }
            | Update::SetInsert { field, .. }
            | Update::SetRemove { field, .. }
            | Update::SeqAppend { field, .. }
            | Update::SeqPrepend { field, .. }
            | Update::SeqPopFront { field }
            | Update::SeqRemoveValue { field, .. }
            | Update::SeqRemoveAll { field, .. } => {
                if protected(field.as_str()) {
                    fields.insert(field.as_str().into());
                }
            }
        }
    }
    fields
}
fn project(updates: &[Update], state: &mut Projection, input_id: &str, input_phase: &str) {
    for update in updates {
        match update {
            Update::Conditional {
                condition,
                then_updates,
                else_updates,
            } if !touched(then_updates).is_empty() || !touched(else_updates).is_empty() => {
                let choice = truth(evaluate(condition, state, input_id, input_phase))
                    .expect("every relevant update condition is interpreted");
                project(
                    if choice { then_updates } else { else_updates },
                    state,
                    input_id,
                    input_phase,
                );
            }
            Update::Assign { field, expr } if protected(field.as_str()) => {
                let Value::Optional(value) = evaluate(expr, state, input_id, input_phase)
                    .expect("assigned expression is interpreted")
                else {
                    panic!("option assignment")
                };
                match field.as_str() {
                    ID => state.id = value,
                    PHASE => state.phase = value,
                    _ => panic!("unreviewed protected assignment"),
                }
            }
            Update::MapInsert { field, key, value } if field.as_str() == HISTORY => {
                let key = atom(evaluate(key, state, input_id, input_phase).expect("insert key"));
                let value =
                    atom(evaluate(value, state, input_id, input_phase).expect("insert value"));
                state.history.insert(key, value);
            }
            _ => assert!(
                touched(std::slice::from_ref(update)).is_empty(),
                "unreviewed protected update: {update:?}"
            ),
        }
    }
}
fn witnesses(schema: &MachineSchema, transition: &TransitionSchema) -> usize {
    let invariant = &schema
        .invariants
        .iter()
        .find(|i| i.name == INVARIANT)
        .expect("declared invariant")
        .expr;
    // The route update reads each old field only for equality to its input.
    // Keep all four outcomes independent of operation ID, phase and history.
    let routes: &[_] = if transition
        .name
        .as_str()
        .starts_with("RefreshSupervisorBindingRoute")
    {
        &[
            Some(("old-name", "old-address")),
            Some(("new-name", "old-address")),
            Some(("old-name", "new-address")),
            Some(("new-name", "new-address")),
        ]
    } else {
        &[None]
    };
    let mut failures = 0;
    for id in [None, Some("a"), Some("b"), Some("c")] {
        for phase in [
            None,
            Some("PreviousRevokePending"),
            Some("NextPublishPending"),
            Some("Completed"),
            Some("Rejected"),
        ] {
            for mask in 0..8 {
                let state = Projection {
                    id: id.map(str::to_owned),
                    phase: phase.map(str::to_owned),
                    route: None,
                    history: ["a", "b", "c"]
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| mask & (1 << i) != 0)
                        .map(|(_, id)| (id.into(), "Completed".into()))
                        .collect(),
                };
                if !truth(evaluate(invariant, &state, "a", "Completed"))
                    .expect("entire pre-state invariant is interpreted")
                {
                    continue;
                }
                for input_id in ["a", "b", "c"] {
                    for input_phase in [
                        "PreviousRevokePending",
                        "NextPublishPending",
                        "Completed",
                        "Rejected",
                    ] {
                        // Unknown guard conjuncts may admit more states, never fewer.
                        if transition.guards.iter().any(|g| {
                            truth(evaluate(&g.expr, &state, input_id, input_phase)) == Some(false)
                        }) {
                            continue;
                        }
                        for &route in routes {
                            let mut after = state.clone();
                            after.route = route;
                            project(&transition.updates, &mut after, input_id, input_phase);
                            if !truth(evaluate(invariant, &after, input_id, input_phase))
                                .expect("entire post-state invariant is interpreted")
                            {
                                failures += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    failures
}
#[test]
fn all_rotation_writers_preserve_the_declared_relation_and_both_recovery_guards_are_needed() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    for (name, empty) in [
        (ID, Expr::None),
        (PHASE, Expr::None),
        (HISTORY, Expr::EmptyMap),
    ] {
        let init = schema
            .state
            .init
            .fields
            .iter()
            .find(|entry| entry.field.as_str() == name)
            .expect("protected initializer");
        assert_eq!(init.expr, empty, "Init establishes the relation");
    }
    let writers: Vec<_> = schema
        .transitions
        .iter()
        .filter(|t| !touched(&t.updates).is_empty())
        .collect();
    let expected = [
        ("RecoverSupervisorRotationOperation", 7),
        ("RecoverSupervisorRotationTerminalReceipt", 7),
        ("AuthorizeSupervisor", 5),
        ("RefreshSupervisorBindingRoute", 6),
        ("SubmitSupervisorRotationNew", 3),
        ("SubmitSupervisorRotationAdoptCurrent", 3),
        ("SubmitSupervisorRotationPersistPreflightRejected", 3),
        ("SubmitSupervisorRotationPersistRejected", 3),
        ("SupervisorRotationPreviousRevoked", 6),
        ("SupervisorRotationNextPublished", 6),
        ("RevokeSupervisor", 6),
    ];
    assert_eq!(
        writers.len(),
        55,
        "every real writer, including phase copies, is reviewed"
    );
    for (family, count) in expected {
        assert_eq!(
            writers
                .iter()
                .filter(|t| t.name.as_str().starts_with(family))
                .count(),
            count,
            "{family}"
        );
    }
    for writer in writers {
        assert_eq!(witnesses(&schema, writer), 0, "writer {}", writer.name);
        for guard in [
            "pending_operation_not_terminal",
            "receipt_does_not_complete_pending_operation",
        ] {
            if writer.guards.iter().any(|g| g.name == guard) {
                let mut mutant = writer.clone();
                mutant.guards.retain(|g| g.name != guard);
                assert!(
                    witnesses(&schema, &mutant) > 0,
                    "omitting {guard} must expose a violating source update in {}",
                    writer.name
                );
            }
        }
    }
}
