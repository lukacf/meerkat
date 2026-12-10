#![allow(clippy::expect_used, clippy::panic, clippy::print_stdout)]

//! Same-trigger arms must be mutually exclusive (#1811, part b).
//!
//! For one (phase, trigger) the generated mutator dispatches its arms as an
//! `if / else if` chain in declaration order. TLA+'s `Next` is a disjunction,
//! and the interpreter kernel refuses two matching arms as
//! `AmbiguousTransition`. When two guards can hold together, declaration
//! order silently decides what the DSL mutator does, while the model treats
//! the input as nondeterministic. Core's generated protocol also refuses
//! multiple matching arms.
//!
//! This contract groups every canonical machine's arms by source phase and
//! trigger. Each pair in a group must be refuted structurally: the combined
//! guard facts cannot all hold. The rules are deliberately
//! conservative for well-typed DSL-lowered guards; Boolean-literal folding
//! relies on the DSL's Boolean operand contract:
//! - distinct constants of the same kind for the same subject;
//! - `x` against `!x`, after `x == true` / `x == false` normalization;
//! - `==` against `!=`, and order complements (`a < b` against `b <= a`);
//! - bounded case splits through `||` and Boolean if/else, retaining context;
//! - equality chains and incompatible numeric literal bounds;
//! - a value cannot equal its successor when a conjunct bounds it below u64::MAX;
//! - congruence of pure record/map projections and set membership, with
//!   strict/tolerant map-read agreement only at a known-present key;
//! - extracting a known Some payload and strict-order irreflexivity;
//! - helper calls inlined with capture-avoiding substitution;
//! - the lowered `m.get_cloned(k)` option view, rewritten to membership plus
//!   the stored value;
//! - binder-independent scalar conditions implied by a positive existential;
//! - definedness of strict map reads (`MapValue`, #1811 part a), which every
//!   executor refuses for an absent key, so an arm that reads `m[k]` strictly
//!   only fires with `k` present.
//!
//! Lenient reads (an `Option` field's `.get("value")`, reads inside quantifier
//! bodies) imply nothing, because the generated mutator still defaults them.
//!
//! A pair these rules cannot refute must be listed in [`BASELINE`] with its
//! reason:
//! - `invariant:<name>[+<name>...]`: disjoint by the conjunction of the named
//!   invariants the machine declares, which TLC checks;
//! - `unproven-1811`: not yet classified.
//!
//! The contract fails on a new unrefuted pair, on a stale entry (now
//! refutable, or its arms are gone), and on an invariant reason the machine
//! does not declare. The baseline therefore only shrinks.
//!
//! To update it after a reviewed machine change, run `cargo test --test
//! transition_arm_exclusivity -- --ignored print_exclusivity_baseline
//! --nocapture`. It prints the current unrefuted pairs on stdout (the census
//! summary goes to stderr), keeping each listed reason and printing a new
//! pair as `unproven-1811`. Replace the entries of [`BASELINE`] with those
//! lines, and keep the `#` comment lines that explain an entry. The review
//! list is then the `git diff` of [`BASELINE`], and every `+` line needs a
//! decision: a guard that makes the pair refutable, an `invariant:<name>` the
//! machine declares, or an `unproven-1811` the reviewer accepts. A renamed
//! arm reprints as a new `unproven-1811` pair and loses its reason, so
//! re-attach the `invariant:` reasons of renamed arms. The contract checks
//! only that every named invariant is declared, not that they separate the
//! pair; that argument belongs to the review.
//!
//! At introduction (base `d7916d84`) there were 1,045 groups with more than
//! one arm in 15 of the 17 canonical machines, and 10,548 arm pairs, of which
//! the rules refute 10,066. The 482 unrefuted pairs, all `unproven-1811`,
//! are: MeerkatMachine 264, MobMachine 92, WorkGraphLifecycleMachine 59,
//! DetachedJobMachine 20, ApprovalLifecycleMachine 18,
//! SessionDocumentMachine 15, RuntimeDeliveryMachine 8 and AuthMachine 6.
//! The 20 DetachedJobMachine pairs (terminal against notification delivery
//! arms of `MarkDeliveryApplied`) are now `invariant:` entries: every
//! notification is sequenced before the terminal delivery
//! (`terminal_delivery_follows_every_notification`), so the arms' sequence
//! checks never both hold, even for a notification named like the terminal
//! delivery. The RuntimeDeliveryMachine pair that #1811 names,
//! `ObserveAlreadyRefusedDelivery` against `SettleRefusedDeliveryAtCursor`,
//! is an `invariant:` entry too: a refused delivery is at or below the applied
//! cursor (`refused_deliveries_are_committed_and_passed`), and settling needs
//! a delivery above it.
//!
//! Finishing a recipient group needs its delivery sequence above the cursor
//! and an existing recipient binding. Observing its completed summary needs
//! a group outcome. `recipient_groups_pass_only_after_every_recipient_settles`
//! equates that outcome's presence with a sequence at or below the cursor
//! for every bound delivery, so those two arms are disjoint too.
//!
//! Consent's missing-record arm needs an id absent from `approval_ids`; its
//! linked arms need a key in `approval_consent_review`. The link-bijection
//! invariant gives that key an entry in `approval_consent`, and the consent
//! domain invariant puts that entry in `approval_ids`. Both invariants are
//! needed for this argument; naming the link invariant alone is insufficient.
//!
//! Context append deferred by a provider turn requires a turn bound to the
//! channel; deferral by conversation requires that channel's conversation not
//! to have started. `live_provider_turn_requires_started_conversation` makes
//! those conditions disjoint in Idle, Attached and Running: recording a turn
//! also records conversation start, and that fact is never removed.
//!
//! The Boolean-normalization work for 0.9.22 (on the 0.9.21 schema) refutes
//! another 173 of the 557 baselined pairs at `db251010b4` by expanding negated
//! helper conjunctions/disjunctions. The pass also normalizes comparison
//! complements, but no removed pair requires that rule. No transition guards
//! or declaration priorities changed in that pass. Its 384 remaining entries
//! included all 21 invariant-attributed pairs, with none reclassified.
//!
//! The separate nightly lane checks the generated TLC companions with
//! `NoAmbiguousTransition` under `exclusivity-ci.cfg`; deeper companion profiles
//! are available for explicit local runs and are not selected by CI. The check
//! found a duplicate-versus-discarded SessionDocument overlap; its guard fix
//! removes one more entry, leaving 383. Three later Mob refusal exclusions
//! bring the baseline to 380. Excluding exact retirement replays from fresh
//! recovery and separating four agreeing router-removal pairs leaves 375.
//! Nine Meerkat guard exclusions reduce that to 366. These bounded checks
//! do not prove
//! the remaining pairs exclusive in every runtime state. Helper substitution also renames
//! quantified binders to avoid capturing argument bindings.
//!
//! Retaining conjunction context while splitting cases, expanding Boolean
//! conditionals, joining equality classes, expanding arbitrary option-view
//! comparisons, and intersecting literal bounds refute another 76 pairs.
//! Together with landed guard fixes, that left 290 pairs. This checker change
//! alters no guard, invariant attribution, or TLC input. Search
//! limits return "unproven"; they never supply an exclusivity proof. These
//! additional structural proofs are not additional reachable-state coverage.
//! Extracting free scalar conditions from positive existential bodies closes
//! the WorkDeclaredRows release pair, leaving 289. Negated and universal
//! quantifiers, bound values and tolerant reads supply no new facts.
//! Image terminal guards then preserve existing dispatch priority while
//! removing fifteen real overlaps, leaving 274 pairs. Their supplemental
//! TLC witness still requires all 24 family/phase actions to execute.
//! Universal/existential bodies over one identical domain share the
//! existential witness. Capture-avoiding alpha-renaming and a pointwise
//! contradiction prove seven run-start release pairs and one host-bind pair,
//! leaving 266. Neither two independent existentials nor two potentially
//! empty universals imply that shared witness. No runtime guards change.
//!
//! Record-field congruence removes ten further checker gaps, leaving 256.
//! Image admission then keeps released scoped-conflict priority and removes
//! six real overlaps, leaving 250. Live-token known guards remove twenty more
//! without adding an invariant or changing released error priority, leaving 230.
//! Separate TLC witnesses require all twelve image admissions across three
//! phases and all sixty live-token admissions across five phases to fire.
//! Known-key map congruence then removes twelve Mob checker gaps, leaving 218.
//! Twelve live-context deferral/replay pairs use the existing complete-channel
//! binding invariant: binding implies a channel session, a deferred queued
//! session equals that present session, and a delivered replay has no queued
//! session. They remain in the baseline with that conditional justification;
//! no proof assumes that u64 cursor addition cannot overflow.
//! A separate bounded-successor rule removes three playback checker gaps: both
//! arms explicitly bound the previous segment below u64::MAX. This leaves 215
//! baseline entries, without changing any runtime guard or invariant.
//! Three supersession pairs then name the existing terminal-worker invariant:
//! a recorded terminal excludes Running and StartAuthorized. The original
//! guards establish its quantified domain, and both exclusions are required.
//! Eleven remote-turn replay pairs similarly use the existing custody-set
//! partition, instantiated only after their guards prove domain membership.
//! Eleven placed-completion pairs use the existing partition and sequence
//! invariants with the same domain-membership requirement. They remain
//! baseline entries. Twenty-five placed-kickoff pairs similarly use existing
//! custody or retained-correlation invariants. This leaves 95 attributed and
//! 120 unproven, 215 total; no undeclared phase exclusion is assumed.
//! Known-Some payload extraction and strict-order irreflexivity then remove
//! fifteen supervisor epoch checker gaps: a matched epoch cannot also be
//! stale or advanced. The baseline becomes 200 (95 attributed, 105 unproven).
//! No absent-option default, runtime guard or declared invariant changes.
//! Declaring the placed-binding helpers in the symbolic DSL then removes
//! five Mob checker gaps, leaving 195 (95 attributed, 100 unproven), and
//! thirteen Mob kickoff pairs name the declared
//! `kickoff_starting_excludes_pending_and_cancelled` invariant: 108
//! attributed, 87 unproven.
//! The rotation submission's Unavailable arm then leaves a replay that
//! matches a retained terminal receipt to the Existing arm that answered it
//! first by declaration order (the Conflict arm's own exclusions). Twelve
//! real overlaps, reachable after a supervisor revoke, go: 183 remain
//! (108 attributed, 75 unproven).
//!
//! Of those 75 pairs, 60 rotation pairs now name
//! `supervisor_rotation_pending_excludes_terminal_receipt`, six finite-admission
//! pairs name `finite_pending_switch_excludes_active_turn`, and three live-close
//! pairs name `live_closed_channels_are_revoked_and_unbound`. The six remaining
//! intentional-priority pairs are structurally disjoint and removed, leaving
//! 177 baseline entries. This completes classification of the original 75;
//! it does not establish unrestricted reachability or full-state coverage.
//! Canonical Deep exploration remains incomplete, with zero empty-domain
//! allowance and the existing action-coverage ceilings unchanged.

use std::collections::BTreeSet;

use meerkat_machine_schema::identity::{FieldId, TransitionId};
use meerkat_machine_schema::{
    Expr, HelperSchema, MachineSchema, TransitionSchema, TriggerMatch, canonical_machine_schemas,
};

const UNPROVEN: &str = "unproven-1811";
const INVARIANT_PREFIX: &str = "invariant:";
const MAX_INLINE_DEPTH: usize = 8;

/// A last unguarded Rust arm has no implicit "else" guard in the schema.
/// Until the DSL has an explicit fallback form, canonical multi-arm groups
/// must express their partition with guards, including phase guards.
#[test]
fn canonical_groups_do_not_use_unguarded_arms_as_implicit_fallbacks() {
    for machine in canonical_machine_schemas() {
        for unconditional in machine.transitions.iter().filter(|arm| {
            arm.guards.is_empty() && arm.from.len() == machine.state.phase.variants.len()
        }) {
            let siblings: Vec<_> = machine
                .transitions
                .iter()
                .filter(|arm| {
                    arm.name != unconditional.name
                        && arm.on.kind() == unconditional.on.kind()
                        && arm.on.variant_str() == unconditional.on.variant_str()
                })
                .map(|arm| arm.name.as_str())
                .collect();
            assert!(
                siblings.is_empty(),
                "{} {}: unguarded arm {} overlaps siblings {siblings:?}; use explicit complementary guards",
                machine.machine,
                trigger_name(unconditional),
                unconditional.name,
            );
        }
    }
}

/// One same-trigger arm pair, with its arms in name order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ArmPair {
    machine: String,
    phase: String,
    trigger: String,
    first: String,
    second: String,
}

impl std::fmt::Display for ArmPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} {} {} {}",
            self.machine, self.phase, self.trigger, self.first, self.second
        )
    }
}

fn trigger_name(transition: &TransitionSchema) -> String {
    match &transition.on {
        TriggerMatch::Input { variant, .. } => format!("input:{}", variant.as_str()),
        TriggerMatch::Signal { variant, .. } => format!("signal:{}", variant.as_str()),
    }
}

/// Structural refutation of same-trigger arm pairs in one machine.
struct Refuter<'a> {
    helpers: &'a [HelperSchema],
}

