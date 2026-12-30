//! Prove that separating a stored phase from each guard preserves its predicate.
//!
//! Phase extraction and guard stripping are different operations: unioning the
//! phase sets of `P || data` does not permit deleting `P` from the expression.
//! Check their composition before emitting either Rust or a schema. This is a
//! structural proof, not a solver for relationships between arbitrary data atoms.

use crate::ast::{ExprDef, MachineDef, TransitionDef};
use crate::gen_schema::{PhaseSet, compute_phase_set_stored, strip_phase_guards};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Predicate {
    Constant(bool),
    Atom(usize),
    Not(Box<Self>),
    And(Vec<Self>),
    Or(Vec<Self>),
}

impl Predicate {
    fn negate(self) -> Self {
        match self {
            Self::Constant(value) => Self::Constant(!value),
            Self::Not(inner) => *inner,
            other => Self::Not(Box::new(other)),
        }
    }

    fn join(conjunction: bool, terms: impl IntoIterator<Item = Self>) -> Self {
        let mut result = Vec::new();
        for term in terms {
            match term {
                Self::Constant(value) if value != conjunction => {
                    return Self::Constant(value);
                }
                Self::Constant(_) => {}
                Self::And(nested) if conjunction => result.extend(nested),
                Self::Or(nested) if !conjunction => result.extend(nested),
                other => result.push(other),
            }
        }
        result.sort();
        result.dedup();
        if result
            .iter()
            .any(|term| result.binary_search(&term.clone().negate()).is_ok())
        {
            return Self::Constant(!conjunction);
        }
        match result.len() {
            0 => Self::Constant(conjunction),
            1 => result.remove(0),
            _ if conjunction => Self::And(result),
            _ => Self::Or(result),
        }
    }
}

struct Proof<'a> {
    def: &'a MachineDef,
    phase: &'a str,
    atoms: Vec<ExprDef>,
}

impl Proof<'_> {
    fn phase_operand(&self, expr: &ExprDef, parameters: &[syn::Ident]) -> bool {
        match expr {
            ExprDef::CurrentPhase => true,
            ExprDef::Field(name) => self.def.phase_field_name() == Some(name),
            ExprDef::Binding(name) => parameters.contains(name),
            _ => false,
        }
    }

    fn predicate(
        &mut self,
        expr: &ExprDef,
        phase_parameters: &[syn::Ident],
    ) -> Result<Predicate, String> {
        match expr {
            ExprDef::Bool(value) => Ok(Predicate::Constant(*value)),
            ExprDef::Not(inner) => Ok(self.predicate(inner, phase_parameters)?.negate()),
            ExprDef::And(terms) | ExprDef::Or(terms) => {
                let terms = terms
                    .iter()
                    .map(|term| self.predicate(term, phase_parameters))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Predicate::join(matches!(expr, ExprDef::And(_)), terms))
            }
            ExprDef::Eq(left, right) | ExprDef::Neq(left, right) => {
                let literal = if self.phase_operand(left, phase_parameters) {
                    Some(right)
                } else if self.phase_operand(right, phase_parameters) {
                    Some(left)
                } else {
                    None
                };
                if let Some(literal) = literal {
                    let ExprDef::Phase(variant) = literal.as_ref() else {
                        return Err("a phase comparison must use a Phase::Variant literal".into());
                    };
                    let equal = variant == self.phase;
                    return Ok(Predicate::Constant(if matches!(expr, ExprDef::Eq(..)) {
                        equal
                    } else {
                        !equal
                    }));
                }
                let boolean = match (left.as_ref(), right.as_ref()) {
                    (ExprDef::Bool(value), other) | (other, ExprDef::Bool(value)) => {
                        Some((*value, other))
                    }
                    _ => None,
                };
                if let Some((value, other)) = boolean {
                    let predicate = self.predicate(other, phase_parameters)?;
                    return Ok(if value == matches!(expr, ExprDef::Eq(..)) {
                        predicate
                    } else {
                        predicate.negate()
                    });
                }
                Ok(self.atom(expr))
            }
            ExprDef::Call { helper, args }
                if args
                    .iter()
                    .any(|arg| self.phase_operand(arg, phase_parameters)) =>
            {
                let definition = self
                    .def
                    .helpers
                    .iter()
                    .find(|candidate| candidate.name == *helper)
                    .ok_or_else(|| format!("unknown phase helper `{helper}`"))?;
                let parameters = definition
                    .params
                    .iter()
                    .zip(args)
                    .filter(|(_, argument)| self.phase_operand(argument, phase_parameters))
                    .map(|(parameter, _)| parameter.name.clone())
                    .collect::<Vec<_>>();
                let result = self.predicate(&definition.body, &parameters)?;
                if matches!(result, Predicate::Constant(_)) {
                    Ok(result)
                } else {
                    Err(format!(
                        "phase helper `{helper}` also depends on data; split the guard per phase"
                    ))
                }
            }
            _ => Ok(self.atom(expr)),
        }
    }

    fn atom(&mut self, expr: &ExprDef) -> Predicate {
        let index = self
            .atoms
            .iter()
            .position(|atom| atom == expr)
            .unwrap_or_else(|| {
                self.atoms.push(expr.clone());
                self.atoms.len() - 1
            });
        Predicate::Atom(index)
    }
}

