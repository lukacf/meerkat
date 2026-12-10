// Tool-private proof for replacing an unused finite payload enumeration.
#![deny(dead_code)]

use super::*;

/// Unknown helper bodies and all nested binders are deliberately unsupported.
/// In particular, a shadowed name is never confused with the input binding.
fn expression_inputs(expr: &Expr, inputs: &BTreeSet<&str>, used: &mut BTreeSet<String>) -> bool {
    match expr {
        Expr::Binding(name) => {
            if !inputs.contains(name.as_str()) {
                return false;
            }
            used.insert(name.clone());
            true
        }
        Expr::Call { .. } | Expr::Quantified { .. } => false,
        Expr::FieldAccess { base, .. }
        | Expr::EnumVariantIs { value: base, .. }
        | Expr::EnumStringSetPayload { value: base, .. }
        | Expr::Not(base)
        | Expr::Some(base)
        | Expr::Len(base)
        | Expr::Head(base)
        | Expr::MapKeys(base)
        | Expr::SeqElements(base) => expression_inputs(base, inputs, used),
        Expr::Eq(left, right)
        | Expr::Neq(left, right)
        | Expr::Lt(left, right)
        | Expr::Lte(left, right)
        | Expr::Gt(left, right)
        | Expr::Gte(left, right)
        | Expr::Add(left, right)
        | Expr::Sub(left, right)
        | Expr::MapGet {
            map: left,
            key: right,
        }
        | Expr::MapValue {
            map: left,
            key: right,
        }
        | Expr::MapContainsKey {
            map: left,
            key: right,
        }
        | Expr::Contains {
            collection: left,
            value: right,
        }
        | Expr::Count {
            collection: left,
            value: right,
        }
        | Expr::SeqStartsWith {
            seq: left,
            prefix: right,
        } => expression_inputs(left, inputs, used) && expression_inputs(right, inputs, used),
        Expr::And(terms) | Expr::Or(terms) | Expr::SeqLiteral(terms) => terms
            .iter()
            .all(|term| expression_inputs(term, inputs, used)),
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => {
            expression_inputs(condition, inputs, used)
                && expression_inputs(then_expr, inputs, used)
                && expression_inputs(else_expr, inputs, used)
        }
        Expr::MapLiteral(entries) => entries.iter().all(|(key, value)| {
            expression_inputs(key, inputs, used) && expression_inputs(value, inputs, used)
        }),
        Expr::Bool(_)
        | Expr::U64(_)
        | Expr::U64Max
        | Expr::String(_)
        | Expr::NamedVariant { .. }
        | Expr::EmptySet
        | Expr::EmptyMap
        | Expr::CurrentPhase
        | Expr::Phase(_)
        | Expr::Field(_)
        | Expr::Variant(_)
        | Expr::None => true,
    }
}

fn update_inputs(update: &Update, inputs: &BTreeSet<&str>, used: &mut BTreeSet<String>) -> bool {
    match update {
        Update::Assign { expr, .. } => expression_inputs(expr, inputs, used),
        Update::Increment { .. } | Update::Decrement { .. } | Update::SeqPopFront { .. } => true,
        Update::MapInsert { key, value, .. } => {
            expression_inputs(key, inputs, used) && expression_inputs(value, inputs, used)
        }
        Update::MapIncrement { key, .. }
        | Update::MapDecrement { key, .. }
        | Update::MapRemove { key, .. } => expression_inputs(key, inputs, used),
        Update::SetInsert { value, .. }
        | Update::SetRemove { value, .. }
        | Update::SeqAppend { value, .. }
        | Update::SeqRemoveValue { value, .. } => expression_inputs(value, inputs, used),
        Update::SeqPrepend { values, .. } | Update::SeqRemoveAll { values, .. } => {
            expression_inputs(values, inputs, used)
        }
        Update::Conditional {
            condition,
            then_updates,
            else_updates,
        } => {
            expression_inputs(condition, inputs, used)
                && then_updates
                    .iter()
                    .all(|item| update_inputs(item, inputs, used))
                && else_updates
                    .iter()
                    .all(|item| update_inputs(item, inputs, used))
        }
        Update::ForEach { .. } => false,
    }
}

/// Reject accidental lexical capture in any root or transitive domain recipe.
/// DomainResolver already accepts only a closed total grammar. This extra check
/// treats even an inner domain binder collision conservatively as unsupported.
fn domain_mentions_input(text: &str, inputs: &BTreeSet<String>) -> bool {
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    chars.next();
                } else if ch == '"' {
                    break;
                }
            }
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let mut word = String::from(ch);
            while let Some(&next) = chars.peek() {
                if !(next.is_ascii_alphanumeric() || next == '_') {
                    break;
                }
                word.push(next);
                chars.next();
            }
            if inputs.contains(&word) {
                return true;
            }
        }
    }
    false
}