impl Refuter<'_> {
    /// Only Boolean positions are expanded. In particular, a conditional
    /// used as an option or numeric value keeps its value semantics.
    fn expand_boolean(&self, expr: &Expr, depth: usize) -> Expr {
        match expr {
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } if option_view(expr).is_none() => {
                let condition = self.expand_boolean(condition, depth);
                Expr::Or(vec![
                    Expr::And(vec![
                        condition.clone(),
                        self.expand_boolean(then_expr, depth),
                    ]),
                    Expr::And(vec![
                        negate(condition),
                        self.expand_boolean(else_expr, depth),
                    ]),
                ])
            }
            Expr::And(terms) => Expr::And(
                terms
                    .iter()
                    .map(|term| self.expand_boolean(term, depth))
                    .collect(),
            ),
            Expr::Or(terms) => Expr::Or(
                terms
                    .iter()
                    .map(|term| self.expand_boolean(term, depth))
                    .collect(),
            ),
            Expr::Not(inner) => negate(self.expand_boolean(inner, depth)),
            Expr::Call { helper, args } if depth < MAX_INLINE_DEPTH => {
                self.inline(helper, args).map_or_else(
                    || expr.clone(),
                    |body| self.expand_boolean(&body, depth + 1),
                )
            }
            Expr::Eq(left, right) => match (&**left, &**right) {
                (other, Expr::Bool(true)) | (Expr::Bool(true), other) => {
                    self.expand_boolean(other, depth)
                }
                (other, Expr::Bool(false)) | (Expr::Bool(false), other) => {
                    negate(self.expand_boolean(other, depth))
                }
                _ => expr.clone(),
            },
            Expr::Neq(left, right) => match (&**left, &**right) {
                (other, Expr::Bool(false)) | (Expr::Bool(false), other) => {
                    self.expand_boolean(other, depth)
                }
                (other, Expr::Bool(true)) | (Expr::Bool(true), other) => {
                    negate(self.expand_boolean(other, depth))
                }
                _ => expr.clone(),
            },
            _ => expr.clone(),
        }
    }

    fn inline(&self, helper: &str, args: &[Expr]) -> Option<Expr> {
        let schema = self.helpers.iter().find(|schema| schema.name == helper)?;
        (schema.params.len() == args.len()).then(|| {
            let params: Vec<(String, Expr)> = schema
                .params
                .iter()
                .zip(args)
                .map(|(param, arg)| (param.name.as_str().to_owned(), arg.clone()))
                .collect();
            substitute(&schema.body, &params)
        })
    }

    /// `expr` with boolean equalities folded, helpers inlined and option
    /// views rewritten.
    fn normalize(&self, expr: &Expr, depth: usize) -> Expr {
        if let Expr::Eq(left, right) | Expr::Neq(left, right) = expr {
            let negated = matches!(expr, Expr::Neq(..));
            let rewritten = option_view(left)
                .and_then(|view| self.option_view_eq(view, right, negated, depth))
                .or_else(|| {
                    option_view(right)
                        .and_then(|view| self.option_view_eq(view, left, negated, depth))
                });
            if let Some(rewritten) = rewritten {
                return rewritten;
            }
        }
        match expr {
            Expr::Call { helper, args } if depth < MAX_INLINE_DEPTH => {
                match self.inline(helper, args) {
                    Some(inlined) => self.normalize(&inlined, depth + 1),
                    None => expr.clone(),
                }
            }
            Expr::Eq(left, right) => match (&**left, &**right) {
                (other, Expr::Bool(true)) | (Expr::Bool(true), other) => {
                    self.normalize(other, depth)
                }
                (other, Expr::Bool(false)) | (Expr::Bool(false), other) => {
                    negate(self.normalize(other, depth))
                }
                _ => expr.clone(),
            },
            Expr::Neq(left, right) => match (&**left, &**right) {
                (other, Expr::Bool(false)) | (Expr::Bool(false), other) => {
                    self.normalize(other, depth)
                }
                (other, Expr::Bool(true)) | (Expr::Bool(true), other) => {
                    negate(self.normalize(other, depth))
                }
                _ => expr.clone(),
            },
            Expr::Not(inner) => negate(self.normalize(inner, depth)),
            other => other.clone(),
        }
    }

    fn option_view_eq(
        &self,
        (map, key): (&Expr, &Expr),
        other: &Expr,
        negated: bool,
        depth: usize,
    ) -> Option<Expr> {
        let contains = Expr::MapContainsKey {
            map: Box::new(map.clone()),
            key: Box::new(key.clone()),
        };
        let stored = Expr::MapGet {
            map: Box::new(map.clone()),
            key: Box::new(key.clone()),
        };
        match (other, negated) {
            (Expr::None, false) => Some(negate(contains)),
            (Expr::None, true) => Some(contains),
            (Expr::Some(value), false) => Some(Expr::And(vec![
                contains,
                Expr::Eq(Box::new(stored), Box::new(self.normalize(value, depth))),
            ])),
            (Expr::Some(value), true) => Some(Expr::Or(vec![
                negate(contains),
                Expr::Neq(Box::new(stored), Box::new(self.normalize(value, depth))),
            ])),
            _ => {
                let compare = |left, right| {
                    if negated {
                        Expr::Neq(Box::new(left), Box::new(right))
                    } else {
                        Expr::Eq(Box::new(left), Box::new(right))
                    }
                };
                Some(Expr::Or(vec![
                    Expr::And(vec![
                        contains.clone(),
                        compare(Expr::Some(Box::new(stored)), other.clone()),
                    ]),
                    Expr::And(vec![negate(contains), compare(other.clone(), Expr::None)]),
                ]))
            }
        }
    }

    fn conjuncts(&self, expr: &Expr, out: &mut Vec<Expr>) {
        if let Expr::And(terms) = expr {
            for term in terms {
                self.conjuncts(term, out);
            }
            return;
        }
        match self.normalize(expr, 0) {
            Expr::And(terms) => {
                for term in &terms {
                    self.conjuncts(term, out);
                }
            }
            fact => out.push(fact),
        }
    }

    /// The conjuncts of `expr` and the facts their strict reads imply.
    fn facts(&self, expr: &Expr) -> Vec<Expr> {
        let mut facts = Vec::new();
        self.conjuncts(&self.expand_boolean(expr, 0), &mut facts);
        let mut implied = Vec::new();
        for fact in &facts {
            strict_read_keys(fact, &mut implied);
            if let Expr::Quantified {
                quantifier: meerkat_machine_schema::Quantifier::Any,
                binding,
                body,
                ..
            } = fact
            {
                // Only a positive existential implies conditions of one
                // successful body evaluation. Keep its binder private and do
                // not bring the body's tolerant reads into strict context.
                let expanded = self.expand_boolean(body, 0);
                let necessary = existential_scalar_conditions(&expanded, binding);
                self.conjuncts(&necessary, &mut implied);
            }
        }
        for fact in implied {
            if !facts.contains(&fact) {
                facts.push(fact);
            }
        }
        facts
    }

    fn arm_facts(&self, arm: &TransitionSchema) -> Vec<Expr> {
        let mut facts = Vec::new();
        for guard in &arm.guards {
            for fact in self.facts(&guard.expr) {
                if !facts.contains(&fact) {
                    facts.push(fact);
                }
            }
        }
        facts
    }

    /// Whether no state and payload satisfy both fact sets.
    fn refutes(&self, a: &[Expr], b: &[Expr]) -> bool {
        // Keep the cheap proof that can discard irrelevant branches: a
        // context-complete search may otherwise exhaust its budget before
        // reaching the small separating disjunction already known here.
        if self.refutes_without_context(a, b, &mut 10_000, 0) {
            return true;
        }
        let facts: Vec<_> = a.iter().chain(b).cloned().collect();
        self.refutes_with_budget(&facts, &mut 10_000, 0)
    }

    fn refutes_without_context(
        &self,
        a: &[Expr],
        b: &[Expr],
        remaining: &mut usize,
        depth: usize,
    ) -> bool {
        if *remaining == 0 || depth >= 64 {
            return false;
        }
        *remaining -= 1;
        if a.iter().any(|x| b.iter().any(|y| contradict(x, y))) {
            return true;
        }
        [(a, b), (b, a)].into_iter().any(|(facts, other)| {
            facts.iter().any(|fact| match fact {
                Expr::Or(cases) => cases.iter().all(|case| {
                    self.refutes_without_context(&self.facts(case), other, remaining, depth + 1)
                }),
                _ => false,
            })
        })
    }

    /// Every branch must be impossible. A spent budget leaves the pair open;
    /// it never turns an unfinished search into an exclusivity verdict.
    fn refutes_with_budget(&self, facts: &[Expr], remaining: &mut usize, depth: usize) -> bool {
        if *remaining == 0 || depth >= 64 {
            return false;
        }
        *remaining -= 1;
        if facts.iter().any(|fact| matches!(fact, Expr::Bool(false)))
            || facts
                .iter()
                .enumerate()
                .any(|(i, a)| facts[i + 1..].iter().any(|b| contradict(a, b)))
            || equality_facts_conflict(facts)
        {
            return true;
        }
        let Some((index, Expr::Or(cases))) = facts
            .iter()
            .enumerate()
            .find(|(_, fact)| matches!(fact, Expr::Or(_)))
        else {
            return false;
        };
        cases.iter().all(|case| {
            let mut branch: Vec<_> = facts
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != index)
                .map(|(_, fact)| fact.clone())
                .collect();
            for fact in self.facts(case) {
                if !branch.contains(&fact) {
                    branch.push(fact);
                }
            }
            self.refutes_with_budget(&branch, remaining, depth + 1)
        })
    }
}

/// A weakening of a Boolean body: replace binder-dependent or non-scalar
/// atoms with true, preserving conjunction/disjunction. A witness satisfying
/// the body therefore satisfies this condition without exposing its value.
/// Called only on positive Any facts, never underneath a negation or All.
fn existential_scalar_conditions(expr: &Expr, binding: &str) -> Expr {
    match expr {
        Expr::And(terms) => Expr::And(
            terms
                .iter()
                .map(|term| existential_scalar_conditions(term, binding))
                .collect(),
        ),
        Expr::Or(terms) => Expr::Or(
            terms
                .iter()
                .map(|term| existential_scalar_conditions(term, binding))
                .collect(),
        ),
        _ if scalar_boolean_atom(expr) && !mentions_binding_name(expr, binding) => expr.clone(),
        _ => Expr::Bool(true),
    }
}

fn scalar_boolean_atom(expr: &Expr) -> bool {
    let value = |expr: &Expr| {
        matches!(
            expr,
            Expr::Bool(_)
                | Expr::U64(_)
                | Expr::U64Max
                | Expr::String(_)
                | Expr::NamedVariant { .. }
                | Expr::CurrentPhase
                | Expr::Phase(_)
                | Expr::Field(_)
                | Expr::Binding(_)
                | Expr::Variant(_)
        )
    };
    match expr {
        Expr::Bool(_) | Expr::Field(_) | Expr::Binding(_) => true,
        Expr::Eq(left, right)
        | Expr::Neq(left, right)
        | Expr::Lt(left, right)
        | Expr::Lte(left, right)
        | Expr::Gt(left, right)
        | Expr::Gte(left, right) => value(left) && value(right),
        Expr::Not(inner) => scalar_boolean_atom(inner),
        // Map/option reads, collection operations, opaque helpers and nested
        // quantifiers retain their original scope; none supplies a new fact.
        _ => false,
    }
}

/// Equal terms form equivalence classes. A class cannot contain distinct
/// literals, and a disequality cannot relate two members of the same class.
fn equality_facts_conflict(facts: &[Expr]) -> bool {
    // Only these pure constructors and projections participate. Never enter a
    // quantifier body or make a record/map equal from equal projected values.
    fn arguments(value: &Expr) -> Vec<&Expr> {
        match value {
            Expr::Some(inner) => vec![inner],
            Expr::FieldAccess { base, .. } => vec![base],
            Expr::MapGet { map, key }
            | Expr::MapValue { map, key }
            | Expr::MapContainsKey { map, key } => vec![map, key],
            Expr::Contains { collection, value } => vec![collection, value],
            _ => Vec::new(),
        }
    }
    fn same_function(a: &Expr, b: &Expr) -> bool {
        match (a, b) {
            (Expr::Some(_), Expr::Some(_)) => true,
            (Expr::FieldAccess { field: a, .. }, Expr::FieldAccess { field: b, .. }) => a == b,
            (Expr::MapGet { .. }, Expr::MapGet { .. })
            | (Expr::MapValue { .. }, Expr::MapValue { .. })
            | (Expr::MapContainsKey { .. }, Expr::MapContainsKey { .. })
            | (Expr::Contains { .. }, Expr::Contains { .. }) => true,
            _ => false,
        }
    }
    fn boolean_projection(expr: &Expr) -> bool {
        matches!(expr, Expr::Contains { .. } | Expr::MapContainsKey { .. })
    }
    fn boolean_fact(expr: &Expr) -> Option<(&Expr, bool)> {
        match expr {
            Expr::Not(inner) if boolean_projection(inner) => Some((inner, false)),
            other if boolean_projection(other) => Some((other, true)),
            _ => None,
        }
    }
    fn term<'a>(terms: &mut Vec<&'a Expr>, parents: &mut Vec<usize>, value: &'a Expr) -> usize {
        if let Some(index) = terms.iter().position(|known| *known == value) {
            return index;
        }
        for argument in arguments(value) {
            term(terms, parents, argument);
        }
        let index = terms.len();
        terms.push(value);
        parents.push(index);
        index
    }
    fn root(parents: &mut [usize], mut index: usize) -> usize {
        while parents[index] != index {
            parents[index] = parents[parents[index]];
            index = parents[index];
        }
        index
    }
    let mut terms = Vec::new();
    let mut parents = Vec::new();
    let true_expr = Expr::Bool(true);
    let false_expr = Expr::Bool(false);
    let truth = term(&mut terms, &mut parents, &true_expr);
    let falsity = term(&mut terms, &mut parents, &false_expr);
    // Register disequality-only projections before closing congruence, and
    // preserve a Boolean predicate's polarity as an equality to true/false.
    for fact in facts {
        if let Some((_, a, b)) = relation(fact) {
            term(&mut terms, &mut parents, a);
            term(&mut terms, &mut parents, b);
        } else if let Some((predicate, _)) = boolean_fact(fact) {
            term(&mut terms, &mut parents, predicate);
        }
    }
    for fact in facts {
        let equality = if let Expr::Eq(a, b) = fact {
            Some((
                term(&mut terms, &mut parents, a),
                term(&mut terms, &mut parents, b),
            ))
        } else {
            boolean_fact(fact).map(|(predicate, value)| {
                (
                    term(&mut terms, &mut parents, predicate),
                    if value { truth } else { falsity },
                )
            })
        };
        if let Some((a, b)) = equality {
            let a = root(&mut parents, a);
            let b = root(&mut parents, b);
            parents[a] = b;
        }
    }
    let projections = terms
        .iter()
        .enumerate()
        .filter_map(|(index, expr)| {
            let args = arguments(expr);
            (!args.is_empty()).then(|| {
                (
                    index,
                    args.into_iter()
                        .map(|arg| {
                            terms
                                .iter()
                                .position(|term| **term == *arg)
                                .expect("registered argument")
                        })
                        .collect::<Vec<_>>(),
                )
            })
        })
        .collect::<Vec<_>>();
    loop {
        let mut changed = false;
        for (i, (projection_a, args_a)) in projections.iter().enumerate() {
            for (projection_b, args_b) in &projections[i + 1..] {
                if args_a.len() != args_b.len()
                    || !args_a
                        .iter()
                        .zip(args_b)
                        .all(|(a, b)| root(&mut parents, *a) == root(&mut parents, *b))
                {
                    continue;
                }
                let a = terms[*projection_a];
                let b = terms[*projection_b];
                // A lenient read and a strict read agree only at an existing
                // key. Do not equate their absent-key behavior or infer
                // presence from a read in an unevaluated branch.
                let mixed_map_read = matches!(
                    (a, b),
                    (Expr::MapGet { .. }, Expr::MapValue { .. })
                        | (Expr::MapValue { .. }, Expr::MapGet { .. })
                );
                let present = mixed_map_read
                    && projections.iter().any(|(predicate, args)| {
                        matches!(terms[*predicate], Expr::MapContainsKey { .. })
                            && root(&mut parents, *predicate) == root(&mut parents, truth)
                            && args
                                .iter()
                                .zip(args_a)
                                .all(|(a, b)| root(&mut parents, *a) == root(&mut parents, *b))
                    });
                if same_function(a, b) || present {
                    let a = root(&mut parents, *projection_a);
                    let b = root(&mut parents, *projection_b);
                    if a != b {
                        parents[a] = b;
                        changed = true;
                    }
                }
            }
        }
        // A known Some(payload) has that payload at its "value" projection.
        // Tolerant reads of None still imply nothing. The constructor must
        // be equal to this read's owner in the current conjunction; a Some
        // in a skipped branch, another owner or a quantifier is insufficient.
        for (read, args) in &projections {
            let (Expr::MapGet { key, .. } | Expr::MapValue { key, .. }) = terms[*read] else {
                continue;
            };
            if **key != Expr::String("value".into()) {
                continue;
            }
            for (some, expression) in terms.iter().enumerate() {
                let Expr::Some(payload) = expression else {
                    continue;
                };
                if root(&mut parents, args[0]) != root(&mut parents, some) {
                    continue;
                }
                let payload = terms
                    .iter()
                    .position(|term| **term == **payload)
                    .expect("registered Some payload");
                let read = root(&mut parents, *read);
                let payload = root(&mut parents, payload);
                if read != payload {
                    parents[read] = payload;
                    changed = true;
                }
            }
        }
        // Every successful pass merges classes, so nested projections reach
        // a finite fixed point. Equal results never imply equal arguments.
        if !changed {
            break;
        }
    }
    for fact in facts {
        // Strict order is irreflexive, including after substituting equal
        // option payloads. No transitivity, arithmetic or absent-key value
        // is assumed by this rule.
        if let Some(("lt", a, b)) = relation(fact) {
            let a = term(&mut terms, &mut parents, a);
            let b = term(&mut terms, &mut parents, b);
            if root(&mut parents, a) == root(&mut parents, b) {
                return true;
            }
        }
        if let Expr::Neq(a, b) = fact {
            let a = term(&mut terms, &mut parents, a);
            let b = term(&mut terms, &mut parents, b);
            if root(&mut parents, a) == root(&mut parents, b) {
                return true;
            }
        }
    }
    // Arithmetic is otherwise opaque. Only x + 1 is separated from x,
    // after an unconditional conjunct bounds that same equality class
    // below MAX. This keeps unchecked native overflow out of the proof and
    // does not infer a bound from an unevaluated branch or quantifier body.
    for (sum_index, sum) in terms.iter().enumerate() {
        let Expr::Add(base, increment) = sum else {
            continue;
        };
        if **increment != Expr::U64(1) {
            continue;
        }
        let Some(base_index) = terms.iter().position(|term| **term == **base) else {
            continue;
        };
        if root(&mut parents, sum_index) != root(&mut parents, base_index) {
            continue;
        }
        if facts.iter().any(|fact| {
            let subject = match relation(fact) {
                Some(("lt", subject, Expr::U64Max)) => Some(subject),
                _ => literal_bounds(fact).and_then(|(subject, _, high)| {
                    (high < i128::from(u64::MAX)).then_some(subject)
                }),
            };
            subject
                .and_then(|subject| terms.iter().position(|term| **term == *subject))
                .is_some_and(|index| root(&mut parents, index) == root(&mut parents, base_index))
        }) {
            return true;
        }
    }
    terms.iter().enumerate().any(|(i, a)| {
        terms[i + 1..].iter().enumerate().any(|(j, b)| {
            distinct_literals(a, b) && root(&mut parents, i) == root(&mut parents, i + 1 + j)
        })
    })
}

/// Push negation through Boolean operators and comparison complements.
/// Leaving `!(a && b)` opaque loses its contradiction with a positive helper
/// call, whose body `conjuncts` has already flattened into separate facts.
fn negate(expr: Expr) -> Expr {
    match expr {
        Expr::Bool(value) => Expr::Bool(!value),
        Expr::Not(inner) => *inner,
        Expr::And(terms) => Expr::Or(terms.into_iter().map(negate).collect()),
        Expr::Or(terms) => Expr::And(terms.into_iter().map(negate).collect()),
        Expr::Eq(left, right) => Expr::Neq(left, right),
        Expr::Neq(left, right) => Expr::Eq(left, right),
        Expr::Lt(left, right) => Expr::Gte(left, right),
        Expr::Lte(left, right) => Expr::Gt(left, right),
        Expr::Gt(left, right) => Expr::Lte(left, right),
        Expr::Gte(left, right) => Expr::Lt(left, right),
        other => Expr::Not(Box::new(other)),
    }
}

