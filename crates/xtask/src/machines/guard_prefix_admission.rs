// Tool-private admission over the single shared compiler implementation.
#![deny(dead_code)]

use super::*;

/// An ephemeral schedule justified by these exact canonical verification inputs.
/// The checked-in companion and standalone renderers retain the original schedule.
#[derive(Debug)]
pub(crate) struct MachineGuardPrefixAdmission {
    pub(crate) model: String,
    pub(crate) profile: &'static str,
    /// Admitted transitions and their original, ordered parameter-domain roots.
    pub(crate) transitions: BTreeMap<String, Vec<String>>,
    /// Closed config assignments and model operator bodies used by the proof.
    pub(crate) domain_recipes: BTreeMap<String, String>,
    /// Actual non-forced quantifier names in evaluation order. Domain roots
    /// above and Checked action arguments retain their original positions.
    pub(crate) binding_orders: BTreeMap<String, Vec<String>>,
    /// Payloads proven absent from the complete Checked relation.
    pub(crate) dead_bindings: BTreeMap<String, Vec<String>>,
}

/// Prepare a companion only when all three incoming files are byte-identical to
/// this schema's canonical output. In particular, never erase a caller's model,
/// config alias, or companion mutation. Unsupported domains keep their original
/// transition schedule; an entirely unsupported input returns `None`.
///
/// This schedule is for exhaustive safety exploration of the generated
/// `ExclusivitySpec`. Guard scheduling preserves every parameter tuple and its
/// guard order. Separately certified unused payloads may use one in-domain value:
/// this preserves the full state/action relation and evaluation-error presence,
/// but not duplicate-successor multiplicities or generated-state counts. This
/// applies only to the generated TLA/Checked relation; runtime emitted effects
/// may use those payloads and are unchanged, not covered by this equivalence.
/// It does not preserve which of several invalid tuples reports first, and is not a Boolean-existential,
/// `ENABLED`, fairness, simulation or witness-order equivalence contract.
pub(crate) fn render_machine_guard_prefix_admission(
    schema: &MachineSchema,
    actual_model: &str,
    actual_companion: &str,
    actual_cfg: &str,
) -> Result<Option<MachineGuardPrefixAdmission>, CompositionTlaError> {
    CanonicalGuardPrefixInputs::new(schema)?.admit(actual_model, actual_companion, actual_cfg)
}

/// One invocation's canonical inputs, inseparable from the schema that rendered them.
/// No shared or persistent cache: every admission still creates fresh proof state.
pub(crate) struct CanonicalGuardPrefixInputs<'a> {
    schema: &'a MachineSchema,
    canonical: MachineVerificationArtifacts,
}

impl<'a> CanonicalGuardPrefixInputs<'a> {
    pub(crate) fn new(schema: &'a MachineSchema) -> Result<Self, CompositionTlaError> {
        Ok(Self {
            schema,
            canonical: render_machine_verification_artifacts(schema)?,
        })
    }

    pub(crate) fn matches(
        &self,
        model: &str,
        companion: &str,
        ci_config: &str,
        deep_config: &str,
    ) -> bool {
        self.canonical.model == model
            && self.canonical.exclusivity_model == companion
            && self.canonical.exclusivity_ci_cfg == ci_config
            && self.canonical.exclusivity_deep_cfg == deep_config
    }