impl MachineTlaCompiler<'_> {
    /// Call only after every original domain and forced membership is certified
    /// total, finite, independent and nonempty. The full Checked relation is the
    /// generated TLA guards/updates plus guards of overlapping sibling arms.
    /// render_transition does not emit runtime effects into this standalone TLA
    /// relation. Their payloads are NOT runtime-dead: this proof neither changes
    /// nor establishes equivalence of DSL/kernel/emitted-effect behavior.
    pub(super) fn certified_dead_bindings(
        &self,
        transition: &TransitionSchema,
        domains: &[String],
        recipes: &BTreeMap<String, String>,
    ) -> BTreeSet<String> {
        let declared = transition.on.bindings();
        let inputs = declared
            .iter()
            .map(|name| name.as_str())
            .collect::<BTreeSet<_>>();
        if inputs.len() != declared.len() || domains.len() != declared.len() {
            return BTreeSet::new();
        }
        let locals = inputs
            .iter()
            .flat_map(|name| [(*name).to_owned(), self.local_binding_name(name)])
            .collect::<BTreeSet<_>>();
        if domains
            .iter()
            .any(|domain| domain_mentions_input(domain, &locals))
            || recipes
                .values()
                .any(|body| domain_mentions_input(body, &locals))
        {
            return BTreeSet::new();
        }
        let mut used = BTreeSet::new();
        if !transition
            .guards
            .iter()
            .all(|guard| expression_inputs(&guard.expr, &inputs, &mut used))
            || !transition
                .updates
                .iter()
                .all(|update| update_inputs(update, &inputs, &mut used))
        {
            return BTreeSet::new();
        }
        // Match competing_transition_guard's namespace and phase overlap exactly.
        for sibling in &self.schema.transitions {
            if sibling.name == transition.name
                || sibling.on.variant_str() != transition.on.variant_str()
                || matches!(sibling.on, TriggerMatch::Signal { .. })
                    != matches!(transition.on, TriggerMatch::Signal { .. })
                || !sibling
                    .from
                    .iter()
                    .any(|phase| transition.from.contains(phase))
            {
                continue;
            }
            let sibling_inputs = sibling
                .on
                .bindings()
                .iter()
                .map(|name| name.as_str())
                .collect::<BTreeSet<_>>();
            // Checked may quantify a missing sibling guard argument over its
            // own domain. That extra domain is outside this arm's proved
            // closure and could read a proposed dead binding through an alias.
            // Refuse the whole certificate rather than silently omit it.
            if !sibling_inputs.is_subset(&inputs) {
                return BTreeSet::new();
            }
            if !sibling
                .guards
                .iter()
                .all(|guard| expression_inputs(&guard.expr, &sibling_inputs, &mut used))
            {
                return BTreeSet::new();
            }
        }
        let types = self.binding_type_map(transition);
        let forced = transition_forced_bool_literals(transition, &types);
        inputs
            .into_iter()
            .filter(|name| !used.contains(*name) && !forced.contains_key(*name))
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_and_shadowing_are_not_free_variable_proofs() {
        let inputs = BTreeSet::from(["x"]);
        let mut used = BTreeSet::new();
        assert!(!expression_inputs(
            &Expr::Call {
                helper: "opaque".into(),
                args: vec![]
            },
            &inputs,
            &mut used
        ));
        assert!(!expression_inputs(
            &Expr::Quantified {
                quantifier: meerkat_machine_schema::Quantifier::Any,
                binding: "x".into(),
                over: Box::new(Expr::EmptySet),
                body: Box::new(Expr::Bool(true)),
            },
            &inputs,
            &mut used
        ));
        assert!(!expression_inputs(
            &Expr::Binding("unknown".into()),
            &inputs,
            &mut used
        ));
    }

    #[test]
    fn field_labels_and_strings_do_not_hide_or_create_input_uses() {
        let inputs = BTreeSet::from(["x"]);
        let mut used = BTreeSet::new();
        assert!(expression_inputs(
            &Expr::String("x".into()),
            &inputs,
            &mut used
        ));
        assert!(used.is_empty());
        assert!(expression_inputs(
            &Expr::Binding("x".into()),
            &inputs,
            &mut used
        ));
        assert_eq!(used, BTreeSet::from(["x".to_owned()]));
    }

    #[test]
    fn domain_alias_capture_is_refused_but_string_atoms_are_not_bindings() {
        let locals = BTreeSet::from(["x".to_owned()]);
        assert!(domain_mentions_input(
            "{Some(x) : x \\in NatValues}",
            &locals
        ));
        assert!(domain_mentions_input("x", &locals));
        assert!(!domain_mentions_input("{\"x\", \"quoted\\\"x\"}", &locals));
    }
}