/// A separate truth-table oracle: any satisfiable pair must remain unrefuted.
/// In particular, negating a conjunction must not require *all* its terms to
/// be false, and negating an inequality must retain the equality boundary.
#[test]
fn boolean_refutation_is_sound_on_truth_tables() {
    fn evaluate(expr: &Expr, x: u64, y: u64) -> bool {
        fn number(expr: &Expr, x: u64, y: u64) -> u64 {
            match expr {
                Expr::Binding(name) if name == "x" => x,
                Expr::Binding(name) if name == "y" => y,
                Expr::U64(value) => *value,
                other => panic!("unsupported numeric truth-table expression: {other:?}"),
            }
        }
        match expr {
            Expr::Bool(value) => *value,
            Expr::Not(inner) => !evaluate(inner, x, y),
            Expr::And(terms) => terms.iter().all(|term| evaluate(term, x, y)),
            Expr::Or(terms) => terms.iter().any(|term| evaluate(term, x, y)),
            Expr::Eq(a, b) => number(a, x, y) == number(b, x, y),
            Expr::Neq(a, b) => number(a, x, y) != number(b, x, y),
            Expr::Lt(a, b) => number(a, x, y) < number(b, x, y),
            Expr::Lte(a, b) => number(a, x, y) <= number(b, x, y),
            Expr::Gt(a, b) => number(a, x, y) > number(b, x, y),
            Expr::Gte(a, b) => number(a, x, y) >= number(b, x, y),
            other => panic!("unsupported truth-table expression: {other:?}"),
        }
    }

    let x = Box::new(Expr::Binding("x".into()));
    let y = Box::new(Expr::Binding("y".into()));
    let atoms = vec![
        Expr::Bool(false),
        Expr::Bool(true),
        Expr::Eq(x.clone(), y.clone()),
        Expr::Neq(x.clone(), y.clone()),
        Expr::Lt(x.clone(), y.clone()),
        Expr::Lte(x.clone(), y.clone()),
        Expr::Gt(x.clone(), y.clone()),
        Expr::Gte(x, y),
    ];
    let mut expressions = atoms.clone();
    for a in &atoms {
        for b in &atoms {
            expressions.push(Expr::And(vec![a.clone(), b.clone()]));
            expressions.push(Expr::Or(vec![a.clone(), b.clone()]));
        }
    }
    for expr in expressions.clone() {
        expressions.push(Expr::Not(Box::new(expr)));
    }
    let refuter = Refuter { helpers: &[] };
    let facts: Vec<_> = expressions.iter().map(|expr| refuter.facts(expr)).collect();
    let truth: Vec<_> = expressions
        .iter()
        .map(|expr| {
            [0, 1, 2, u64::MAX]
                .into_iter()
                .flat_map(|x| [0, 1, 2, u64::MAX].into_iter().map(move |y| (x, y)))
                .enumerate()
                .fold(0_u16, |mask, (bit, (x, y))| {
                    mask | (u16::from(evaluate(expr, x, y)) << bit)
                })
        })
        .collect();
    for (i, a) in expressions.iter().enumerate() {
        assert!(
            refuter.refutes(&facts[i], &refuter.facts(&Expr::Not(Box::new(a.clone())))),
            "failed to separate a formula from its negation: {a:?}"
        );
        for (j, b) in expressions.iter().enumerate() {
            if truth[i] & truth[j] != 0 {
                assert!(
                    !refuter.refutes(&facts[i], &facts[j]),
                    "refuted a satisfiable pair: {a:?}, {b:?}"
                );
            }
        }
    }
}

#[test]
fn a_helper_and_its_negation_are_exclusive_but_equal_guards_are_not() {
    let mut machines = canonical_machine_schemas();
    let machine = machine(&mut machines, "WorkExchangeLifecycleMachine");
    let positive = arm(machine, "ClassifyLaunchStandsIdle").clone();
    let negative = arm(machine, "ClassifyLaunchDoesNotStandIdle").clone();
    let refuter = Refuter {
        helpers: &machine.helpers,
    };
    let positive_guards = positive.guards.clone();
    let positive = refuter.arm_facts(&positive);
    let negative = refuter.arm_facts(&negative);
    assert!(refuter.refutes(&positive, &negative));
    // Removing the negation admits the same input to both arms.
    assert!(!refuter.refutes(&positive, &positive));
    arm(machine, "ClassifyLaunchDoesNotStandIdle").guards = positive_guards;
    assert!(exclusivity_drift(&machines, BASELINE).new.iter().any(|pair| {
        pair == "WorkExchangeLifecycleMachine Idle input:ClassifyLaunch ClassifyLaunchDoesNotStandIdle ClassifyLaunchStandsIdle"
    }));
}

#[test]
fn helper_substitution_does_not_capture_an_argument_binding() {
    use meerkat_machine_schema::{FieldDisclosure, FieldSchema, Quantifier, TypeRef};
    let quantified = |body| Expr::Quantified {
        quantifier: Quantifier::Any,
        binding: "x".into(),
        over: Box::new(Expr::SeqLiteral(vec![Expr::Bool(false)])),
        body: Box::new(body),
    };
    let helpers = [HelperSchema {
        name: "constant_over_local".into(),
        params: vec![FieldSchema {
            name: FieldId::parse("p").expect("parameter"),
            ty: TypeRef::Bool,
            disclosure: FieldDisclosure::Visible,
        }],
        returns: TypeRef::Bool,
        body: quantified(Expr::Binding("p".into())),
    }];
    let refuter = Refuter { helpers: &helpers };
    let a = Expr::Call {
        helper: "constant_over_local".into(),
        args: vec![Expr::Binding("x".into())],
    };
    let b = Expr::Not(Box::new(quantified(Expr::Binding("x".into()))));
    // At payload x=true, A is EXISTS local=false: true, while B is
    // NOT(EXISTS local=false: local). Both hold; they must remain unproved.
    assert!(!refuter.refutes(&refuter.facts(&a), &refuter.facts(&b)));
    // The alpha-renamed local must not erase the free argument's condition.
    assert!(refuter.refutes(
        &refuter.facts(&a),
        &refuter.facts(&negate(Expr::Binding("x".into())))
    ));
}

#[test]
fn negated_compounds_only_imply_reads_required_on_every_successful_path() {
    let refuter = Refuter { helpers: &[] };
    let map = Box::new(Expr::Field(FieldId::parse("values").expect("field id")));
    let key = Box::new(Expr::Binding("key".into()));
    let absent = refuter.facts(&Expr::Not(Box::new(Expr::MapContainsKey {
        map: map.clone(),
        key: key.clone(),
    })));
    let strict_read = Expr::Eq(
        Box::new(Expr::MapValue {
            map: map.clone(),
            key: key.clone(),
        }),
        Box::new(Expr::U64(1)),
    );
    let skip = Expr::Binding("skip".into());
    // !(skip && m[key] == 1) succeeds with skip=false and an absent key.
    let lazy = Expr::Not(Box::new(Expr::And(vec![skip.clone(), strict_read.clone()])));
    assert!(!refuter.refutes(&refuter.facts(&lazy), &absent));
    // !(skip || m[key] == 1) only succeeds after evaluating the strict read.
    let required = Expr::Not(Box::new(Expr::Or(vec![skip.clone(), strict_read])));
    assert!(refuter.refutes(&refuter.facts(&required), &absent));
    // A lenient read does not require membership, even on a required path.
    let lenient = Expr::Not(Box::new(Expr::Or(vec![
        skip,
        Expr::Eq(Box::new(Expr::MapGet { map, key }), Box::new(Expr::U64(1))),
    ])));
    assert!(!refuter.refutes(&refuter.facts(&lenient), &absent));
}

/// The `(map, key)` of the lowered `m.get_cloned(k)`:
/// `if m.contains_key(k) { Some(m[k]) } else { None }`.
fn option_view(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let Expr::IfElse {
        condition,
        then_expr,
        else_expr,
    } = expr
    else {
        return None;
    };
    let (Expr::MapContainsKey { map, key }, Expr::Some(inner), Expr::None) =
        (&**condition, &**then_expr, &**else_expr)
    else {
        return None;
    };
    match &**inner {
        Expr::MapGet {
            map: stored_map,
            key: stored_key,
        } if stored_map == map && stored_key == key => Some((map, key)),
        _ => None,
    }
}

/// Keys that strict map reads in `expr` require: each `MapValue` evaluated
/// whenever `expr` is. Lazy contexts (`||`, conditionals, negation,
/// quantifiers, helper calls) imply nothing.
fn strict_read_keys(expr: &Expr, out: &mut Vec<Expr>) {
    match expr {
        Expr::MapValue { map, key } => {
            out.push(Expr::MapContainsKey {
                map: map.clone(),
                key: key.clone(),
            });
            strict_read_keys(map, out);
            strict_read_keys(key, out);
        }
        Expr::And(terms) => terms.iter().for_each(|term| strict_read_keys(term, out)),
        Expr::Eq(a, b)
        | Expr::Neq(a, b)
        | Expr::Add(a, b)
        | Expr::Sub(a, b)
        | Expr::Gt(a, b)
        | Expr::Gte(a, b)
        | Expr::Lt(a, b)
        | Expr::Lte(a, b) => {
            strict_read_keys(a, out);
            strict_read_keys(b, out);
        }
        Expr::Contains {
            collection: a,
            value: b,
        }
        | Expr::Count {
            collection: a,
            value: b,
        }
        | Expr::MapContainsKey { map: a, key: b }
        | Expr::MapGet { map: a, key: b }
        | Expr::SeqStartsWith { seq: a, prefix: b } => {
            strict_read_keys(a, out);
            strict_read_keys(b, out);
        }
        Expr::FieldAccess { base: inner, .. }
        | Expr::Some(inner)
        | Expr::SeqElements(inner)
        | Expr::Len(inner)
        | Expr::Head(inner)
        | Expr::MapKeys(inner)
        | Expr::EnumVariantIs { value: inner, .. }
        | Expr::EnumStringSetPayload { value: inner, .. } => strict_read_keys(inner, out),
        Expr::Bool(_)
        | Expr::U64(_)
        | Expr::U64Max
        | Expr::String(_)
        | Expr::NamedVariant { .. }
        | Expr::EmptySet
        | Expr::EmptyMap
        | Expr::SeqLiteral(_)
        | Expr::CurrentPhase
        | Expr::Phase(_)
        | Expr::Field(_)
        | Expr::Binding(_)
        | Expr::Variant(_)
        | Expr::None
        | Expr::IfElse { .. }
        | Expr::Not(_)
        | Expr::Or(_)
        | Expr::MapLiteral(_)
        | Expr::Call { .. }
        | Expr::Quantified { .. } => {}
    }
}

/// `expr` with each named parameter replaced by its argument, never inside
/// a quantifier that rebinds the name.
/// Any binding spelling, free or bound, when choosing an alpha-renamed local.
fn mentions_binding_name(expr: &Expr, name: &str) -> bool {
    let uses = |expr: &Expr| mentions_binding_name(expr, name);
    match expr {
        Expr::Binding(binding) => binding == name,
        Expr::FieldAccess { base, .. }
        | Expr::EnumVariantIs { value: base, .. }
        | Expr::EnumStringSetPayload { value: base, .. }
        | Expr::Not(base)
        | Expr::Some(base)
        | Expr::Len(base)
        | Expr::Head(base)
        | Expr::MapKeys(base)
        | Expr::SeqElements(base) => uses(base),
        Expr::Eq(a, b)
        | Expr::Neq(a, b)
        | Expr::Lt(a, b)
        | Expr::Lte(a, b)
        | Expr::Gt(a, b)
        | Expr::Gte(a, b)
        | Expr::Add(a, b)
        | Expr::Sub(a, b)
        | Expr::MapGet { map: a, key: b }
        | Expr::MapValue { map: a, key: b }
        | Expr::MapContainsKey { map: a, key: b }
        | Expr::Contains {
            collection: a,
            value: b,
        }
        | Expr::Count {
            collection: a,
            value: b,
        }
        | Expr::SeqStartsWith { seq: a, prefix: b } => uses(a) || uses(b),
        Expr::And(terms)
        | Expr::Or(terms)
        | Expr::SeqLiteral(terms)
        | Expr::Call { args: terms, .. } => terms.iter().any(uses),
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => uses(condition) || uses(then_expr) || uses(else_expr),
        Expr::MapLiteral(entries) => entries.iter().any(|(key, value)| uses(key) || uses(value)),
        Expr::Quantified {
            binding,
            over,
            body,
            ..
        } => binding == name || uses(over) || uses(body),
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
        | Expr::None => false,
    }
}

fn substitute(expr: &Expr, params: &[(String, Expr)]) -> Expr {
    let sub = |inner: &Expr| Box::new(substitute(inner, params));
    let all = |items: &[Expr]| items.iter().map(|item| substitute(item, params)).collect();
    match expr {
        Expr::Binding(name) => params
            .iter()
            .find(|(param, _)| param == name)
            .map_or_else(|| expr.clone(), |(_, arg)| arg.clone()),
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
        | Expr::None => expr.clone(),
        Expr::FieldAccess { base, field } => Expr::FieldAccess {
            base: sub(base),
            field: field.clone(),
        },
        Expr::EnumVariantIs {
            value,
            enum_name,
            variant,
        } => Expr::EnumVariantIs {
            value: sub(value),
            enum_name: enum_name.clone(),
            variant: variant.clone(),
        },
        Expr::EnumStringSetPayload {
            value,
            enum_name,
            variant,
            field,
        } => Expr::EnumStringSetPayload {
            value: sub(value),
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            field: field.clone(),
        },
        Expr::SeqLiteral(items) => Expr::SeqLiteral(all(items)),
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => Expr::IfElse {
            condition: sub(condition),
            then_expr: sub(then_expr),
            else_expr: sub(else_expr),
        },
        Expr::Not(inner) => Expr::Not(sub(inner)),
        Expr::And(terms) => Expr::And(all(terms)),
        Expr::Or(terms) => Expr::Or(all(terms)),
        Expr::Eq(a, b) => Expr::Eq(sub(a), sub(b)),
        Expr::Neq(a, b) => Expr::Neq(sub(a), sub(b)),
        Expr::Add(a, b) => Expr::Add(sub(a), sub(b)),
        Expr::Sub(a, b) => Expr::Sub(sub(a), sub(b)),
        Expr::Gt(a, b) => Expr::Gt(sub(a), sub(b)),
        Expr::Gte(a, b) => Expr::Gte(sub(a), sub(b)),
        Expr::Lt(a, b) => Expr::Lt(sub(a), sub(b)),
        Expr::Lte(a, b) => Expr::Lte(sub(a), sub(b)),
        Expr::Contains { collection, value } => Expr::Contains {
            collection: sub(collection),
            value: sub(value),
        },
        Expr::MapContainsKey { map, key } => Expr::MapContainsKey {
            map: sub(map),
            key: sub(key),
        },
        Expr::SeqStartsWith { seq, prefix } => Expr::SeqStartsWith {
            seq: sub(seq),
            prefix: sub(prefix),
        },
        Expr::SeqElements(inner) => Expr::SeqElements(sub(inner)),
        Expr::Len(inner) => Expr::Len(sub(inner)),
        Expr::Count { collection, value } => Expr::Count {
            collection: sub(collection),
            value: sub(value),
        },
        Expr::Head(inner) => Expr::Head(sub(inner)),
        Expr::MapKeys(inner) => Expr::MapKeys(sub(inner)),
        Expr::MapGet { map, key } => Expr::MapGet {
            map: sub(map),
            key: sub(key),
        },
        Expr::MapValue { map, key } => Expr::MapValue {
            map: sub(map),
            key: sub(key),
        },
        Expr::MapLiteral(entries) => Expr::MapLiteral(
            entries
                .iter()
                .map(|(key, value)| (substitute(key, params), substitute(value, params)))
                .collect(),
        ),
        Expr::Some(inner) => Expr::Some(sub(inner)),
        Expr::Call { helper, args } => Expr::Call {
            helper: helper.clone(),
            args: all(args),
        },
        Expr::Quantified {
            quantifier,
            binding,
            over,
            body,
        } => {
            let unshadowed: Vec<(String, Expr)> = params
                .iter()
                .filter(|(param, _)| param != binding)
                .cloned()
                .collect();
            // An argument's free name must not become bound by the helper's
            // quantifier. Avoid both free names and nested binders when
            // choosing the replacement, then rename before substituting.
            let captures_argument = unshadowed
                .iter()
                .any(|(_, arg)| mentions_binding_name(arg, binding));
            let (binding, body) = if captures_argument {
                let mut suffix = 0;
                let fresh = loop {
                    let candidate = format!("{binding}__inline_{suffix}");
                    if !mentions_binding_name(body, &candidate)
                        && !mentions_binding_name(over, &candidate)
                        && !unshadowed.iter().any(|(param, arg)| {
                            param == &candidate || mentions_binding_name(arg, &candidate)
                        })
                    {
                        break candidate;
                    }
                    suffix += 1;
                };
                let renamed = substitute(body, &[(binding.clone(), Expr::Binding(fresh.clone()))]);
                (fresh, renamed)
            } else {
                (binding.clone(), (**body).clone())
            };
            Expr::Quantified {
                quantifier: quantifier.clone(),
                binding,
                over: sub(over),
                body: Box::new(substitute(&body, &unshadowed)),
            }
        }
    }
}

/// A literal of a kind whose distinct spellings are distinct values.
fn literal_kind(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Bool(_) => Some("bool".into()),
        Expr::U64(_) => Some("u64".into()),
        Expr::String(_) => Some("string".into()),
        Expr::NamedVariant { enum_name, .. } => Some(format!("enum:{}", enum_name.as_str())),
        Expr::Phase(_) => Some("phase".into()),
        Expr::None => Some("option".into()),
        Expr::Some(inner) => literal_kind(inner).map(|kind| format!("option:{kind}")),
        _ => None,
    }
}

/// Whether two literals are certainly different values.
fn distinct_literals(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::None, Expr::Some(_)) | (Expr::Some(_), Expr::None) => true,
        (Expr::Some(a), Expr::Some(b)) => distinct_literals(a, b),
        _ => match (literal_kind(a), literal_kind(b)) {
            (Some(kind_a), Some(kind_b)) => kind_a == kind_b && a != b,
            _ => false,
        },
    }
}

/// `(subject, literal)` of an equality with exactly one literal side.
fn equals_literal(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let Expr::Eq(left, right) = expr else {
        return None;
    };
    match (literal_kind(left), literal_kind(right)) {
        (None, Some(_)) => Some((left, right)),
        (Some(_), None) => Some((right, left)),
        _ => None,
    }
}

/// `(subject, is_none)` of `subject == None`, `subject == Some(_)` or
/// `subject != None`.
fn option_shape(expr: &Expr) -> Option<(&Expr, bool)> {
    let (subject, other, negated) = match expr {
        Expr::Eq(left, right) => match (&**left, &**right) {
            (Expr::None | Expr::Some(_), subject) => (subject, &**left, false),
            (subject, other) => (subject, other, false),
        },
        Expr::Neq(left, right) => match (&**left, &**right) {
            (Expr::None, subject) => (subject, &**left, true),
            (subject, other) => (subject, other, true),
        },
        _ => return None,
    };
    match (other, negated) {
        (Expr::None, false) => Some((subject, true)),
        (Expr::Some(_), false) | (Expr::None, true) => Some((subject, false)),
        _ => None,
    }
}

