#![allow(clippy::expect_used)]

//! An empty resume is answered by one input per verdict: the released
//! `ResolveEmptyResumeRetirement`, or a keep input applied in its place while
//! a fact that keeps the registration is outstanding (a job of the session's
//! own agent still owed its end's turn; a job end that a run carried and no
//! completed run took). The runtime applies the one input it picked and has
//! no second question to fall back on, so a keep input must answer in every
//! phase, whatever the machine holds, with the released `KeepServing` verdict
//! and without writing state. The rows walk the session machine's definition,
//! so the rule holds for all five phases, which the bounded model audit of
//! the verdict reaches only in part.

use meerkat_machine_schema::identity::FieldId;
use meerkat_machine_schema::{
    Expr, Guard, MachineSchema, TransitionSchema, TriggerKind, Update, canonical_machine_schemas,
};

const KEEP_INPUTS: [&str; 2] = [
    "KeepEmptyResumeForStarterJob",
    "KeepEmptyResumeForCarriedJobEnd",
];
const PHASES: [&str; 5] = ["Idle", "Attached", "Running", "Retired", "Stopped"];
const VERDICT_EFFECT: &str = "EmptyResumeRetirementResolved";
const VERDICT_FIELD: &str = "verdict";
const KEEP_SERVING: &str = "KeepServing";

fn session_machine() -> MachineSchema {
    canonical_machine_schemas()
        .into_iter()
        .find(|machine| machine.machine.as_str() == "MeerkatMachine")
        .expect("MeerkatMachine")
}

fn arms<'a>(machine: &'a MachineSchema, input: &str) -> Vec<&'a TransitionSchema> {
    machine
        .transitions
        .iter()
        .filter(|transition| {
            transition.on.kind() == TriggerKind::Input && transition.on.variant_str() == input
        })
        .collect()
}

fn answers_keep_serving(transition: &TransitionSchema) -> bool {
    let [emit] = transition.emit.as_slice() else {
        return false;
    };
    if emit.variant.as_str() != VERDICT_EFFECT || emit.fields.len() != 1 {
        return false;
    }
    emit.fields.iter().all(|(field, expr)| {
        field.as_str() == VERDICT_FIELD
            && match expr {
                Expr::NamedVariant { variant, .. } => variant.as_str() == KEEP_SERVING,
                Expr::Variant(variant) => variant == KEEP_SERVING,
                _ => false,
            }
    })
}

/// What keeps `input` from being a keep input, by sentence. Empty when the
/// input answers `KeepServing` in each of the five phases, once, with no
/// guard, no update and the phase kept.
fn defects(machine: &MachineSchema, input: &str) -> Vec<String> {
    let arms = arms(machine, input);
    let mut found = Vec::new();
    for phase in PHASES {
        let answering = arms
            .iter()
            .filter(|arm| arm.from.iter().any(|from| from.as_str() == phase))
            .count();
        if answering != 1 {
            found.push(format!("{input}: {answering} arms answer in {phase}"));
        }
    }
    for arm in &arms {
        let name = arm.name.as_str();
        if let Some(other) = arm
            .from
            .iter()
            .find(|from| !PHASES.contains(&from.as_str()))
        {
            found.push(format!(
                "{name}: answers in the unnamed phase {}",
                other.as_str()
            ));
        }
        if arm.from.len() != 1 || arm.from[0] != arm.to {
            found.push(format!("{name}: does not keep its one phase"));
        }
        if !arm.on.bindings().is_empty() {
            found.push(format!("{name}: the input carries a member"));
        }
        if !arm.guards.is_empty() {
            found.push(format!("{name}: has a guard"));
        }
        if !arm.updates.is_empty() {
            found.push(format!("{name}: writes state"));
        }
        if !answers_keep_serving(arm) {
            found.push(format!("{name}: does not answer KeepServing alone"));
        }
    }
    found
}

#[test]
fn each_keep_input_of_an_empty_resume_answers_keep_serving_in_every_phase_and_writes_nothing() {
    let machine = session_machine();
    for input in KEEP_INPUTS {
        assert_eq!(
            arms(&machine, input).len(),
            PHASES.len(),
            "{input} has one arm for each phase"
        );
        let found = defects(&machine, input);
        assert!(found.is_empty(), "{found:?}");
    }
}

/// The walk refuses each way a keep input could stop answering: the same
/// walk over a copy of the machine in which one arm is given a guard, one
/// arm is taken out, or one arm is made to write, names that defect.
#[test]
fn a_keep_input_that_is_guarded_absent_in_a_phase_or_writing_is_refused() {
    for input in KEEP_INPUTS {
        let attached = format!("{input}Attached");
        let position = |machine: &MachineSchema| {
            machine
                .transitions
                .iter()
                .position(|transition| transition.name.as_str() == attached)
                .expect("the Attached arm")
        };

        let mut guarded = session_machine();
        let index = position(&guarded);
        guarded.transitions[index].guards.push(Guard {
            name: "seeded".to_string(),
            expr: Expr::Bool(false),
        });
        assert_eq!(
            defects(&guarded, input),
            vec![format!("{attached}: has a guard")]
        );

        let mut absent = session_machine();
        let index = position(&absent);
        absent.transitions.remove(index);
        assert_eq!(
            defects(&absent, input),
            vec![format!("{input}: 0 arms answer in Attached")]
        );

        let mut writing = session_machine();
        let index = position(&writing);
        writing.transitions[index].updates.push(Update::Assign {
            field: FieldId::parse("completion_agent_applied_cursor").expect("field slug"),
            expr: Expr::U64(0),
        });
        assert_eq!(
            defects(&writing, input),
            vec![format!("{attached}: writes state")]
        );
    }
}