    pub(crate) fn admit(
        &self,
        actual_model: &str,
        actual_companion: &str,
        actual_cfg: &str,
    ) -> Result<Option<MachineGuardPrefixAdmission>, CompositionTlaError> {
        use super::guard_prefix_domains::DomainResolver;

        let schema = self.schema;
        let canonical = &self.canonical;
        if actual_model != canonical.model || actual_companion != canonical.exclusivity_model {
            return Ok(None);
        }
        let profile = if actual_cfg == canonical.exclusivity_ci_cfg {
            "ci"
        } else if actual_cfg == canonical.exclusivity_deep_cfg {
            "deep"
        } else {
            return Ok(None);
        };
        let mut compiler = MachineTlaCompiler::new(schema);
        let mut resolver = DomainResolver::new(actual_model, actual_cfg);
        let mut transitions = BTreeMap::new();
        for transition in &schema.transitions {
            let binding_types = compiler.binding_type_map(transition);
            let forced = transition_forced_bool_literals(transition, &binding_types);
            let mut domains = Vec::new();
            let admitted = transition.on.bindings().iter().all(|binding| {
                let Some(ty) = binding_types.get(binding.as_str()) else {
                    return false;
                };
                let Some(expected) = guard_prefix_domain_kind(ty, &compiler.named_bindings) else {
                    return false;
                };
                let mut domain = compiler.binding_domain_for_binding(
                    trigger_input_variant(transition),
                    binding.as_str(),
                    ty,
                );
                if !forced.contains_key(binding.as_str())
                    && transition_uses_tlc_representative_payload(schema, transition)
                {
                    domain = tlc_representative_domain(domain);
                }
                let Some(proved) = resolver.resolve(&domain) else {
                    return false;
                };
                if !proved.nonempty || !guard_prefix_kind_matches(&proved.kind, &expected) {
                    return false;
                }
                // These checks remain after the quantifiers in the emitted action.
                // Only a proved-true membership can be crossed by an early guard.
                if let Some(value) = forced.get(binding.as_str())
                    && proved.bool_values & if *value { 2 } else { 1 } == 0
                {
                    return false;
                }
                domains.push(domain);
                true
            });
            if admitted {
                compiler
                    .guard_prefix_admitted
                    .insert(transition.name.to_string());
                compiler.guard_binding_orders.insert(
                    transition.name.to_string(),
                    compiler.dependency_binding_order(transition),
                );
                let dead =
                    compiler.certified_dead_bindings(transition, &domains, &resolver.used_recipes);
                if !dead.is_empty() {
                    compiler
                        .guard_dead_bindings
                        .insert(transition.name.to_string(), dead);
                }
                if compiler.guard_prefix_cuts(transition).is_empty() {
                    compiler
                        .guard_prefix_admitted
                        .remove(transition.name.as_str());
                    if !compiler
                        .guard_dead_bindings
                        .contains_key(transition.name.as_str())
                    {
                        compiler
                            .guard_binding_orders
                            .remove(transition.name.as_str());
                    }
                }
                if compiler
                    .guard_prefix_admitted
                    .contains(transition.name.as_str())
                    || compiler
                        .guard_dead_bindings
                        .contains_key(transition.name.as_str())
                {
                    transitions.insert(transition.name.to_string(), domains);
                }
            }
        }
        if transitions.is_empty() {
            return Ok(None);
        }
        let names = ExclusivityNames::new(schema, actual_model);
        Ok(Some(MachineGuardPrefixAdmission {
            model: compiler.render_exclusivity(&names)?,
            profile,
            transitions,
            domain_recipes: resolver.used_recipes,
            binding_orders: compiler.guard_binding_orders.clone(),
            dead_bindings: compiler
                .guard_dead_bindings
                .iter()
                .map(|(name, bindings)| (name.clone(), bindings.iter().cloned().collect()))
                .collect(),
        }))
    }
}

fn guard_prefix_domain_kind(
    ty: &TypeRef,
    named: &BTreeMap<String, meerkat_machine_schema::RustTypeAtom>,
) -> Option<super::guard_prefix_domains::DomainKind> {
    use super::guard_prefix_domains::DomainKind;
    use meerkat_machine_schema::RustTypeAtom;
    match ty {
        TypeRef::Bool => Some(DomainKind::Bool),
        TypeRef::U32 | TypeRef::U64 => Some(DomainKind::Number),
        TypeRef::String => Some(DomainKind::String),
        TypeRef::Named(_) | TypeRef::Enum(_) => match named.get(match ty {
            TypeRef::Named(name) => name.as_str(),
            TypeRef::Enum(name) => name.as_str(),
            _ => return None,
        })? {
            RustTypeAtom::U64 | RustTypeAtom::U32 | RustTypeAtom::U16 | RustTypeAtom::U8 => {
                Some(DomainKind::Number)
            }
            RustTypeAtom::Bool => Some(DomainKind::Bool),
            RustTypeAtom::String | RustTypeAtom::StringEnum { .. } | RustTypeAtom::TypePath(_) => {
                Some(DomainKind::String)
            }
            RustTypeAtom::TypePathEnum {
                structural_variants,
                ..
            } if structural_variants.is_empty() => Some(DomainKind::String),
            _ => None,
        },
        TypeRef::Option(inner) => {
            let inner = guard_prefix_domain_kind(inner, named)?;
            (!matches!(inner, DomainKind::Option(_) | DomainKind::Map(_, _)))
                .then(|| DomainKind::Option(Box::new(inner)))
        }
        TypeRef::Map(key, value) => {
            let key = guard_prefix_domain_kind(key, named)?;
            let value = guard_prefix_domain_kind(value, named)?;
            [&key, &value]
                .iter()
                .all(|kind| {
                    matches!(
                        kind,
                        DomainKind::Bool | DomainKind::Number | DomainKind::String
                    )
                })
                .then(|| DomainKind::Map(Box::new(key), Box::new(value)))
        }
        TypeRef::Seq(_) | TypeRef::Set(_) => None,
    }
}