/// `(relation, lhs, rhs)` with `>`/`>=` turned around into `<`/`<=`.
fn relation(expr: &Expr) -> Option<(&'static str, &Expr, &Expr)> {
    match expr {
        Expr::Lt(a, b) => Some(("lt", a, b)),
        Expr::Lte(a, b) => Some(("le", a, b)),
        Expr::Gt(a, b) => Some(("lt", b, a)),
        Expr::Gte(a, b) => Some(("le", b, a)),
        Expr::Eq(a, b) => Some(("eq", a, b)),
        Expr::Neq(a, b) => Some(("ne", a, b)),
        _ => None,
    }
}

/// Whether two conjuncts cannot both hold.
fn contradict(a: &Expr, b: &Expr) -> bool {
    if let (Some((subject_a, low_a, high_a)), Some((subject_b, low_b, high_b))) =
        (literal_bounds(a), literal_bounds(b))
        && subject_a == subject_b
        && low_a.max(low_b) > high_a.min(high_b)
    {
        return true;
    }
    if quantified_bodies_conflict(a, b) {
        return true;
    }
    if matches!(a, Expr::Bool(false)) || matches!(b, Expr::Bool(false)) {
        return true;
    }
    if matches!(a, Expr::Not(inner) if **inner == *b)
        || matches!(b, Expr::Not(inner) if **inner == *a)
    {
        return true;
    }
    if let (Some((subject_a, literal_a)), Some((subject_b, literal_b))) =
        (equals_literal(a), equals_literal(b))
        && subject_a == subject_b
        && distinct_literals(literal_a, literal_b)
    {
        return true;
    }
    if let (Some((subject_a, none_a)), Some((subject_b, none_b))) =
        (option_shape(a), option_shape(b))
        && subject_a == subject_b
        && none_a != none_b
    {
        return true;
    }
    if let (
        Expr::EnumVariantIs {
            value: value_a,
            enum_name: enum_a,
            variant: variant_a,
        },
        Expr::EnumVariantIs {
            value: value_b,
            enum_name: enum_b,
            variant: variant_b,
        },
    ) = (a, b)
        && value_a == value_b
        && enum_a == enum_b
        && variant_a != variant_b
    {
        return true;
    }
    if let (Some((op_a, lhs_a, rhs_a)), Some((op_b, lhs_b, rhs_b))) = (relation(a), relation(b)) {
        let same = lhs_a == lhs_b && rhs_a == rhs_b;
        let turned = lhs_a == rhs_b && rhs_a == lhs_b;
        let ops = |x: &str, y: &str| (op_a == x && op_b == y) || (op_a == y && op_b == x);
        if (same || turned) && (ops("eq", "ne") || ops("lt", "eq")) {
            return true;
        }
        // a < b with b <= a or b < a.
        if turned && (ops("lt", "le") || (op_a == "lt" && op_b == "lt")) {
            return true;
        }
    }
    false
}

/// A universal and an existential over the same domain share the
/// existential's witness. If their bodies cannot both hold at that witness,
/// the quantified facts conflict. Two existentials may use different
/// witnesses; two universals may both hold over an empty domain.
///
/// Compare bodies only after capture-avoiding alpha-renaming. Do not extract
/// strict-read or binder-dependent facts from either tolerant body.
fn quantified_bodies_conflict(a: &Expr, b: &Expr) -> bool {
    use meerkat_machine_schema::Quantifier::{All, Any};
    let (
        Expr::Quantified {
            quantifier: kind_a,
            binding: name_a,
            over: domain_a,
            body: body_a,
        },
        Expr::Quantified {
            quantifier: kind_b,
            binding: name_b,
            over: domain_b,
            body: body_b,
        },
    ) = (a, b)
    else {
        return false;
    };
    if !matches!((kind_a, kind_b), (All, Any) | (Any, All)) || domain_a != domain_b {
        return false;
    }
    let mut suffix = 0;
    let fresh = loop {
        let candidate = format!("__exclusive_witness_{suffix}");
        if [a, b]
            .iter()
            .all(|expr| !mentions_binding_name(expr, &candidate))
        {
            break Expr::Binding(candidate);
        }
        suffix += 1;
    };
    contradict(
        &substitute(body_a, &[(name_a.clone(), fresh.clone())]),
        &substitute(body_b, &[(name_b.clone(), fresh)]),
    )
}

/// A deliberately wider-than-u64 interval avoids overflow at zero/MAX and
/// does not assume a subject's type merely because it meets a numeric literal.
fn literal_bounds(expr: &Expr) -> Option<(&Expr, i128, i128)> {
    let (op, lhs, rhs) = relation(expr)?;
    match (op, lhs, rhs) {
        ("eq", subject, Expr::U64(n)) | ("eq", Expr::U64(n), subject) => {
            Some((subject, i128::from(*n), i128::from(*n)))
        }
        ("lt", subject, Expr::U64(n)) => Some((subject, i128::MIN, i128::from(*n) - 1)),
        ("le", subject, Expr::U64(n)) => Some((subject, i128::MIN, i128::from(*n))),
        ("lt", Expr::U64(n), subject) => Some((subject, i128::from(*n) + 1, i128::MAX)),
        ("le", Expr::U64(n), subject) => Some((subject, i128::from(*n), i128::MAX)),
        _ => None,
    }
}

/// The same-trigger arm pairs of the canonical machines.
struct Census {
    /// Groups (machine, phase, trigger) with more than one arm.
    groups: usize,
    pairs: usize,
    /// The pairs the rules cannot refute.
    unrefuted: BTreeSet<ArmPair>,
}

fn census(machines: &[MachineSchema]) -> Census {
    let mut unrefuted = BTreeSet::new();
    let mut pairs = 0;
    let mut multi_arm_groups = 0;
    for machine in machines {
        let refuter = Refuter {
            helpers: &machine.helpers,
        };
        let facts: Vec<Vec<Expr>> = machine
            .transitions
            .iter()
            .map(|arm| refuter.arm_facts(arm))
            .collect();
        let mut groups: std::collections::BTreeMap<(String, String), Vec<usize>> =
            std::collections::BTreeMap::new();
        for (index, arm) in machine.transitions.iter().enumerate() {
            for phase in &arm.from {
                groups
                    .entry((phase.as_str().to_owned(), trigger_name(arm)))
                    .or_default()
                    .push(index);
            }
        }
        for ((phase, trigger), arms) in groups {
            if arms.len() > 1 {
                multi_arm_groups += 1;
            }
            for (position, &a) in arms.iter().enumerate() {
                for &b in &arms[position + 1..] {
                    pairs += 1;
                    if refuter.refutes(&facts[a], &facts[b]) {
                        continue;
                    }
                    let mut names = [
                        machine.transitions[a].name.as_str().to_owned(),
                        machine.transitions[b].name.as_str().to_owned(),
                    ];
                    names.sort();
                    let [first, second] = names;
                    unrefuted.insert(ArmPair {
                        machine: machine.machine.as_str().to_owned(),
                        phase: phase.clone(),
                        trigger: trigger.clone(),
                        first,
                        second,
                    });
                }
            }
        }
    }
    Census {
        groups: multi_arm_groups,
        pairs,
        unrefuted,
    }
}

/// The baseline entries: each pair with its reason. A line that starts with
/// `#` is a comment.
fn parse_baseline(baseline: &str) -> Vec<(ArmPair, String)> {
    baseline
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [machine, phase, trigger, first, second, reason] = fields[..] else {
                panic!("baseline line must have 6 fields: {line}");
            };
            assert!(
                first < second,
                "baseline arms must be in name order: {line}"
            );
            (
                ArmPair {
                    machine: machine.to_owned(),
                    phase: phase.to_owned(),
                    trigger: trigger.to_owned(),
                    first: first.to_owned(),
                    second: second.to_owned(),
                },
                reason.to_owned(),
            )
        })
        .collect()
}

/// What the contract refuses.
#[derive(Debug, Default, PartialEq, Eq)]
struct Drift {
    /// Unrefuted pairs the baseline does not list.
    new: Vec<String>,
    /// Baseline pairs that are refutable now, or whose arms are gone.
    stale: Vec<String>,
    /// Baseline reasons naming an invariant the machine does not declare,
    /// or no known reason.
    unjustified: Vec<String>,
}

fn declares_invariant_reason(machine: &MachineSchema, reason: &str) -> bool {
    let Some(names) = reason.strip_prefix(INVARIANT_PREFIX) else {
        return false;
    };
    let names = names.split('+').collect::<Vec<_>>();
    let distinct = names.iter().copied().collect::<BTreeSet<_>>();
    names.len() == distinct.len()
        && names.iter().all(|name| {
            !name.is_empty()
                && machine
                    .invariants
                    .iter()
                    .any(|invariant| invariant.name == *name)
        })
}

fn exclusivity_drift(machines: &[MachineSchema], baseline: &str) -> Drift {
    let unrefuted = census(machines).unrefuted;
    let entries = parse_baseline(baseline);
    let listed: BTreeSet<&ArmPair> = entries.iter().map(|(pair, _)| pair).collect();
    let mut drift = Drift {
        new: unrefuted
            .iter()
            .filter(|pair| !listed.contains(pair))
            .map(ToString::to_string)
            .collect(),
        ..Drift::default()
    };
    for (pair, reason) in &entries {
        if !unrefuted.contains(pair) {
            drift.stale.push(pair.to_string());
        }
        let justified = reason == UNPROVEN
            || machines
                .iter()
                .find(|machine| machine.machine.as_str() == pair.machine)
                .is_some_and(|machine| declares_invariant_reason(machine, reason));
        if !justified {
            drift.unjustified.push(format!("{pair} {reason}"));
        }
    }
    drift
}

#[test]
fn same_trigger_arms_are_exclusive_or_baselined() {
    let machines = canonical_machine_schemas();
    let census = census(&machines);
    assert!(
        census.groups > 0 && census.pairs > census.unrefuted.len(),
        "positive control: there are groups, and the rules refute some of their {} pairs",
        census.pairs
    );
    assert_eq!(exclusivity_drift(&machines, BASELINE), Drift::default());
}

/// Prints the current unrefuted set in baseline form (reason
/// `unproven-1811`), for a reviewed baseline update.
#[test]
#[ignore = "prints the baseline for a reviewed update"]
fn print_exclusivity_baseline() {
    let machines = canonical_machine_schemas();
    let total = census(&machines);
    let reasons: std::collections::BTreeMap<ArmPair, String> =
        parse_baseline(BASELINE).into_iter().collect();
    // Under `--nocapture` libtest has already printed `test <name> ... `
    // without a newline: start the pairs on a line of their own.
    println!();
    eprintln!(
        "# {} groups with more than one arm, {} pairs, {} unrefuted",
        total.groups,
        total.pairs,
        total.unrefuted.len()
    );
    for machine in &machines {
        let count = census(std::slice::from_ref(machine));
        eprintln!(
            "# {}: {} groups, {} pairs, {} structurally refuted, {} unrefuted",
            machine.machine,
            count.groups,
            count.pairs,
            count.pairs - count.unrefuted.len(),
            count.unrefuted.len()
        );
    }
    for pair in &total.unrefuted {
        let reason = reasons.get(pair).map_or(UNPROVEN, String::as_str);
        println!("{pair} {reason}");
    }
}

fn machine<'a>(machines: &'a mut [MachineSchema], name: &str) -> &'a mut MachineSchema {
    machines
        .iter_mut()
        .find(|machine| machine.machine.as_str() == name)
        .unwrap_or_else(|| panic!("{name}"))
}

fn arm<'a>(machine: &'a mut MachineSchema, name: &str) -> &'a mut TransitionSchema {
    machine
        .transitions
        .iter_mut()
        .find(|transition| transition.name.as_str() == name)
        .unwrap_or_else(|| panic!("{name}"))
}

fn mentions_field(expr: &Expr, field: &str) -> bool {
    format!("{expr:?}").contains(&format!("FieldId(\"{field}\")"))
}

/// Mutant (a): a revoke that no longer requires the record to be
/// unrevoked overlaps the already-revoked arm.
#[test]
fn an_arm_without_its_separating_conjunct_is_refused() {
    let mut machines = canonical_machine_schemas();
    arm(machine(&mut machines, "GrantAuthorityMachine"), "RevokeNew")
        .guards
        .retain(|guard| !mentions_field(&guard.expr, "revoked"));
    assert_eq!(
        exclusivity_drift(&machines, BASELINE).new,
        ["GrantAuthorityMachine Active input:Revoke RevokeAlready RevokeNew"]
    );
}

/// Mutant (b): a second arm with an existing arm's guards is refused.
#[test]
fn a_duplicated_arm_is_refused() {
    let mut machines = canonical_machine_schemas();
    let grant = machine(&mut machines, "GrantAuthorityMachine");
    let mut copy = arm(grant, "RevokeAlready").clone();
    copy.name = TransitionId::parse("RevokeAlreadyCopy").expect("transition id");
    grant.transitions.push(copy);
    assert_eq!(
        exclusivity_drift(&machines, BASELINE).new,
        ["GrantAuthorityMachine Active input:Revoke RevokeAlready RevokeAlreadyCopy"]
    );
}

/// The two switch inputs of MeerkatMachine, each with the arms of a target
/// that carries the transcript beside which its denial of a target that
/// refuses the held reasoning effort level stands.
const SWITCH_INPUTS: [(&str, [&str; 4]); 2] = [
    (
        "RequestFiniteSwitchTurn",
        [
            "ApprovalUnavailable",
            "ApprovalDenied",
            "ScopedConflict",
            "Accepted",
        ],
    ),
    (
        "RequestUntilChangedSwitchTurn",
        [
            "Accepted",
            "ApprovalUnavailable",
            "ApprovalDenied",
            "PendingConflict",
        ],
    ),
];
const SWITCH_PHASES: [&str; 3] = ["Idle", "Attached", "Running"];

/// Remove the one guard named `guard` from the MeerkatMachine arm `name`.
fn drop_guard(machines: &mut [MachineSchema], name: &str, guard: &str) {
    let arm = arm(machine(machines, "MeerkatMachine"), name);
    let before = arm.guards.len();
    arm.guards.retain(|kept| kept.name != guard);
    assert_eq!(
        arm.guards.len() + 1,
        before,
        "`{name}` has exactly one guard `{guard}`"
    );
}

fn switch_pair(phase: &str, input: &str, a: String, b: String) -> String {
    let mut names = [a, b];
    names.sort();
    format!(
        "MeerkatMachine {phase} input:{input} {} {}",
        names[0], names[1]
    )
}

/// Every pair of a refusal arm and one of its four siblings, in all phases.
fn refusal_and_sibling_pairs() -> BTreeSet<String> {
    let mut pairs = BTreeSet::new();
    for (input, siblings) in SWITCH_INPUTS {
        for phase in SWITCH_PHASES {
            for sibling in siblings {
                pairs.insert(switch_pair(
                    phase,
                    input,
                    format!("{input}{sibling}{phase}"),
                    format!("{input}ReasoningEffortRefused{phase}"),
                ));
            }
        }
    }
    pairs
}

fn new_pairs(machines: &[MachineSchema]) -> BTreeSet<String> {
    exclusivity_drift(machines, BASELINE)
        .new
        .into_iter()
        .collect()
}

/// Each known-token guard closes exactly its two released priority overlaps;
/// the proof must not depend on a new recovered-state invariant.
#[test]
fn consumed_token_without_known_guard_reopens_exactly_two_pairs_per_phase() {
    for input in [
        "ResolveLiveWebrtcAnswerAdmission",
        "ResolveLiveWebsocketTokenAdmission",
    ] {
        for phase in ["Idle", "Attached", "Running", "Retired", "Stopped"] {
            let mut machines = canonical_machine_schemas();
            let consumed = format!("{input}TokenAlreadyConsumed{phase}");
            drop_guard(&mut machines, &consumed, "token_known");
            let expected = ["ChannelNotBound", "TokenNotFound"]
                .into_iter()
                .map(|sibling| {
                    switch_pair(
                        phase,
                        input,
                        consumed.clone(),
                        format!("{input}{sibling}{phase}"),
                    )
                })
                .collect();
            assert_eq!(new_pairs(&machines), expected, "{input}/{phase}");
        }
    }
}

/// Mutant: a switch arm of a target that carries the transcript, without
/// its guard that the evidence is not a refusal, overlaps the denial of a
/// refused level. The guard on each of the eight arms, in each phase, is
/// what keeps its own pair apart: with every one of them dropped, exactly
/// those twenty-four pairs are reported.
#[test]
fn a_switch_arm_that_admits_a_refused_level_overlaps_its_denial() {
    let mut machines = canonical_machine_schemas();
    for (input, siblings) in SWITCH_INPUTS {
        for phase in SWITCH_PHASES {
            for sibling in siblings {
                drop_guard(
                    &mut machines,
                    &format!("{input}{sibling}{phase}"),
                    "held_effort_not_refused",
                );
            }
        }
    }
    assert_eq!(new_pairs(&machines), refusal_and_sibling_pairs());
}

/// Mutant: the denial of a refused level without its guard that the
/// evidence is a refusal would deny what its siblings admit or refuse for
/// their own reasons: the same twenty-four pairs are reported.
#[test]
fn a_level_denial_without_its_refusal_guard_overlaps_its_siblings() {
    let mut machines = canonical_machine_schemas();
    for (input, _) in SWITCH_INPUTS {
        for phase in SWITCH_PHASES {
            drop_guard(
                &mut machines,
                &format!("{input}ReasoningEffortRefused{phase}"),
                "held_effort_refused",
            );
        }
    }
    assert_eq!(new_pairs(&machines), refusal_and_sibling_pairs());
}