pub(crate) fn validate_transition(
    def: &MachineDef,
    transition: &TransitionDef,
) -> Result<(), String> {
    if !def.is_stored_phase() {
        return Ok(());
    }
    for (index, guard) in transition.guards.iter().enumerate() {
        let source_phases = compute_phase_set_stored(def, &guard.expr);
        let lowered = strip_phase_guards(def, &guard.expr);
        if matches!(source_phases, PhaseSet::All) && lowered.as_ref() == Some(&guard.expr) {
            continue;
        }
        for phase in &def.phase_enum.variants {
            let phase = phase.to_string();
            let mut proof = Proof {
                def,
                phase: &phase,
                atoms: Vec::new(),
            };
            let original = proof.predicate(&guard.expr, &[])?;
            let admitted = match &source_phases {
                PhaseSet::All => true,
                PhaseSet::Only(phases) => phases.contains(&phase),
                PhaseSet::Unanalyzable(reason) => return Err(reason.clone()),
            };
            let modeled = if admitted {
                match &lowered {
                    Some(expr) => proof.predicate(expr, &[])?,
                    None => Predicate::Constant(true),
                }
            } else {
                Predicate::Constant(false)
            };
            if original != modeled {
                let name = if guard.name.is_empty() {
                    format!("#{}", index + 1)
                } else {
                    format!("`{}`", guard.name)
                };
                return Err(format!(
                    "transition `{}` guard {name}: unsupported mixed phase/data OR or NOT; \
                     phase extraction and guard stripping do not preserve the predicate in phase \
                     `{phase}`. Split this guard into per-phase transitions or factor the phase \
                     condition into a separate conjunct",
                    transition.name
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    fn machine(guard: &str) -> proc_macro2::TokenStream {
        format!(
            r#"
            machine PhaseProof {{
                version: 1,
                rust: "test" / "phase_proof",
                state {{ status: ProofPhase, ready: bool, other: bool, }}
                init(A) {{ ready = false, other = false, }}
                terminal []
                phase ProofPhase {{ A, B, C, }}
                input ProofInput {{ Check, }}
                effect ProofEffect {{ Checked, }}
                disposition Checked => local seam NoOwnerRealization,
                transition Check {{
                    on input Check
                    guard "phase_data" {{ {guard} }}
                    update {{}}
                    to A
                    emit Checked
                }}
            }}
            "#
        )
        .parse()
        .expect("test machine tokens")
    }

    #[test]
    fn rejects_phase_data_correlation_before_generation() {
        for guard in [
            "(self.status == Phase::A && self.ready) || (self.status != Phase::A && !self.ready)",
            "self.status == Phase::A || self.ready",
            "!(self.status == Phase::A && self.ready)",
            "self.status == Phase::A || false",
        ] {
            let error = crate::expand_machine(machine(guard))
                .expect_err(guard)
                .to_string();
            assert!(
                error.contains("transition `Check` guard `phase_data`"),
                "{error}"
            );
            assert!(
                error.contains("unsupported mixed phase/data OR or NOT"),
                "{error}"
            );
        }
    }

    #[test]
    fn accepts_pure_phase_and_factorable_guards() {
        for guard in [
            "self.status == Phase::A || self.status == Phase::B",
            "!(self.status == Phase::A || self.status == Phase::B)",
            "(self.status == Phase::A || self.status == Phase::B) && self.ready",
            "(self.status == Phase::A && self.ready) || (self.status == Phase::B && self.ready)",
            "(self.status == Phase::A && self.ready) || (self.status == Phase::A && self.other)",
            "!(self.status == Phase::A || self.ready)",
            "self.status == Phase::A || true",
            "(self.status == Phase::A && self.ready) || (self.status == Phase::B && self.ready == true)",
            "!(self.status == Phase::A && (self.ready || !self.ready))",
        ] {
            crate::expand_machine(machine(guard))
                .unwrap_or_else(|error| panic!("{guard}: {error}"));
        }
    }
}