fn guard_prefix_kind_matches(
    actual: &super::guard_prefix_domains::DomainKind,
    expected: &super::guard_prefix_domains::DomainKind,
) -> bool {
    use super::guard_prefix_domains::DomainKind;
    match (actual, expected) {
        (DomainKind::Option(actual), DomainKind::Option(expected)) => {
            **actual == DomainKind::Empty || actual == expected
        }
        (
            DomainKind::Map(actual_key, actual_value),
            DomainKind::Map(expected_key, expected_value),
        ) => {
            (**actual_key == DomainKind::Empty || actual_key == expected_key)
                && (**actual_value == DomainKind::Empty || actual_value == expected_value)
        }
        _ => actual == expected,
    }
}

impl MachineTlaCompiler<'_> {
    /// Quantify a guard's dependencies before parameters it does not read. All
    /// admitted domains are independent, finite, total and nonempty. This is a
    /// bijection of the original tuples, not a smaller parameter product.
    /// Unknown dependencies stop the schedule here: bind all remaining names
    /// in declaration order before evaluating that guard in Checked.
    fn dependency_binding_order(&self, transition: &TransitionSchema) -> Vec<String> {
        let binding_types = self.binding_type_map(transition);
        let forced = transition_forced_bool_literals(transition, &binding_types);
        let declared = transition
            .on
            .bindings()
            .iter()
            .filter(|binding| !forced.contains_key(binding.as_str()))
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let inputs = transition
            .on
            .bindings()
            .iter()
            .map(|binding| binding.as_str())
            .collect::<BTreeSet<_>>();
        let mut order = Vec::new();
        let mut bound = BTreeSet::new();
        for guard in &transition.guards {
            if !guard_dependencies_known(&guard.expr, &inputs, &BTreeSet::new()) {
                break;
            }
            for binding in &declared {
                if expr_uses_binding(&guard.expr, binding) && bound.insert(binding.clone()) {
                    order.push(binding.clone());
                }
            }
        }
        for binding in declared {
            if bound.insert(binding.clone()) {
                order.push(binding);
            }
        }
        order
    }
}

#[cfg(test)]
mod map_domain_tests {
    use super::super::guard_prefix_domains::DomainKind;
    use super::*;

    #[test]
    fn map_binding_kind_requires_scalar_components_and_preserves_type_matching() {
        let named = BTreeMap::new();
        let map = TypeRef::Map(Box::new(TypeRef::String), Box::new(TypeRef::U64));
        let expected = guard_prefix_domain_kind(&map, &named).expect("scalar map");
        assert!(guard_prefix_kind_matches(
            &DomainKind::Map(Box::new(DomainKind::String), Box::new(DomainKind::Number)),
            &expected,
        ));
        for (key, value) in [
            (DomainKind::Empty, DomainKind::Number),
            (DomainKind::String, DomainKind::Empty),
            (DomainKind::Empty, DomainKind::Empty),
        ] {
            assert!(guard_prefix_kind_matches(
                &DomainKind::Map(Box::new(key), Box::new(value)),
                &expected
            ));
        }
        for (key, value) in [
            (DomainKind::Number, DomainKind::Number),
            (DomainKind::String, DomainKind::String),
        ] {
            assert!(!guard_prefix_kind_matches(
                &DomainKind::Map(Box::new(key), Box::new(value)),
                &expected
            ));
        }
        for ty in [
            TypeRef::Option(Box::new(map.clone())),
            TypeRef::Map(Box::new(map.clone()), Box::new(TypeRef::U64)),
            TypeRef::Map(Box::new(TypeRef::String), Box::new(map)),
            TypeRef::Map(
                Box::new(TypeRef::String),
                Box::new(TypeRef::Option(Box::new(TypeRef::U64))),
            ),
            TypeRef::Set(Box::new(TypeRef::U64)),
            TypeRef::Seq(Box::new(TypeRef::U64)),
        ] {
            assert!(
                guard_prefix_domain_kind(&ty, &named).is_none(),
                "unsupported {ty:?}"
            );
        }
    }
}