/// Mutant: the denial of a refused level without its guard that the target
/// carries the transcript overlaps the denial of a target that cannot. The
/// two write the same denial, so only this ledger tells them apart.
#[test]
fn a_level_denial_without_its_transcript_guard_overlaps_the_transcript_denial() {
    let mut machines = canonical_machine_schemas();
    let mut expected = BTreeSet::new();
    for (input, _) in SWITCH_INPUTS {
        for phase in SWITCH_PHASES {
            drop_guard(
                &mut machines,
                &format!("{input}ReasoningEffortRefused{phase}"),
                "transcript_carried",
            );
            expected.insert(switch_pair(
                phase,
                input,
                format!("{input}ReasoningEffortRefused{phase}"),
                format!("{input}TranscriptUnsupported{phase}"),
            ));
        }
    }
    assert_eq!(new_pairs(&machines), expected);
}

/// Mutant (c): an unrefuted pair dropped from the baseline is refused.
#[test]
fn a_dropped_baseline_entry_is_refused() {
    let machines = canonical_machine_schemas();
    let dropped = BASELINE
        .lines()
        .find(|line| !line.trim().is_empty())
        .expect("a baseline entry");
    let without = BASELINE.replacen(dropped, "", 1);
    let pair = dropped.rsplit_once(' ').expect("reason").0;
    assert_eq!(exclusivity_drift(&machines, &without).new, [pair]);
}

/// Mutant (d): a baseline reason naming an invariant the machine does not
/// declare is refused.
#[test]
fn an_undeclared_baseline_invariant_is_refused() {
    let machines = canonical_machine_schemas();
    let entry = BASELINE
        .lines()
        .find(|line| !line.trim().is_empty())
        .expect("a baseline entry");
    let pair = entry.rsplit_once(' ').expect("reason").0;
    let rewritten = BASELINE.replacen(
        entry,
        &format!("{pair} {INVARIANT_PREFIX}no_such_invariant"),
        1,
    );
    let drift = exclusivity_drift(&machines, &rewritten);
    assert_eq!(
        drift.unjustified,
        [format!("{pair} {INVARIANT_PREFIX}no_such_invariant")]
    );
    assert!(drift.new.is_empty() && drift.stale.is_empty());
}

#[test]
fn conjunctive_invariant_reasons_require_every_distinct_declared_member() {
    let mut machine = meerkat_machine_schema::catalog::dsl::dsl_approval_lifecycle_machine();
    let domain = "approval_consent_covers_exactly_the_approval_ids";
    let link = "consent_link_is_a_bijection_over_live_attempts";
    let reason = format!("{INVARIANT_PREFIX}{domain}+{link}");
    assert!(declares_invariant_reason(&machine, &reason));
    assert!(declares_invariant_reason(
        &machine,
        &format!("{INVARIANT_PREFIX}{domain}")
    ));
    for invalid in [
        String::new(),
        format!("+{domain}"),
        format!("{domain}+"),
        format!("{domain}++{link}"),
        format!("{domain}+{domain}"),
        format!("{domain}+no_such_invariant"),
        format!("no_such_invariant+{link}"),
    ] {
        assert!(
            !declares_invariant_reason(&machine, &format!("{INVARIANT_PREFIX}{invalid}")),
            "accepted malformed or undeclared conjunction: {invalid}"
        );
    }
    let invariants = machine.invariants.clone();
    for missing in [domain, link] {
        machine.invariants = invariants.clone();
        machine
            .invariants
            .retain(|invariant| invariant.name != missing);
        assert!(!declares_invariant_reason(&machine, &reason));
        let drift = exclusivity_drift(&[machine.clone()], BASELINE);
        let consent = drift
            .unjustified
            .iter()
            .filter(|entry| entry.starts_with("ApprovalLifecycleMachine "))
            .collect::<Vec<_>>();
        assert_eq!(
            consent.len(),
            8,
            "every attributed consent pair needs {missing}"
        );
    }
}

/// A baseline entry for a refutable pair is stale and refused.
#[test]
fn a_stale_baseline_entry_is_refused() {
    let machines = canonical_machine_schemas();
    let stale = "GrantAuthorityMachine Active input:Revoke RevokeAlready RevokeNew";
    let with_stale = format!("{BASELINE}{stale} {UNPROVEN}\n");
    assert_eq!(exclusivity_drift(&machines, &with_stale).stale, [stale]);
}

/// Unrefuted same-trigger arm pairs, one per line:
/// `machine phase trigger first second reason`. A line that starts with `#`
/// is a comment on the entries below it.
const BASELINE: &str = r"
ApprovalLifecycleMachine Ready input:DecideConsent DecideConsentApprove DecideConsentRejectedMissing invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:DecideConsent DecideConsentDeny DecideConsentRejectedMissing invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:DecideConsent DecideConsentRejectedAlreadyDecided DecideConsentRejectedMissing invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:DecideConsent DecideConsentRejectedAuthenticationRequired DecideConsentRejectedMissing invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:DecideConsent DecideConsentRejectedExpired DecideConsentRejectedMissing invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:DecideConsent DecideConsentRejectedMissing DecideConsentRejectedNotAllowed invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:WithdrawConsent WithdrawConsentPending WithdrawConsentRejectedMissing invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
ApprovalLifecycleMachine Ready input:WithdrawConsent WithdrawConsentRejectedMissing WithdrawConsentSettled invariant:approval_consent_covers_exactly_the_approval_ids+consent_link_is_a_bijection_over_live_attempts
DetachedJobMachine Cancelled input:MarkDeliveryApplied ApplyCancelledDelivery ApplyCancelledNotificationDelivery invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Cancelled input:MarkDeliveryApplied ApplyCancelledDelivery ObserveCancelledNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Cancelled input:MarkDeliveryApplied ApplyCancelledNotificationDelivery ObserveCancelledDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Cancelled input:MarkDeliveryApplied ObserveCancelledDeliveryAlreadyApplied ObserveCancelledNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Failed input:MarkDeliveryApplied ApplyFailedDelivery ApplyFailedNotificationDelivery invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Failed input:MarkDeliveryApplied ApplyFailedDelivery ObserveFailedNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Failed input:MarkDeliveryApplied ApplyFailedNotificationDelivery ObserveFailedDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Failed input:MarkDeliveryApplied ObserveFailedDeliveryAlreadyApplied ObserveFailedNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine NeedsAttention input:MarkDeliveryApplied ApplyNeedsAttentionDelivery ApplyNeedsAttentionNotificationDelivery invariant:terminal_delivery_follows_every_notification
DetachedJobMachine NeedsAttention input:MarkDeliveryApplied ApplyNeedsAttentionDelivery ObserveNeedsAttentionNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine NeedsAttention input:MarkDeliveryApplied ApplyNeedsAttentionNotificationDelivery ObserveNeedsAttentionDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine NeedsAttention input:MarkDeliveryApplied ObserveNeedsAttentionDeliveryAlreadyApplied ObserveNeedsAttentionNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Succeeded input:MarkDeliveryApplied ApplySucceededDelivery ApplySucceededNotificationDelivery invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Succeeded input:MarkDeliveryApplied ApplySucceededDelivery ObserveSucceededNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Succeeded input:MarkDeliveryApplied ApplySucceededNotificationDelivery ObserveSucceededDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine Succeeded input:MarkDeliveryApplied ObserveSucceededDeliveryAlreadyApplied ObserveSucceededNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine WorkerLost input:MarkDeliveryApplied ApplyWorkerLostDelivery ApplyWorkerLostNotificationDelivery invariant:terminal_delivery_follows_every_notification
DetachedJobMachine WorkerLost input:MarkDeliveryApplied ApplyWorkerLostDelivery ObserveWorkerLostNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine WorkerLost input:MarkDeliveryApplied ApplyWorkerLostNotificationDelivery ObserveWorkerLostDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
DetachedJobMachine WorkerLost input:MarkDeliveryApplied ObserveWorkerLostDeliveryAlreadyApplied ObserveWorkerLostNotificationDeliveryAlreadyApplied invariant:terminal_delivery_follows_every_notification
MeerkatMachine Attached input:AdmitModelRoutingAssistantTurn AdmitPendingFiniteSwitchTurnAttached DecrementFiniteSwitchTurnAttached invariant:finite_pending_switch_excludes_active_turn
MeerkatMachine Attached input:AdmitModelRoutingAssistantTurn AdmitPendingFiniteSwitchTurnAttached RestoreConsumedFiniteSwitchTurnAttached invariant:finite_pending_switch_excludes_active_turn
MeerkatMachine Attached input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByCloseAttached AuthorizeLiveContextAppendDeliveredReplayAttached invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Attached input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByConversationAttached AuthorizeLiveContextAppendDeferredByTurnAttached invariant:live_provider_turn_requires_started_conversation
MeerkatMachine Attached input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByConversationAttached AuthorizeLiveContextAppendDeliveredReplayAttached invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Attached input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByRecoveryAttached AuthorizeLiveContextAppendDeliveredReplayAttached invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Attached input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByTurnAttached AuthorizeLiveContextAppendDeliveredReplayAttached invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedAttached ObserveSupervisorRotationNextPublishPendingAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedAttached ObserveSupervisorRotationNotFoundAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedAttached ObserveSupervisorRotationPreviousRevokePendingAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingAttached ObserveSupervisorRotationNotFoundAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingAttached ObserveSupervisorRotationRejectedAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundAttached ObserveSupervisorRotationPreviousRevokePendingAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundAttached ObserveSupervisorRotationRejectedAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:ObserveSupervisorRotation ObserveSupervisorRotationPreviousRevokePendingAttached ObserveSupervisorRotationRejectedAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:RevokeLiveChannelCloseCustody RevokeLiveChannelCloseCustodyAttached RevokeLiveChannelCloseCustodyClosedReplayAttached invariant:live_closed_channels_are_revoked_and_unbound
MeerkatMachine Attached input:SubmitSupervisorRotation SubmitSupervisorRotationExistingCompletedAttached SubmitSupervisorRotationExistingPendingAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:SubmitSupervisorRotation SubmitSupervisorRotationExistingPendingAttached SubmitSupervisorRotationExistingRejectedAttached invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Attached input:SupersedeLiveInteraction SupersedeLiveInteractionWithDelegationCancellationAttached SupersedeLiveInteractionWithoutDelegationCancellationAttached invariant:live_delegation_terminal_is_worker_bound
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedDestroyed ObserveSupervisorRotationNextPublishPendingDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedDestroyed ObserveSupervisorRotationNotFoundDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedDestroyed ObserveSupervisorRotationPreviousRevokePendingDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingDestroyed ObserveSupervisorRotationNotFoundDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingDestroyed ObserveSupervisorRotationRejectedDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundDestroyed ObserveSupervisorRotationPreviousRevokePendingDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundDestroyed ObserveSupervisorRotationRejectedDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:ObserveSupervisorRotation ObserveSupervisorRotationPreviousRevokePendingDestroyed ObserveSupervisorRotationRejectedDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:SubmitSupervisorRotation SubmitSupervisorRotationExistingCompletedDestroyed SubmitSupervisorRotationExistingPendingDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Destroyed input:SubmitSupervisorRotation SubmitSupervisorRotationExistingPendingDestroyed SubmitSupervisorRotationExistingRejectedDestroyed invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:AdmitModelRoutingAssistantTurn AdmitPendingFiniteSwitchTurnIdle DecrementFiniteSwitchTurnIdle invariant:finite_pending_switch_excludes_active_turn
MeerkatMachine Idle input:AdmitModelRoutingAssistantTurn AdmitPendingFiniteSwitchTurnIdle RestoreConsumedFiniteSwitchTurnIdle invariant:finite_pending_switch_excludes_active_turn
MeerkatMachine Idle input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByCloseIdle AuthorizeLiveContextAppendDeliveredReplayIdle invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Idle input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByConversationIdle AuthorizeLiveContextAppendDeferredByTurnIdle invariant:live_provider_turn_requires_started_conversation
MeerkatMachine Idle input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByConversationIdle AuthorizeLiveContextAppendDeliveredReplayIdle invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Idle input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByRecoveryIdle AuthorizeLiveContextAppendDeliveredReplayIdle invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Idle input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByTurnIdle AuthorizeLiveContextAppendDeliveredReplayIdle invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedIdle ObserveSupervisorRotationNextPublishPendingIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedIdle ObserveSupervisorRotationNotFoundIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedIdle ObserveSupervisorRotationPreviousRevokePendingIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingIdle ObserveSupervisorRotationNotFoundIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingIdle ObserveSupervisorRotationRejectedIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundIdle ObserveSupervisorRotationPreviousRevokePendingIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundIdle ObserveSupervisorRotationRejectedIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:ObserveSupervisorRotation ObserveSupervisorRotationPreviousRevokePendingIdle ObserveSupervisorRotationRejectedIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:RevokeLiveChannelCloseCustody RevokeLiveChannelCloseCustodyClosedReplayIdle RevokeLiveChannelCloseCustodyIdle invariant:live_closed_channels_are_revoked_and_unbound
MeerkatMachine Idle input:SubmitSupervisorRotation SubmitSupervisorRotationExistingCompletedIdle SubmitSupervisorRotationExistingPendingIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:SubmitSupervisorRotation SubmitSupervisorRotationExistingPendingIdle SubmitSupervisorRotationExistingRejectedIdle invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Idle input:SupersedeLiveInteraction SupersedeLiveInteractionWithDelegationCancellationIdle SupersedeLiveInteractionWithoutDelegationCancellationIdle invariant:live_delegation_terminal_is_worker_bound
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedRetired ObserveSupervisorRotationNextPublishPendingRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedRetired ObserveSupervisorRotationNotFoundRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedRetired ObserveSupervisorRotationPreviousRevokePendingRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingRetired ObserveSupervisorRotationNotFoundRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingRetired ObserveSupervisorRotationRejectedRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundRetired ObserveSupervisorRotationPreviousRevokePendingRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundRetired ObserveSupervisorRotationRejectedRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:ObserveSupervisorRotation ObserveSupervisorRotationPreviousRevokePendingRetired ObserveSupervisorRotationRejectedRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:SubmitSupervisorRotation SubmitSupervisorRotationExistingCompletedRetired SubmitSupervisorRotationExistingPendingRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Retired input:SubmitSupervisorRotation SubmitSupervisorRotationExistingPendingRetired SubmitSupervisorRotationExistingRejectedRetired invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:AdmitModelRoutingAssistantTurn AdmitPendingFiniteSwitchTurnRunning DecrementFiniteSwitchTurnRunning invariant:finite_pending_switch_excludes_active_turn
MeerkatMachine Running input:AdmitModelRoutingAssistantTurn AdmitPendingFiniteSwitchTurnRunning RestoreConsumedFiniteSwitchTurnRunning invariant:finite_pending_switch_excludes_active_turn
MeerkatMachine Running input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByCloseRunning AuthorizeLiveContextAppendDeliveredReplayRunning invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Running input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByConversationRunning AuthorizeLiveContextAppendDeferredByTurnRunning invariant:live_provider_turn_requires_started_conversation
MeerkatMachine Running input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByConversationRunning AuthorizeLiveContextAppendDeliveredReplayRunning invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Running input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByRecoveryRunning AuthorizeLiveContextAppendDeliveredReplayRunning invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Running input:AuthorizeLiveContextAppend AuthorizeLiveContextAppendDeferredByTurnRunning AuthorizeLiveContextAppendDeliveredReplayRunning invariant:live_execution_binding_is_complete_and_channel_scoped
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedRunning ObserveSupervisorRotationNextPublishPendingRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedRunning ObserveSupervisorRotationNotFoundRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedRunning ObserveSupervisorRotationPreviousRevokePendingRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingRunning ObserveSupervisorRotationNotFoundRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingRunning ObserveSupervisorRotationRejectedRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundRunning ObserveSupervisorRotationPreviousRevokePendingRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundRunning ObserveSupervisorRotationRejectedRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:ObserveSupervisorRotation ObserveSupervisorRotationPreviousRevokePendingRunning ObserveSupervisorRotationRejectedRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:RevokeLiveChannelCloseCustody RevokeLiveChannelCloseCustodyClosedReplayRunning RevokeLiveChannelCloseCustodyRunning invariant:live_closed_channels_are_revoked_and_unbound
MeerkatMachine Running input:SubmitSupervisorRotation SubmitSupervisorRotationExistingCompletedRunning SubmitSupervisorRotationExistingPendingRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:SubmitSupervisorRotation SubmitSupervisorRotationExistingPendingRunning SubmitSupervisorRotationExistingRejectedRunning invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Running input:SupersedeLiveInteraction SupersedeLiveInteractionWithDelegationCancellationRunning SupersedeLiveInteractionWithoutDelegationCancellationRunning invariant:live_delegation_terminal_is_worker_bound
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedStopped ObserveSupervisorRotationNextPublishPendingStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedStopped ObserveSupervisorRotationNotFoundStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationCompletedStopped ObserveSupervisorRotationPreviousRevokePendingStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingStopped ObserveSupervisorRotationNotFoundStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationNextPublishPendingStopped ObserveSupervisorRotationRejectedStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundStopped ObserveSupervisorRotationPreviousRevokePendingStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationNotFoundStopped ObserveSupervisorRotationRejectedStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:ObserveSupervisorRotation ObserveSupervisorRotationPreviousRevokePendingStopped ObserveSupervisorRotationRejectedStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:SubmitSupervisorRotation SubmitSupervisorRotationExistingCompletedStopped SubmitSupervisorRotationExistingPendingStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MeerkatMachine Stopped input:SubmitSupervisorRotation SubmitSupervisorRotationExistingPendingStopped SubmitSupervisorRotationExistingRejectedStopped invariant:supervisor_rotation_pending_excludes_terminal_receipt
MobMachine Completed input:CommitRemoteTurnOutcome CommitRemoteTurnOutcomePendingCompleted CommitRemoteTurnOutcomeReplayCompleted invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Completed input:RecordPlacedCompletionObligation RecordPlacedCompletionObligationPendingReplayCompleted RecordPlacedCompletionObligationResolvedReplayCompleted invariant:placed_completion_custody_is_well_partitioned
MobMachine Completed input:RejectPlacedKickoffBeforeAdmission RejectPlacedKickoffBeforeAdmissionAfterCancellationCompleted RejectPlacedKickoffBeforeAdmissionFreshCompleted invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Completed input:RequestPlacedCompletionCancellation RequestPlacedCompletionCancellationReplayCompleted RequestPlacedCompletionCancellationTerminalReplayCompleted invariant:placed_completion_custody_is_well_partitioned
MobMachine Completed input:ResolvePlacedCompletionOutcome ResolvePlacedCompletionOutcomePendingCompleted ResolvePlacedCompletionOutcomeReplayCompleted invariant:placed_completion_custody_is_well_partitioned
MobMachine Completed input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingAfterCancellationCompleted ResolvePlacedKickoffCallbackPendingFreshCompleted invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Completed input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingAfterCancellationCompleted ResolvePlacedKickoffCallbackPendingReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingFreshCompleted ResolvePlacedKickoffCallbackPendingReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolvePlacedKickoffCancelled ResolvePlacedKickoffCancelledFreshCompleted ResolvePlacedKickoffCancelledReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedAfterCancellationCompleted ResolvePlacedKickoffFailedFreshCompleted invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Completed input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedAfterCancellationCompleted ResolvePlacedKickoffFailedReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedFreshCompleted ResolvePlacedKickoffFailedReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedAfterCancellationCompleted ResolvePlacedKickoffStartedFreshCompleted invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Completed input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedAfterCancellationCompleted ResolvePlacedKickoffStartedReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedFreshCompleted ResolvePlacedKickoffStartedReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Completed input:ResolveRemoteTurnObligation ResolveRemoteTurnObligationCommittedCompleted ResolveRemoteTurnObligationReplayCompleted invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Completed input:StartPlacedKickoff StartPlacedKickoffPendingReplayCompleted StartPlacedKickoffResolvedReplayCompleted invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Destroyed input:CommitRemoteTurnOutcome CommitRemoteTurnOutcomePendingDestroyed CommitRemoteTurnOutcomeReplayDestroyed invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Destroyed input:ResolveRemoteTurnObligation ResolveRemoteTurnObligationCommittedDestroyed ResolveRemoteTurnObligationReplayDestroyed invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Running input:CommitRemoteTurnOutcome CommitRemoteTurnOutcomePendingRunning CommitRemoteTurnOutcomeReplayRunning invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Running input:KickoffMarkStarting KickoffMarkStarting KickoffMarkStartingReplayRunning invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Running input:RecordPlacedCompletionObligation RecordPlacedCompletionObligationFresh RecordPlacedCompletionObligationPendingReplayRunning invariant:placed_completion_sequences_are_bounded
MobMachine Running input:RecordPlacedCompletionObligation RecordPlacedCompletionObligationFresh RecordPlacedCompletionObligationResolvedReplayRunning invariant:placed_completion_sequences_are_bounded
MobMachine Running input:RecordPlacedCompletionObligation RecordPlacedCompletionObligationPendingReplayRunning RecordPlacedCompletionObligationResolvedReplayRunning invariant:placed_completion_custody_is_well_partitioned
MobMachine Running input:RecordRemoteTurnObligation RecordRemoteTurnObligationCommittedReplay RecordRemoteTurnObligationPendingReplay invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Running input:RecordRemoteTurnObligation RecordRemoteTurnObligationCommittedReplay RecordRemoteTurnObligationResolvedReplay invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Running input:RecordRemoteTurnObligation RecordRemoteTurnObligationPendingReplay RecordRemoteTurnObligationResolvedReplay invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Running input:RejectPlacedKickoffBeforeAdmission RejectPlacedKickoffBeforeAdmissionAfterCancellationRunning RejectPlacedKickoffBeforeAdmissionFreshRunning invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Running input:RequestPlacedCompletionCancellation RequestPlacedCompletionCancellationReplayRunning RequestPlacedCompletionCancellationTerminalReplayRunning invariant:placed_completion_custody_is_well_partitioned
MobMachine Running input:ResolvePlacedCompletionOutcome ResolvePlacedCompletionOutcomePendingRunning ResolvePlacedCompletionOutcomeReplayRunning invariant:placed_completion_custody_is_well_partitioned
MobMachine Running input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingAfterCancellationRunning ResolvePlacedKickoffCallbackPendingFreshRunning invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Running input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingAfterCancellationRunning ResolvePlacedKickoffCallbackPendingReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingFreshRunning ResolvePlacedKickoffCallbackPendingReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolvePlacedKickoffCancelled ResolvePlacedKickoffCancelledFreshRunning ResolvePlacedKickoffCancelledReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedAfterCancellationRunning ResolvePlacedKickoffFailedFreshRunning invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Running input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedAfterCancellationRunning ResolvePlacedKickoffFailedReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedFreshRunning ResolvePlacedKickoffFailedReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedAfterCancellationRunning ResolvePlacedKickoffStartedFreshRunning invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Running input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedAfterCancellationRunning ResolvePlacedKickoffStartedReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedFreshRunning ResolvePlacedKickoffStartedReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Running input:ResolveRemoteTurnObligation ResolveRemoteTurnObligationCommittedRunning ResolveRemoteTurnObligationReplayRunning invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Running input:StartPlacedKickoff StartPlacedKickoffFinalReplayRunning StartPlacedKickoffFresh invariant:retained_placed_kickoff_correlations_are_injective_and_live
MobMachine Running input:StartPlacedKickoff StartPlacedKickoffPendingReplayRunning StartPlacedKickoffResolvedReplayRunning invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:CommitRemoteTurnOutcome CommitRemoteTurnOutcomePendingStopped CommitRemoteTurnOutcomeReplayStopped invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Stopped input:RecordPlacedCompletionObligation RecordPlacedCompletionObligationPendingReplayStopped RecordPlacedCompletionObligationResolvedReplayStopped invariant:placed_completion_custody_is_well_partitioned
MobMachine Stopped input:RejectPlacedKickoffBeforeAdmission RejectPlacedKickoffBeforeAdmissionAfterCancellationStopped RejectPlacedKickoffBeforeAdmissionFreshStopped invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Stopped input:RequestPlacedCompletionCancellation RequestPlacedCompletionCancellationReplayStopped RequestPlacedCompletionCancellationTerminalReplayStopped invariant:placed_completion_custody_is_well_partitioned
MobMachine Stopped input:ResolvePlacedCompletionOutcome ResolvePlacedCompletionOutcomePendingStopped ResolvePlacedCompletionOutcomeReplayStopped invariant:placed_completion_custody_is_well_partitioned
MobMachine Stopped input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingAfterCancellationStopped ResolvePlacedKickoffCallbackPendingFreshStopped invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Stopped input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingAfterCancellationStopped ResolvePlacedKickoffCallbackPendingReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolvePlacedKickoffCallbackPending ResolvePlacedKickoffCallbackPendingFreshStopped ResolvePlacedKickoffCallbackPendingReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolvePlacedKickoffCancelled ResolvePlacedKickoffCancelledFreshStopped ResolvePlacedKickoffCancelledReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedAfterCancellationStopped ResolvePlacedKickoffFailedFreshStopped invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Stopped input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedAfterCancellationStopped ResolvePlacedKickoffFailedReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolvePlacedKickoffFailed ResolvePlacedKickoffFailedFreshStopped ResolvePlacedKickoffFailedReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedAfterCancellationStopped ResolvePlacedKickoffStartedFreshStopped invariant:kickoff_starting_excludes_pending_and_cancelled
MobMachine Stopped input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedAfterCancellationStopped ResolvePlacedKickoffStartedReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolvePlacedKickoffStarted ResolvePlacedKickoffStartedFreshStopped ResolvePlacedKickoffStartedReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
MobMachine Stopped input:ResolveRemoteTurnObligation ResolveRemoteTurnObligationCommittedStopped ResolveRemoteTurnObligationReplayStopped invariant:remote_turn_custody_sets_are_pairwise_disjoint
MobMachine Stopped input:StartPlacedKickoff StartPlacedKickoffPendingReplayStopped StartPlacedKickoffResolvedReplayStopped invariant:placed_kickoff_custody_sets_are_disjoint
RuntimeDeliveryMachine Active input:FinishDeliveryRecipients FinishSettledDeliveryRecipients ObserveFinishedDeliveryRecipients invariant:recipient_groups_pass_only_after_every_recipient_settles
RuntimeDeliveryMachine Active input:SettleRefusedDelivery ObserveAlreadyRefusedDelivery SettleRefusedDeliveryAtCursor invariant:refused_deliveries_are_committed_and_passed
";

#[cfg(test)]
mod extension_controls {
    use super::*;

    fn binding(name: &str) -> Expr {
        Expr::Binding(name.into())
    }
    fn eq(a: Expr, b: Expr) -> Expr {
        Expr::Eq(Box::new(a), Box::new(b))
    }
    fn neq(a: Expr, b: Expr) -> Expr {
        Expr::Neq(Box::new(a), Box::new(b))
    }
    fn contains() -> Expr {
        Expr::MapContainsKey {
            map: Box::new(binding("m")),
            key: Box::new(Expr::U64(0)),
        }
    }
    fn read(strict: bool) -> Expr {
        let map = Box::new(binding("m"));
        let key = Box::new(Expr::U64(0));
        if strict {
            Expr::MapValue { map, key }
        } else {
            Expr::MapGet { map, key }
        }
    }
    fn option_view_expr() -> Expr {
        Expr::IfElse {
            condition: Box::new(contains()),
            then_expr: Box::new(Expr::Some(Box::new(read(false)))),
            else_expr: Box::new(Expr::None),
        }
    }
    fn conditional(c: Expr, t: Expr, e: Expr) -> Expr {
        Expr::IfElse {
            condition: Box::new(c),
            then_expr: Box::new(t),
            else_expr: Box::new(e),
        }
    }
    fn refutes(a: Expr, b: Expr) -> bool {
        let refuter = Refuter { helpers: &[] };
        refuter.refutes(&refuter.facts(&a), &refuter.facts(&b))
    }

    #[test]
    fn case_split_retains_its_own_other_conjuncts() {
        let a = Expr::And(vec![
            Expr::Or(vec![binding("p"), binding("q")]),
            negate(binding("p")),
        ]);
        assert!(refutes(a.clone(), negate(binding("q"))));
        assert!(!refutes(a, Expr::Bool(true)));
    }

    #[test]
    fn boolean_conditionals_expand_but_option_and_numeric_values_do_not() {
        let a = conditional(binding("p"), binding("q"), negate(binding("q")));
        let b = conditional(binding("p"), negate(binding("q")), binding("q"));
        assert!(refutes(a.clone(), b));
        assert!(!refutes(a.clone(), a));
        let refuter = Refuter { helpers: &[] };
        let value = conditional(binding("p"), Expr::U64(0), Expr::U64(1));
        let equality = eq(binding("x"), value);
        assert_eq!(refuter.expand_boolean(&equality, 0), equality);
        let view = option_view_expr();
        assert_eq!(refuter.expand_boolean(&view, 0), view);
    }

    #[test]
    fn equality_chains_need_all_three_facts() {
        let a = eq(binding("x"), binding("y"));
        let b = Expr::And(vec![
            eq(binding("x"), binding("z")),
            neq(binding("y"), binding("z")),
        ]);
        assert!(refutes(a.clone(), b));
        assert!(!refutes(a, eq(binding("x"), binding("z"))));
        assert!(refutes(
            Expr::And(vec![
                eq(binding("x"), binding("y")),
                eq(binding("y"), Expr::U64(1))
            ]),
            eq(binding("x"), Expr::U64(2)),
        ));
    }

    #[test]
    fn arbitrary_option_comparisons_keep_membership_cases() {
        let a = negate(contains());
        let b = Expr::And(vec![
            eq(option_view_expr(), binding("wanted")),
            neq(binding("wanted"), Expr::None),
        ]);
        assert!(refutes(a.clone(), b));
        assert!(!refutes(a, eq(option_view_expr(), binding("wanted"))));
        assert!(refutes(
            Expr::And(vec![negate(contains()), eq(binding("wanted"), Expr::None)]),
            neq(option_view_expr(), binding("wanted")),
        ));
    }

    #[test]
    fn literal_bounds_preserve_endpoints_and_maximum_values() {
        assert!(refutes(
            Expr::Lt(Box::new(binding("x")), Box::new(Expr::U64(3))),
            Expr::Gt(Box::new(binding("x")), Box::new(Expr::U64(4))),
        ));
        for n in [0, 1, 3, u64::MAX - 1, u64::MAX] {
            assert!(!refutes(
                Expr::Lte(Box::new(binding("x")), Box::new(Expr::U64(n))),
                Expr::Gte(Box::new(binding("x")), Box::new(Expr::U64(n))),
            ));
            assert!(refutes(
                Expr::Lt(Box::new(binding("x")), Box::new(Expr::U64(n))),
                Expr::Gte(Box::new(binding("x")), Box::new(Expr::U64(n))),
            ));
        }
    }

    #[test]
    fn an_exhausted_search_leaves_the_pair_open() {
        let refuter = Refuter { helpers: &[] };
        let facts = [binding("p"), negate(binding("p"))];
        assert!(!refuter.refutes_with_budget(&facts, &mut 0, 0));
        assert!(!refuter.refutes_with_budget(&facts, &mut 100, 64));
        assert!(refuter.refutes_with_budget(&facts, &mut 1, 0));
    }

    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum Value {
        Bool(bool),
        Num(u64),
        Optional(Option<u64>),
    }
    struct State {
        x: u64,
        y: u64,
        z: u64,
        p: bool,
        map: Option<u64>,
        wanted: Option<u64>,
    }

    // Independent interpreter: evaluate the original guards, preserving lazy
    // Boolean/conditional evaluation and refusing undefined strict reads.
    fn evaluate(expr: &Expr, state: &State, absent_is_none: bool) -> Option<Value> {
        let eval = |e: &Expr| evaluate(e, state, absent_is_none);
        let truth = |e: &Expr| match eval(e)? {
            Value::Bool(v) => Some(v),
            _ => None,
        };
        match expr {
            Expr::Bool(v) => Some(Value::Bool(*v)),
            Expr::U64(v) => Some(Value::Num(*v)),
            Expr::Binding(n) => Some(match n.as_str() {
                "x" => Value::Num(state.x),
                "y" => Value::Num(state.y),
                "z" => Value::Num(state.z),
                "p" => Value::Bool(state.p),
                "wanted" => Value::Optional(state.wanted),
                _ => panic!("unknown binding {n}"),
            }),
            Expr::None => Some(Value::Optional(None)),
            Expr::Some(v) => match eval(v)? {
                Value::Num(n) => Some(Value::Optional(Some(n))),
                _ => None,
            },
            Expr::Not(v) => Some(Value::Bool(!truth(v)?)),
            Expr::And(terms) => {
                for term in terms {
                    if !truth(term)? {
                        return Some(Value::Bool(false));
                    }
                }
                Some(Value::Bool(true))
            }
            Expr::Or(terms) => {
                for term in terms {
                    if truth(term)? {
                        return Some(Value::Bool(true));
                    }
                }
                Some(Value::Bool(false))
            }
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => {
                if truth(condition)? {
                    eval(then_expr)
                } else {
                    eval(else_expr)
                }
            }
            Expr::Eq(a, b) => Some(Value::Bool(eval(a)? == eval(b)?)),
            Expr::Neq(a, b) => Some(Value::Bool(eval(a)? != eval(b)?)),
            Expr::Lt(a, b) | Expr::Lte(a, b) | Expr::Gt(a, b) | Expr::Gte(a, b) => {
                let (Value::Num(a), Value::Num(b)) = (eval(a)?, eval(b)?) else {
                    return None;
                };
                Some(Value::Bool(match expr {
                    Expr::Lt(..) => a < b,
                    Expr::Lte(..) => a <= b,
                    Expr::Gt(..) => a > b,
                    Expr::Gte(..) => a >= b,
                    _ => unreachable!(),
                }))
            }
            Expr::MapContainsKey { .. } => Some(Value::Bool(state.map.is_some())),
            Expr::MapValue { .. } => state.map.map(Value::Num),
            Expr::MapGet { .. } => Some(match state.map {
                Some(n) => Value::Num(n),
                None if absent_is_none => Value::Optional(None),
                None => Value::Num(0),
            }),
            other => panic!("unsupported truth-table expression {other:?}"),
        }
    }

    #[test]
    fn extended_rules_never_refute_pairs_with_a_concrete_shared_witness() {
        let atoms = vec![
            Expr::Bool(true),
            Expr::Bool(false),
            binding("p"),
            negate(binding("p")),
            eq(binding("x"), binding("y")),
            neq(binding("x"), binding("y")),
            eq(binding("x"), binding("z")),
            neq(binding("y"), binding("z")),
            Expr::Lt(Box::new(binding("x")), Box::new(Expr::U64(1))),
            Expr::Lte(Box::new(binding("x")), Box::new(Expr::U64(2))),
            Expr::Gt(Box::new(binding("x")), Box::new(Expr::U64(2))),
            Expr::Gte(Box::new(binding("x")), Box::new(Expr::U64(u64::MAX))),
            eq(binding("x"), Expr::U64(0)),
            eq(binding("x"), Expr::U64(2)),
            contains(),
            negate(contains()),
            eq(read(true), binding("x")),
            eq(read(false), binding("x")),
            eq(option_view_expr(), binding("wanted")),
            neq(option_view_expr(), binding("wanted")),
            eq(binding("wanted"), Expr::None),
            neq(binding("wanted"), Expr::None),
            eq(binding("wanted"), Expr::Some(Box::new(binding("x")))),
        ];
        let mut expressions = atoms.clone();
        let mut seed = 0x7b1d_209a_u64;
        for _ in 0..192 {
            let mut pick = || {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                atoms[(seed >> 32) as usize % atoms.len()].clone()
            };
            let (a, b, c) = (pick(), pick(), pick());
            expressions.extend([
                Expr::And(vec![a.clone(), Expr::Or(vec![b.clone(), c.clone()])]),
                conditional(a, b, c),
            ]);
        }
        let refuter = Refuter { helpers: &[] };
        let facts: Vec<_> = expressions.iter().map(|e| refuter.facts(e)).collect();
        let mut witnesses = vec![vec![0_u64; 64]; expressions.len()];
        let mut index = 0;
        for absent_is_none in [false, true] {
            for x in [0, 1, 2, u64::MAX] {
                for y in [0, 1, 2, u64::MAX] {
                    for z in [0, 1, 2, u64::MAX] {
                        for p in [false, true] {
                            for map in [None, Some(0), Some(1), Some(u64::MAX)] {
                                for wanted in [None, Some(0), Some(1), Some(u64::MAX)] {
                                    let state = State {
                                        x,
                                        y,
                                        z,
                                        p,
                                        map,
                                        wanted,
                                    };
                                    for (row, expr) in expressions.iter().enumerate() {
                                        if evaluate(expr, &state, absent_is_none)
                                            == Some(Value::Bool(true))
                                        {
                                            witnesses[row][index / 64] |= 1_u64 << (index % 64);
                                        }
                                    }
                                    index += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(index, 4096);
        for (i, a) in expressions.iter().enumerate() {
            for (j, b) in expressions[..=i].iter().enumerate() {
                if witnesses[i]
                    .iter()
                    .zip(&witnesses[j])
                    .any(|(a, b)| a & b != 0)
                {
                    assert!(
                        !refuter.refutes(&facts[i], &facts[j]),
                        "refuted jointly true guards: {a:?}, {b:?}"
                    );
                }
            }
        }
    }
}

mod existential_controls {
    use super::*;
    use meerkat_machine_schema::Quantifier;
    use std::collections::BTreeMap;

    fn binding(name: &str) -> Expr {
        Expr::Binding(name.into())
    }

    fn quantified(kind: Quantifier, name: &str, values: &[bool], body: Expr) -> Expr {
        Expr::Quantified {
            quantifier: kind,
            binding: name.into(),
            over: Box::new(Expr::SeqLiteral(
                values.iter().copied().map(Expr::Bool).collect(),
            )),
            body: Box::new(body),
        }
    }

    fn refutes(a: &Expr, b: &Expr) -> bool {
        let refuter = Refuter { helpers: &[] };
        refuter.refutes(&refuter.facts(a), &refuter.facts(b))
    }

    #[test]
    fn a_positive_existential_implies_its_free_scalar_conditions() {
        let body = Expr::And(vec![binding("row"), binding("p")]);
        let exists = quantified(Quantifier::Any, "row", &[false, true], body);
        assert!(refutes(&exists, &negate(binding("p"))));
        assert!(!refutes(&exists, &binding("p")));
        assert!(refutes(
            &Expr::Eq(Box::new(exists), Box::new(Expr::Bool(true))),
            &negate(binding("p"))
        ));
        // A binder-dependent alternative can succeed without p.
        let either = quantified(
            Quantifier::Any,
            "row",
            &[true],
            Expr::Or(vec![binding("row"), binding("p")]),
        );
        assert!(!refutes(&either, &negate(binding("p"))));
    }

    #[test]
    fn work_declared_release_pair_is_separated_without_an_invariant() {
        let schema =
            meerkat_machine_schema::catalog::dsl::dsl_work_declared_rows_lifecycle_machine();
        let refuter = Refuter {
            helpers: &schema.helpers,
        };
        let facts = |name| {
            refuter.arm_facts(
                schema
                    .transitions
                    .iter()
                    .find(|t| t.name.as_str() == name)
                    .expect("arm"),
            )
        };
        assert!(refuter.refutes(&facts("ReleaseOwed"), &facts("ReleaseRows")));
        let mut mutant = schema.clone();
        let helper = mutant
            .helpers
            .iter_mut()
            .find(|h| h.name == "released_with_mob")
            .expect("helper");
        let Expr::And(terms) = &mut helper.body else {
            panic!("conjunction")
        };
        let before = terms.len();
        terms.retain(|term| !mentions_binding_name(term, "mob_now"));
        assert_eq!(
            terms.len() + 1,
            before,
            "remove exactly the standing-condition guard"
        );
        let refuter = Refuter {
            helpers: &mutant.helpers,
        };
        let facts = |name| {
            refuter.arm_facts(
                mutant
                    .transitions
                    .iter()
                    .find(|t| t.name.as_str() == name)
                    .expect("arm"),
            )
        };
        assert!(
            !refuter.refutes(&facts("ReleaseOwed"), &facts("ReleaseRows")),
            "without the separating condition the pair must remain open"
        );
    }

    #[test]
    fn universal_and_existential_complements_share_only_one_witness() {
        for domain in [&[][..], &[false][..], &[true][..], &[false, true][..]] {
            let all = quantified(Quantifier::All, "x", domain, binding("x"));
            let contrary = quantified(Quantifier::Any, "y", domain, negate(binding("y")));
            assert!(refutes(&all, &contrary));
            assert!(refutes(&contrary, &all));
        }
        let any_true = quantified(Quantifier::Any, "x", &[false, true], binding("x"));
        let any_false = quantified(Quantifier::Any, "y", &[false, true], negate(binding("y")));
        assert!(!refutes(&any_true, &any_false));
        let all_true = quantified(Quantifier::All, "x", &[], binding("x"));
        let all_false = quantified(Quantifier::All, "y", &[], negate(binding("y")));
        assert!(!refutes(&all_true, &all_false));
        assert!(!refutes(
            &quantified(Quantifier::All, "x", &[true], binding("x")),
            &quantified(Quantifier::Any, "y", &[false], negate(binding("y"))),
        ));
        // Free names stay free: x on the right is not that quantifier's y.
        assert!(!refutes(
            &quantified(Quantifier::All, "x", &[true], binding("x")),
            &quantified(Quantifier::Any, "y", &[true], negate(binding("x"))),
        ));
        // A nested binder shadows x, even when both outer binders are x.
        assert!(!refutes(
            &quantified(Quantifier::All, "x", &[true], binding("x")),
            &quantified(
                Quantifier::Any,
                "x",
                &[true],
                quantified(Quantifier::Any, "x", &[false], negate(binding("x")))
            ),
        ));
        // A free name matching the first fresh-name candidate must not be captured.
        assert!(!refutes(
            &quantified(Quantifier::All, "x", &[true], binding("x")),
            &quantified(
                Quantifier::Any,
                "y",
                &[true],
                negate(binding("__exclusive_witness_0"))
            ),
        ));
    }

    #[test]
    fn release_run_starts_complements_are_proved_in_every_phase() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
        let refuter = Refuter {
            helpers: &schema.helpers,
        };
        for phase in [
            "Initializing",
            "Idle",
            "Attached",
            "Running",
            "Retired",
            "Stopped",
            "Destroyed",
        ] {
            let arm = |family| {
                schema
                    .transitions
                    .iter()
                    .find(|t| t.name.as_str() == format!("{family}{phase}"))
                    .expect("release arm")
            };
            let last = arm("ReleaseRunStartsLast");
            let held = arm("ReleaseRunStartsStillHeld");
            assert!(refuter.refutes(&refuter.arm_facts(last), &refuter.arm_facts(held)));
            let mut overlap = held.clone();
            let guard = overlap
                .guards
                .iter_mut()
                .find(|guard| matches!(guard.expr, Expr::Quantified { .. }))
                .expect("existential guard");
            let Expr::Quantified { body, .. } = &mut guard.expr else {
                unreachable!()
            };
            let Expr::Neq(left, right) = &**body else {
                panic!("inequality body")
            };
            **body = Expr::Eq(left.clone(), right.clone());
            assert!(
                !refuter.refutes(&refuter.arm_facts(last), &refuter.arm_facts(&overlap)),
                "a singleton equal hold enables both mutant arms in {phase}"
            );
        }
    }

    #[test]
    fn host_bind_placement_complements_do_not_export_tolerant_reads() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
        let refuter = Refuter {
            helpers: &schema.helpers,
        };
        let arm = |name| {
            schema
                .transitions
                .iter()
                .find(|t| t.name.as_str() == name)
                .expect("host bind arm")
        };
        let replacement = arm("BeginHostBindFreshReplacement");
        let unplaced = arm("BeginHostBindFreshUnplaced");
        assert!(refuter.refutes(
            &refuter.arm_facts(replacement),
            &refuter.arm_facts(unplaced)
        ));
        let mut mixed = unplaced.clone();
        let guard = mixed
            .guards
            .iter_mut()
            .find(|guard| matches!(guard.expr, Expr::Quantified { .. }))
            .expect("universal guard");
        let Expr::Quantified { quantifier, .. } = &mut guard.expr else {
            unreachable!()
        };
        *quantifier = Quantifier::Any;
        assert!(
            !refuter.refutes(&refuter.arm_facts(replacement), &refuter.arm_facts(&mixed)),
            "different retained placements can witness both existential arms"
        );
    }

    #[test]
    fn quantifier_reads_do_not_gain_strict_presence_facts() {
        let map = Box::new(binding("m"));
        let key = Box::new(Expr::U64(0));
        let absent = negate(Expr::MapContainsKey {
            map: map.clone(),
            key: key.clone(),
        });
        for read in [
            Expr::MapValue {
                map: map.clone(),
                key: key.clone(),
            },
            Expr::MapGet { map, key },
        ] {
            // Inside a quantifier an absent read is tolerant. Whether the
            // backend returns zero or None, it is not the number one.
            let exists = quantified(
                Quantifier::Any,
                "row",
                &[true],
                Expr::Neq(Box::new(read), Box::new(Expr::U64(1))),
            );
            assert!(!refutes(&exists, &absent));
        }
    }

    // Independent finite Boolean evaluator: bind each witness in its own
    // environment, including nested quantifiers and shadowing. Empty Any is
    // false; empty All is true. It does not use refuter normalization.
    fn truth(expr: &Expr, values: &BTreeMap<String, bool>) -> bool {
        match expr {
            Expr::Bool(value) => *value,
            Expr::Binding(name) => *values.get(name).expect("Boolean binding"),
            Expr::Not(inner) => !truth(inner, values),
            Expr::And(terms) => terms.iter().all(|term| truth(term, values)),
            Expr::Or(terms) => terms.iter().any(|term| truth(term, values)),
            Expr::Eq(left, right) => truth(left, values) == truth(right, values),
            Expr::Neq(left, right) => truth(left, values) != truth(right, values),
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => truth(
                if truth(condition, values) {
                    then_expr
                } else {
                    else_expr
                },
                values,
            ),
            Expr::Quantified {
                quantifier,
                binding,
                over,
                body,
            } => {
                let Expr::SeqLiteral(domain) = &**over else {
                    panic!("literal domain")
                };
                let satisfies = |value: &Expr| {
                    let mut local = values.clone();
                    local.insert(binding.clone(), truth(value, values));
                    truth(body, &local)
                };
                match quantifier {
                    Quantifier::Any => domain.iter().any(satisfies),
                    Quantifier::All => domain.iter().all(satisfies),
                }
            }
            other => panic!("unsupported Boolean expression: {other:?}"),
        }
    }

    #[test]
    fn quantified_rules_preserve_every_concrete_shared_boolean_witness() {
        let p = binding("p");
        let x = binding("x");
        let bodies = [
            p.clone(),
            x.clone(),
            negate(p.clone()),
            negate(x.clone()),
            Expr::And(vec![p.clone(), x.clone()]),
            Expr::Or(vec![p.clone(), x.clone()]),
            Expr::And(vec![p.clone(), negate(x.clone())]),
            Expr::Or(vec![negate(p.clone()), x.clone()]),
            Expr::Eq(Box::new(p.clone()), Box::new(x.clone())),
            Expr::IfElse {
                condition: Box::new(x.clone()),
                then_expr: Box::new(p.clone()),
                else_expr: Box::new(negate(p.clone())),
            },
            quantified(
                Quantifier::Any,
                "x",
                &[false, true],
                Expr::And(vec![p.clone(), x.clone()]),
            ),
            quantified(Quantifier::All, "x", &[], p.clone()),
        ];
        let mut expressions = vec![
            Expr::Bool(true),
            Expr::Bool(false),
            p.clone(),
            x.clone(),
            negate(p),
            negate(x),
        ];
        for kind in [Quantifier::Any, Quantifier::All] {
            for name in ["x", "p"] {
                for domain in [&[][..], &[false][..], &[true][..], &[false, true][..]] {
                    for body in &bodies {
                        let q = quantified(kind.clone(), name, domain, body.clone());
                        expressions.extend([
                            q.clone(),
                            negate(q.clone()),
                            Expr::Eq(Box::new(q), Box::new(Expr::Bool(false))),
                        ]);
                    }
                }
            }
        }
        let environments = [(false, false), (false, true), (true, false), (true, true)]
            .map(|(p, x)| BTreeMap::from([("p".into(), p), ("x".into(), x)]));
        let witnesses = expressions
            .iter()
            .map(|expr| {
                environments
                    .iter()
                    .enumerate()
                    .fold(0_u8, |mask, (i, env)| {
                        mask | (u8::from(truth(expr, env)) << i)
                    })
            })
            .collect::<Vec<_>>();
        let refuter = Refuter { helpers: &[] };
        let facts = expressions
            .iter()
            .map(|expr| refuter.facts(expr))
            .collect::<Vec<_>>();
        let mut shared = 0;
        for i in 0..expressions.len() {
            for j in 0..=i {
                if witnesses[i] & witnesses[j] != 0 {
                    shared += 1;
                    assert!(
                        !refuter.refutes(&facts[i], &facts[j]),
                        "refuted jointly true quantified guards: {:?}, {:?}",
                        expressions[i],
                        expressions[j]
                    );
                }
            }
        }
        assert!(
            shared > 10_000,
            "exercise independent witnesses, shadowing, empty and negative quantifiers"
        );
        eprintln!(
            "existential Boolean controls: {} expressions, {} environments, {shared} jointly satisfiable pairs",
            expressions.len(),
            environments.len()
        );
    }
}

/// The refuter folds Boolean literals only for well-typed DSL guards. A bare
/// lenient read can instead yield None for an absent key: `read != true` and
/// `read != false` can then both hold. Pin the catalog boundary explicitly,
/// including reads introduced by helper substitution, before trusting a proof.
mod boolean_operand_contract {
    use super::*;

    fn helper_value(refuter: &Refuter<'_>, expr: &Expr, depth: usize) -> Expr {
        if let Expr::Call { helper, args } = expr {
            assert!(
                depth < 64,
                "catalog helper expansion exceeds the contract audit bound"
            );
            if let Some(body) = refuter.inline(helper, args) {
                return helper_value(refuter, &body, depth + 1);
            }
        }
        expr.clone()
    }

    fn has_bare_boolean_read(refuter: &Refuter<'_>, expr: &Expr, depth: usize) -> bool {
        check_read_contract(refuter, expr, depth, &[], &[])
    }

    // Option<bool> payloads lower to MapGet(option, "value") too. That
    // projection is total when the same conjunction establishes Some. A
    // map merely unequal to None does not establish membership of any key.
    fn present_option_payload(expr: &Expr, options: &[Expr], present: &[Expr]) -> bool {
        matches!(expr, Expr::MapGet { map, key }
            if **key == Expr::String("value".into())
                && options.contains(map) && present.contains(map))
    }

    fn option_presence(expr: &Expr, options: &[Expr], present: &mut Vec<Expr>) {
        match expr {
            Expr::And(terms) => {
                for term in terms {
                    option_presence(term, options, present);
                }
            }
            Expr::Neq(a, b) => {
                for (value, none) in [(a, b), (b, a)] {
                    if **none == Expr::None && options.contains(value) {
                        present.push((**value).clone());
                    }
                }
            }
            _ => {}
        }
    }

    fn check_read_contract(
        refuter: &Refuter<'_>,
        expr: &Expr,
        depth: usize,
        options: &[Expr],
        present: &[Expr],
    ) -> bool {
        if let Expr::Eq(left, right) | Expr::Neq(left, right) = expr {
            let left = helper_value(refuter, left, depth);
            let right = helper_value(refuter, right, depth);
            for (read, literal) in [(&left, &right), (&right, &left)] {
                if matches!((read, literal), (Expr::MapGet { .. }, Expr::Bool(_)))
                    && !present_option_payload(read, options, present)
                {
                    return true;
                }
            }
        }
        let check = |child: &Expr| check_read_contract(refuter, child, depth, options, present);
        match expr {
            Expr::Call { helper, args } => {
                assert!(
                    depth < 64,
                    "catalog helper expansion exceeds the contract audit bound"
                );
                args.iter().any(check)
                    || refuter.inline(helper, args).is_some_and(|body| {
                        check_read_contract(refuter, &body, depth + 1, options, present)
                    })
            }
            Expr::FieldAccess { base, .. }
            | Expr::EnumVariantIs { value: base, .. }
            | Expr::EnumStringSetPayload { value: base, .. }
            | Expr::Not(base)
            | Expr::Some(base)
            | Expr::Len(base)
            | Expr::Head(base)
            | Expr::MapKeys(base)
            | Expr::SeqElements(base) => check(base),
            Expr::Eq(a, b)
            | Expr::Neq(a, b)
            | Expr::Lt(a, b)
            | Expr::Lte(a, b)
            | Expr::Gt(a, b)
            | Expr::Gte(a, b)
            | Expr::Add(a, b)
            | Expr::Sub(a, b)
            | Expr::MapGet { map: a, key: b }
            | Expr::MapValue { map: a, key: b }
            | Expr::MapContainsKey { map: a, key: b }
            | Expr::Contains {
                collection: a,
                value: b,
            }
            | Expr::Count {
                collection: a,
                value: b,
            }
            | Expr::SeqStartsWith { seq: a, prefix: b } => check(a) || check(b),
            Expr::And(terms) => {
                let mut present = present.to_vec();
                option_presence(expr, options, &mut present);
                terms
                    .iter()
                    .any(|term| check_read_contract(refuter, term, depth, options, &present))
            }
            Expr::Or(terms) | Expr::SeqLiteral(terms) => terms.iter().any(check),
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => check(condition) || check(then_expr) || check(else_expr),
            Expr::MapLiteral(entries) => entries
                .iter()
                .any(|(key, value)| check(key) || check(value)),
            // Do not carry binding facts across a quantifier that could shadow
            // them. New option projections here need explicit typed handling.
            Expr::Quantified { over, body, .. } => {
                check(over) || check_read_contract(refuter, body, depth, &[], &[])
            }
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
            | Expr::Binding(_)
            | Expr::Variant(_)
            | Expr::None => false,
        }
    }

    #[test]
    fn catalog_guards_never_compare_bare_lenient_reads_to_boolean_literals() {
        let mut checked = 0;
        let mut violations = Vec::new();
        for machine in canonical_machine_schemas() {
            let refuter = Refuter {
                helpers: &machine.helpers,
            };
            for arm in &machine.transitions {
                let alphabet = match arm.on {
                    TriggerMatch::Input { .. } => &machine.inputs,
                    TriggerMatch::Signal { .. } => &machine.signals,
                };
                let variant = alphabet
                    .variant_named(arm.on.variant_str())
                    .expect("trigger");
                let options: Vec<Expr> = variant
                    .fields
                    .iter()
                    .filter(|field| arm.on.bindings().contains(&field.name))
                    .filter(|field| {
                        field.ty
                            == meerkat_machine_schema::TypeRef::Option(Box::new(
                                meerkat_machine_schema::TypeRef::Bool,
                            ))
                    })
                    .map(|field| Expr::Binding(field.name.as_str().into()))
                    .collect();
                for guard in &arm.guards {
                    checked += 1;
                    if check_read_contract(&refuter, &guard.expr, 0, &options, &[]) {
                        violations.push(format!(
                            "{} {}: {:?}",
                            machine.machine, arm.name, guard.expr
                        ));
                    }
                }
            }
        }
        assert!(checked > 0, "audit must visit actual catalog guards");
        assert!(
            violations.is_empty(),
            "Boolean folding requires a total Boolean operand; new nullable read shapes need a proof-rule change before baselining:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn option_payload_exception_requires_typed_presence_in_the_conjunction() {
        let refuter = Refuter { helpers: &[] };
        let option = Expr::Binding("option".into());
        let comparison = Expr::Eq(
            Box::new(Expr::MapGet {
                map: Box::new(option.clone()),
                key: Box::new(Expr::String("value".into())),
            }),
            Box::new(Expr::Bool(true)),
        );
        let presence = Expr::Neq(Box::new(option.clone()), Box::new(Expr::None));
        let options = [option];
        let guarded = Expr::And(vec![presence.clone(), comparison.clone()]);
        assert!(!check_read_contract(&refuter, &guarded, 0, &options, &[]));
        // A map is not an Option merely because it is compared with None.
        assert!(check_read_contract(&refuter, &guarded, 0, &[], &[]));
        assert!(check_read_contract(&refuter, &comparison, 0, &options, &[]));
        // Presence in an alternative cannot justify the other branch's read.
        assert!(check_read_contract(
            &refuter,
            &Expr::Or(vec![presence, comparison.clone()]),
            0,
            &options,
            &[]
        ));
        let unrelated = Expr::Neq(
            Box::new(Expr::Binding("unrelated".into())),
            Box::new(Expr::None),
        );
        assert!(check_read_contract(
            &refuter,
            &Expr::And(vec![unrelated, comparison]),
            0,
            &options,
            &[]
        ));
    }

    #[test]
    fn contract_detects_direct_and_helper_hidden_nullable_boolean_reads() {
        use meerkat_machine_schema::{FieldDisclosure, FieldSchema, TypeRef};
        let read = Expr::MapGet {
            map: Box::new(Expr::Binding("m".into())),
            key: Box::new(Expr::U64(0)),
        };
        let refuter = Refuter { helpers: &[] };
        for value in [false, true] {
            for reverse in [false, true] {
                let (a, b) = if reverse {
                    (Expr::Bool(value), read.clone())
                } else {
                    (read.clone(), Expr::Bool(value))
                };
                for comparison in [
                    Expr::Eq(Box::new(a.clone()), Box::new(b.clone())),
                    Expr::Neq(Box::new(a), Box::new(b)),
                ] {
                    assert!(has_bare_boolean_read(&refuter, &comparison, 0));
                }
            }
        }
        assert!(!has_bare_boolean_read(
            &refuter,
            &Expr::Eq(Box::new(read.clone()), Box::new(Expr::U64(1))),
            0
        ));
        assert!(!has_bare_boolean_read(
            &refuter,
            &Expr::Eq(
                Box::new(Expr::Some(Box::new(read.clone()))),
                Box::new(Expr::Some(Box::new(Expr::Bool(true))))
            ),
            0
        ));
        let strict = Expr::MapValue {
            map: Box::new(Expr::Binding("m".into())),
            key: Box::new(Expr::U64(0)),
        };
        assert!(!has_bare_boolean_read(
            &refuter,
            &Expr::Eq(Box::new(strict), Box::new(Expr::Bool(true))),
            0
        ));
        // These synthetic helpers forge the forbidden lowering; valid DSL
        // cannot currently supply a nullable read where a Bool is required.
        let helpers = [
            HelperSchema {
                name: "is_not_true".into(),
                params: vec![FieldSchema {
                    name: FieldId::parse("value").expect("parameter"),
                    ty: TypeRef::Bool,
                    disclosure: FieldDisclosure::Visible,
                }],
                returns: TypeRef::Bool,
                body: Expr::Neq(
                    Box::new(Expr::Binding("value".into())),
                    Box::new(Expr::Bool(true)),
                ),
            },
            HelperSchema {
                name: "nullable_read".into(),
                params: vec![],
                returns: TypeRef::Bool,
                body: read.clone(),
            },
        ];
        let refuter = Refuter { helpers: &helpers };
        assert!(has_bare_boolean_read(
            &refuter,
            &Expr::Call {
                helper: "is_not_true".into(),
                args: vec![read]
            },
            0
        ));
        assert!(has_bare_boolean_read(
            &refuter,
            &Expr::Neq(
                Box::new(Expr::Call {
                    helper: "nullable_read".into(),
                    args: vec![]
                }),
                Box::new(Expr::Bool(false))
            ),
            0
        ));
    }
}

mod record_congruence_controls {
    use super::*;
    use std::collections::BTreeMap;

    fn binding(name: &str) -> Expr {
        Expr::Binding(name.into())
    }
    fn field(base: Expr, name: &str) -> Expr {
        Expr::FieldAccess {
            base: Box::new(base),
            field: FieldId::parse(name).expect("field"),
        }
    }
    fn eq(a: Expr, b: Expr) -> Expr {
        Expr::Eq(Box::new(a), Box::new(b))
    }
    fn neq(a: Expr, b: Expr) -> Expr {
        Expr::Neq(Box::new(a), Box::new(b))
    }
    fn refutes(a: &Expr, b: &Expr) -> bool {
        let refuter = Refuter { helpers: &[] };
        refuter.refutes(&refuter.facts(a), &refuter.facts(b))
    }

    #[test]
    fn equal_records_have_equal_matching_fields_and_nested_projections() {
        let same = eq(binding("a"), binding("b"));
        assert!(refutes(
            &same,
            &neq(field(binding("a"), "phase"), field(binding("b"), "phase"))
        ));
        assert!(refutes(
            &same,
            &Expr::And(vec![
                eq(field(binding("a"), "phase"), Expr::U64(0)),
                eq(field(binding("b"), "phase"), Expr::U64(1)),
            ])
        ));
        let nested = |name| field(field(binding(name), "inner"), "phase");
        assert!(refutes(&same, &neq(nested("a"), nested("b"))));
        assert!(!refutes(
            &same,
            &neq(field(binding("a"), "phase"), field(binding("b"), "rank"))
        ));
        // Equal projections do not make their parent records equal.
        assert!(!refutes(
            &eq(field(binding("a"), "phase"), field(binding("b"), "phase")),
            &neq(binding("a"), binding("b")),
        ));
        assert!(!refutes(&Expr::Bool(true), &neq(nested("a"), nested("b"))));
        let chained = Expr::And(vec![same, eq(binding("b"), binding("c"))]);
        assert!(refutes(&chained, &neq(nested("a"), nested("c"))));
    }

    #[test]
    fn routing_pairs_need_the_same_record_identity() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
        let refuter = Refuter {
            helpers: &schema.helpers,
        };
        for (forward, replay, phases) in [
            (
                "ClaimModelRoutingHandoffImported",
                "ClaimModelRoutingHandoffAlreadyClaimed",
                &["Idle", "Attached", "Running"][..],
            ),
            (
                "RealizeModelRoutingHandoffClaimed",
                "RealizeModelRoutingHandoffAlreadyRealized",
                &["Idle", "Attached", "Running"][..],
            ),
            (
                "DenyModelRoutingHandoffPending",
                "DenyModelRoutingHandoffAlreadyDenied",
                &["Idle", "Attached", "Running"][..],
            ),
            (
                "ArchiveUnresolvedModelRoutingHandoffPending",
                "ArchiveUnresolvedModelRoutingHandoffAlreadyArchived",
                &["Retired"][..],
            ),
        ] {
            for phase in phases {
                let arm = |family| {
                    let name = format!("{family}{phase}");
                    schema
                        .transitions
                        .iter()
                        .find(|t| t.name.as_str() == name)
                        .expect("handoff arm")
                };
                let forward = arm(forward);
                let replay = arm(replay);
                assert!(refuter.refutes(&refuter.arm_facts(forward), &refuter.arm_facts(replay)));
                let mut unrelated = replay.clone();
                let count = unrelated.guards.len();
                unrelated
                    .guards
                    .retain(|guard| !mentions_field(&guard.expr, "model_routing_handoff"));
                assert_eq!(unrelated.guards.len() + 1, count);
                assert!(
                    !refuter.refutes(&refuter.arm_facts(forward), &refuter.arm_facts(&unrelated)),
                    "without stored-record identity distinct phase projections can overlap: {}",
                    replay.name
                );
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Value {
        Bool(bool),
        Number(u64),
        Record(BTreeMap<String, Value>),
    }
    fn record(bits: u64) -> Value {
        Value::Record(BTreeMap::from([
            ("phase".into(), Value::Number(bits & 1)),
            ("rank".into(), Value::Number(bits >> 1)),
            (
                "inner".into(),
                Value::Record(BTreeMap::from([("phase".into(), Value::Number(bits >> 1))])),
            ),
        ]))
    }
    // Evaluate original records and projections independently of the refuter's
    // equality classes. Missing fields are undefined, not invented equalities.
    fn evaluate(expr: &Expr, env: &BTreeMap<String, Value>) -> Option<Value> {
        let eval = |expr| evaluate(expr, env);
        let truth = |expr| match eval(expr)? {
            Value::Bool(v) => Some(v),
            _ => None,
        };
        match expr {
            Expr::Bool(value) => Some(Value::Bool(*value)),
            Expr::U64(value) => Some(Value::Number(*value)),
            Expr::Binding(name) => env.get(name).cloned(),
            Expr::FieldAccess { base, field } => match eval(base)? {
                Value::Record(fields) => fields.get(field.as_str()).cloned(),
                _ => None,
            },
            Expr::Eq(a, b) => Some(Value::Bool(eval(a)? == eval(b)?)),
            Expr::Neq(a, b) => Some(Value::Bool(eval(a)? != eval(b)?)),
            Expr::Not(inner) => Some(Value::Bool(!truth(inner)?)),
            Expr::And(terms) => {
                for term in terms {
                    if !truth(term)? {
                        return Some(Value::Bool(false));
                    }
                }
                Some(Value::Bool(true))
            }
            Expr::Or(terms) => {
                for term in terms {
                    if truth(term)? {
                        return Some(Value::Bool(true));
                    }
                }
                Some(Value::Bool(false))
            }
            other => panic!("unsupported record expression: {other:?}"),
        }
    }

    #[test]
    fn record_rules_preserve_every_concrete_shared_witness() {
        let mut expressions = vec![Expr::Bool(true), Expr::Bool(false)];
        for a in ["a", "b", "c"] {
            for b in ["a", "b", "c"] {
                expressions.push(eq(binding(a), binding(b)));
                expressions.push(neq(binding(a), binding(b)));
                for name in ["phase", "rank"] {
                    expressions.push(eq(field(binding(a), name), field(binding(b), name)));
                    expressions.push(neq(field(binding(a), name), field(binding(b), name)));
                }
            }
            for path in [
                vec!["phase"],
                vec!["rank"],
                vec!["inner", "phase"],
                vec!["absent"],
            ] {
                let projection = path.iter().fold(binding(a), |base, name| field(base, name));
                for value in [0, 1] {
                    expressions.push(eq(projection.clone(), Expr::U64(value)));
                    expressions.push(neq(projection.clone(), Expr::U64(value)));
                    expressions.push(Expr::And(vec![
                        eq(binding(a), binding("b")),
                        eq(projection.clone(), Expr::U64(value)),
                    ]));
                }
            }
        }
        expressions.push(Expr::And(vec![
            eq(binding("a"), binding("b")),
            eq(binding("b"), binding("c")),
        ]));
        expressions.push(Expr::And(vec![
            Expr::Or(vec![
                eq(binding("a"), binding("b")),
                eq(binding("c"), binding("b")),
            ]),
            eq(field(binding("a"), "phase"), Expr::U64(0)),
            eq(field(binding("c"), "phase"), Expr::U64(0)),
        ]));
        let mut witnesses = vec![0_u64; expressions.len()];
        for a in 0..4 {
            for b in 0..4 {
                for c in 0..4 {
                    let env = BTreeMap::from([
                        ("a".into(), record(a)),
                        ("b".into(), record(b)),
                        ("c".into(), record(c)),
                    ]);
                    for (i, expr) in expressions.iter().enumerate() {
                        if evaluate(expr, &env) == Some(Value::Bool(true)) {
                            witnesses[i] |= 1_u64 << (a * 16 + b * 4 + c);
                        }
                    }
                }
            }
        }
        let refuter = Refuter { helpers: &[] };
        let facts = expressions
            .iter()
            .map(|expr| refuter.facts(expr))
            .collect::<Vec<_>>();
        let mut shared = 0;
        for i in 0..expressions.len() {
            for j in 0..=i {
                if witnesses[i] & witnesses[j] != 0 {
                    shared += 1;
                    assert!(
                        !refuter.refutes(&facts[i], &facts[j]),
                        "refuted jointly true record guards: {:?}, {:?}",
                        expressions[i],
                        expressions[j]
                    );
                }
            }
        }
        assert!(shared > 1_000);
        eprintln!(
            "record congruence controls: {} expressions, 64 environments, {shared} jointly satisfiable pairs",
            expressions.len()
        );
    }
}

#[path = "transition_arm_exclusivity/map_congruence_controls.rs"]
mod map_congruence_controls;

#[path = "transition_arm_exclusivity/live_context_invariant_controls.rs"]
mod live_context_invariant_controls;

#[path = "transition_arm_exclusivity/bounded_successor_controls.rs"]
mod bounded_successor_controls;

#[path = "transition_arm_exclusivity/live_supersession_controls.rs"]
mod live_supersession_controls;

#[path = "transition_arm_exclusivity/placed_completion_custody_controls.rs"]
mod placed_completion_custody_controls;
#[path = "transition_arm_exclusivity/placed_kickoff_custody_controls.rs"]
mod placed_kickoff_custody_controls;
#[path = "transition_arm_exclusivity/remote_turn_custody_controls.rs"]
mod remote_turn_custody_controls;

#[path = "transition_arm_exclusivity/present_option_controls.rs"]
mod present_option_controls;

#[path = "transition_arm_exclusivity/binding_helper_controls.rs"]
mod binding_helper_controls;

#[path = "transition_arm_exclusivity/kickoff_phase_controls.rs"]
mod kickoff_phase_controls;

#[path = "transition_arm_exclusivity/finite_admission_controls.rs"]
mod finite_admission_controls;

#[path = "transition_arm_exclusivity/live_closed_controls.rs"]
mod live_closed_controls;

#[path = "transition_arm_exclusivity/rotation_receipt_controls.rs"]
mod rotation_receipt_controls;
