#![allow(clippy::expect_used, clippy::panic, clippy::print_stdout)]
//! Contract: a transition reads the value of a state option only where the
//! transition itself shows the option to be present.
//!
//! `self.field.get("value")` on a state field of type `Option<T>` is a
//! lenient read. Where the option is absent the three executors of a machine
//! do not agree: the generated authority takes the default of the payload
//! type (an empty string, zero), the kernel interpreter refuses the
//! transition with an evaluation error, and the TLA+ model reads its own
//! "none" value. A guard's value-projected map read was made strict for the
//! same reason (#1811); a state option's read was not, in any section.
//!
//! This test walks every transition of `canonical_machine_schemas()` in the
//! order the executors evaluate it and asks, for each such read, whether the
//! transition proves the option present at that point. What it knows at a
//! point is a list of cases. A case names options that are present and
//! options that are absent there, and what a field or the phase equals or
//! does not equal; a read is proved when every case holds its option
//! present.
//!
//! * Guards are one conjunction, evaluated in declaration order: a later
//!   guard, and a later conjunct of the same guard, sees what the earlier
//!   ones established. `x != None` and `x == Some(..)` establish presence
//!   (`is_some()` lowers to the first), `x == None` absence. `||` leaves one
//!   case for each disjunct, and a later test that contradicts a case
//!   removes it; `!` exchanges the true and the false reading; a boolean
//!   `if/else` is read as its two paths; a call of a helper the schema
//!   defines is read as its body with the arguments substituted.
//! * A comparison of a field or of the phase with a constant (a phase, an
//!   enum variant, a text, a number) proves no read. It removes the cases a
//!   comparison with another constant of the same kind contradicts. The
//!   guards start in a phase the transition leaves. What is known of a field
//!   ends where the field is written, and what is known of the phase ends
//!   with the guards.
//! * Updates apply in order to one state. `self.x = Some(..)` makes `x`
//!   present, `self.x = None` clears it, `self.x = self.y` copies what is
//!   known of `y`, and any other assignment leaves `x` unknown, as does an
//!   update of another kind that names `x`.
//! * `if c { .. } else { .. }` in an update list runs its then side with
//!   what `c` establishes and its else side with what `!c` establishes, and
//!   leaves the cases of both sides. Inside one expression `&&`, `||` and
//!   `if/else` evaluate in order and stop early, so
//!   `x == None || x.get("value") == y` proves its read.
//! * A loop body and a quantifier body prove their own reads: nothing known
//!   before the loop counts inside it, and an option the body assigns is
//!   unknown after it.
//! * A helper's arguments are evaluated before its body, so a read inside an
//!   argument is judged at the call site; a read of a parameter is judged in
//!   the body with the caller's knowledge. A native helper (typed Rust
//!   beside the definition) takes its arguments as values and holds no
//!   lenient read: only its arguments are judged. One that is handed a state
//!   option itself is not looked into, and no read is counted for it.
//! * The value of a conditional, or of the result of a helper the schema
//!   defines, can be one state option or another. A read of it is a read of
//!   each, with what the condition establishes on its side.
//! * An effect payload reads the state the updates leave. It is judged
//!   against that state, never against the guards alone.
//!
//! A read of an option that an update of the same transition has just
//! cleared is refused outright: no declared invariant can make it present,
//! and the baseline cannot accept it. `RestoreConsumedFiniteSwitchTurn` had
//! that shape (its effect read the request id its update had cleared).
//!
//! What does not count as proof by the transition: a comparison of the read
//! value itself (`x.get("value") > 1` says nothing in an executor that
//! defaults), a sibling option that is always written together with this
//! one, and a declared invariant. A read that rests on one of these is
//! listed in `BASELINE`. Its unit is a transition and an option: a line
//! names a transition, the options it reads without proof and the reason
//! they share, and stands for every read of those options in that
//! transition. The reason is checked:
//!
//! * `invariant:<name>` (`+` joins several): every name is an invariant the
//!   machine declares, named once. Started from a state in which the named
//!   invariants hold, the walk proves every read of the option in the
//!   transition, wherever it stands; with any one of them left out it does
//!   not. So the line holds wherever the invariant holds. The invariant is
//!   no reason for a read that stands before the guard that selects its
//!   case, for a read that follows the arm's own write of the option, or on
//!   an arm that does not meet its condition.
//! * `unproven`: no invariant the machine declares proves the read by
//!   itself. Two that prove it only together are not searched for, so such
//!   a read may stand as `unproven`. The line pins how many reads of the
//!   option nothing supports (`option*2` for two), so one more of them is
//!   refused as well.
//!
//! The baseline can only shrink: a read it does not list fails, and so does
//! an entry whose read is proved, gone, or renamed. The printer proposes a
//! reason for a read the baseline does not list.
//!
//! Outside this test: value reads of what can be no state option. The walk
//! counts them by what they read (an input, loop or quantifier binding; a
//! member of a record; a map lookup such as
//! `self.m.get_cloned(k).get("value")`; a helper's result; a literal
//! option), and the printer shows the counts. A value read of any other
//! shape is refused: nothing says it reads no state option. Reads inside
//! invariants are not walked. The test also does not make the executors
//! agree on an absent read; it keeps absent reads out.

use std::collections::{BTreeMap, BTreeSet};

use meerkat_machine_schema::identity::{EnumTypeId, EnumVariantId, FieldId, PhaseId};
use meerkat_machine_schema::{
    Expr, Guard, HelperSchema, InvariantSchema, MachineSchema, TransitionSchema, TypeRef, Update,
    canonical_machine_schemas,
};

const UNPROVEN: &str = "unproven";
const INVARIANT_PREFIX: &str = "invariant:";
const MAX_INLINE_DEPTH: usize = 8;
/// Past this many cases the walk keeps only what all of them hold.
const MAX_CASES: usize = 64;
const OPTION_PAYLOAD_KEY: &str = "value";

/// The section of a transition a read stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Guard,
    Update,
    Effect,
}

/// What the transition itself establishes about one read, weakest last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    /// The option is present whenever the read is evaluated.
    Proved,
    /// Nothing in the transition says the option is present.
    Unproved,
    /// An update of this transition left the option absent on a path that
    /// reaches the read.
    Cleared,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    section: Section,
    field: String,
    verdict: Verdict,
}

/// What the phase is called where a case says what it equals.
const PHASE: &str = "<phase>";

/// A constant that a field or the phase is compared with. Two constants of
/// one kind with different values are different values; of two constants of
/// different kinds nothing is known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Constant {
    /// `phase`, `text`, `number`, or the enum of a variant.
    kind: String,
    value: String,
}

impl Constant {
    fn of(expr: &Expr) -> Option<Self> {
        let (kind, value) = match expr {
            Expr::Phase(phase) => ("phase".to_owned(), phase.as_str().to_owned()),
            Expr::NamedVariant { enum_name, variant } => (
                format!("enum {}", enum_name.as_str()),
                variant.as_str().to_owned(),
            ),
            Expr::String(text) => ("text".to_owned(), text.clone()),
            Expr::U64(number) => ("number".to_owned(), number.to_string()),
            _ => return None,
        };
        Some(Self { kind, value })
    }

    fn excludes(&self, other: &Self) -> bool {
        self.kind == other.kind && self.value != other.value
    }
}

/// One way the state can stand at a point of a transition: the options that
/// are present and absent, and what a field or the phase equals or does not
/// equal. The second pair proves no read; it removes the cases a later test
/// contradicts.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Case {
    present: BTreeSet<String>,
    absent: BTreeSet<String>,
    equals: BTreeMap<String, Constant>,
    differs: BTreeSet<(String, Constant)>,
}

impl Case {
    fn present(field: &str) -> Self {
        Self {
            present: BTreeSet::from([field.to_owned()]),
            ..Self::default()
        }
    }

    fn absent(field: &str) -> Self {
        Self {
            absent: BTreeSet::from([field.to_owned()]),
            ..Self::default()
        }
    }

    /// `subject` equals `constant`, or does not.
    fn compared(subject: &str, constant: Constant, equal: bool) -> Self {
        let mut case = Self::default();
        if equal {
            case.equals.insert(subject.to_owned(), constant);
        } else {
            case.differs.insert((subject.to_owned(), constant));
        }
        case
    }

    /// Both cases at once, unless they contradict each other: an option
    /// present in one and absent in the other, a subject equal to two
    /// different constants, or equal to the constant it differs from.
    fn and(&self, other: &Self) -> Option<Self> {
        let mut joined = self.clone();
        joined.present.extend(other.present.iter().cloned());
        joined.absent.extend(other.absent.iter().cloned());
        if !joined.present.is_disjoint(&joined.absent) {
            return None;
        }
        for (subject, constant) in &other.equals {
            match joined.equals.get(subject) {
                Some(held) if held.excludes(constant) => return None,
                // The same constant, or one of another kind: the one held
                // stays.
                Some(_) => {}
                None => {
                    joined.equals.insert(subject.clone(), constant.clone());
                }
            }
        }
        joined.differs.extend(other.differs.iter().cloned());
        let contradicted = joined
            .differs
            .iter()
            .any(|(subject, constant)| joined.equals.get(subject) == Some(constant));
        (!contradicted).then_some(joined)
    }

    /// Nothing is known of `field` any more: neither its presence nor what
    /// it equals.
    fn forget(&mut self, field: &str) {
        self.present.remove(field);
        self.absent.remove(field);
        self.equals.remove(field);
        self.differs.retain(|(subject, _)| subject != field);
    }
}

/// The one case that says nothing.
fn nothing_known() -> Vec<Case> {
    vec![Case::default()]
}

/// Past `MAX_CASES`, the one case that holds what every case holds.
fn bounded(cases: Vec<Case>) -> Vec<Case> {
    if cases.len() <= MAX_CASES {
        return cases;
    }
    let mut rest = cases.into_iter();
    let first = rest.next().unwrap_or_default();
    vec![rest.fold(first, |common, next| {
        Case {
            present: common
                .present
                .intersection(&next.present)
                .cloned()
                .collect(),
            absent: common.absent.intersection(&next.absent).cloned().collect(),
            equals: common
                .equals
                .into_iter()
                .filter(|(subject, constant)| next.equals.get(subject) == Some(constant))
                .collect(),
            differs: common
                .differs
                .intersection(&next.differs)
                .cloned()
                .collect(),
        }
    })]
}

/// Every case of `left` together with every case of `right`.
fn both(left: &[Case], right: &[Case]) -> Vec<Case> {
    let mut joined = BTreeSet::new();
    for a in left {
        for b in right {
            if let Some(case) = a.and(b) {
                joined.insert(case);
            }
        }
    }
    bounded(joined.into_iter().collect())
}

/// The cases of `left` and the cases of `right`.
fn either(left: Vec<Case>, right: Vec<Case>) -> Vec<Case> {
    let cases: BTreeSet<Case> = left.into_iter().chain(right).collect();
    bounded(cases.into_iter().collect())
}

/// What is known at one point of a transition.
#[derive(Debug, Clone)]
struct Known {
    /// The cases that can stand here. No case at all means the walk found
    /// the point unreachable; nothing is taken as proved there.
    cases: Vec<Case>,
    /// The options an update of this transition may have left absent.
    cleared: BTreeSet<String>,
    /// Whether this point stands inside a loop or quantifier body.
    in_a_body: bool,
}

impl Known {
    /// Before the guards: the transition leaves one of its `from` phases.
    fn at_entry(from: &[PhaseId]) -> Self {
        let cases = from
            .iter()
            .map(|phase| {
                let constant = Constant {
                    kind: "phase".to_owned(),
                    value: phase.as_str().to_owned(),
                };
                Case::compared(PHASE, constant, true)
            })
            .collect();
        Self {
            cases: either(cases, Vec::new()),
            cleared: BTreeSet::new(),
            in_a_body: false,
        }
    }

    fn with(&self, more: &[Case]) -> Self {
        Self {
            cases: both(&self.cases, more),
            cleared: self.cleared.clone(),
            in_a_body: self.in_a_body,
        }
    }

    /// What a loop or quantifier body starts from: nothing present.
    fn for_a_body(&self) -> Self {
        Self {
            cases: nothing_known(),
            cleared: self.cleared.clone(),
            in_a_body: true,
        }
    }

    /// Nothing is known of `field` any more in any case.
    fn forget(&mut self, field: &str) {
        let cases: BTreeSet<Case> = std::mem::take(&mut self.cases)
            .into_iter()
            .map(|mut case| {
                case.forget(field);
                case
            })
            .collect();
        self.cases = cases.into_iter().collect();
    }

    fn proves(&self, field: &str) -> bool {
        !self.cases.is_empty() && self.cases.iter().all(|case| case.present.contains(field))
    }
}

/// One machine's transitions, walked in evaluation order.
struct Walker<'a> {
    helpers: Vec<&'a HelperSchema>,
    /// The state fields of type `Option<T>`.
    options: BTreeSet<&'a str>,
    reads: Vec<Read>,
    /// How many of the reads stand inside a loop or quantifier body.
    reads_in_a_body: usize,
    /// Calls of a helper the schema defines whose body could not be read
    /// (wrong argument count, or nesting past `MAX_INLINE_DEPTH`): a read
    /// inside them would go unseen, so the contract refuses them.
    opaque_calls: BTreeSet<String>,
    /// The value reads of anything that cannot be a state option, by what
    /// they read. The contract does not judge them.
    outside: BTreeMap<&'static str, usize>,
    /// Value reads of a shape the walk does not know. Whether such a read
    /// can be of a state option is not known, so the contract refuses it.
    unknown_shapes: BTreeSet<String>,
}

/// What a value read that is outside this contract reads.
mod outside {
    pub(super) const BINDING: &str = "an input, loop or quantifier binding";
    pub(super) const MEMBER: &str = "a member of a record";
    pub(super) const LOOKUP: &str = "a map lookup";
    pub(super) const HELPER_RESULT: &str = "a helper's result";
    pub(super) const LITERAL: &str = "a literal option";
}

impl<'a> Walker<'a> {
    fn new(machine: &'a MachineSchema) -> Self {
        Self {
            helpers: machine.helpers.iter().chain(&machine.derived).collect(),
            options: machine
                .state
                .fields
                .iter()
                .filter(|field| matches!(field.ty, TypeRef::Option(_)))
                .map(|field| field.name.as_str())
                .collect(),
            reads: Vec::new(),
            reads_in_a_body: 0,
            opaque_calls: BTreeSet::new(),
            outside: BTreeMap::new(),
            unknown_shapes: BTreeSet::new(),
        }
    }

    fn option_field<'e>(&self, expr: &'e Expr) -> Option<&'e str> {
        match expr {
            Expr::Field(field) if self.options.contains(field.as_str()) => Some(field.as_str()),
            _ => None,
        }
    }

    /// The expression whose value `expr` reads, when `expr` is a value read:
    /// `subject.get("value")`.
    fn value_subject(expr: &Expr) -> Option<&Expr> {
        let Expr::MapGet { map, key } = expr else {
            return None;
        };
        match &**key {
            Expr::String(name) if name == OPTION_PAYLOAD_KEY => Some(map),
            _ => None,
        }
    }

    /// Records a read for every state option the value of `subject` can be:
    /// the option itself, a side of a conditional (read with what the
    /// condition establishes on that side), or the body of a helper the
    /// schema defines. Says whether there was one.
    fn judge(&mut self, subject: &Expr, known: &Known, section: Section, depth: usize) -> bool {
        match subject {
            Expr::Field(field) if self.options.contains(field.as_str()) => {
                let field = field.as_str();
                let verdict = if known.proves(field) {
                    Verdict::Proved
                } else if known.cleared.contains(field) {
                    Verdict::Cleared
                } else {
                    Verdict::Unproved
                };
                self.reads_in_a_body += usize::from(known.in_a_body);
                self.reads.push(Read {
                    section,
                    field: field.to_owned(),
                    verdict,
                });
                true
            }
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => {
                let then_known = known.with(&self.established(condition, true, depth));
                let else_known = known.with(&self.established(condition, false, depth));
                let on_the_then_side = self.judge(then_expr, &then_known, section, depth);
                let on_the_else_side = self.judge(else_expr, &else_known, section, depth);
                on_the_then_side || on_the_else_side
            }
            Expr::Call { helper, args } => match self.inline(helper, args, depth) {
                Some(body) => self.judge(&body, known, section, depth + 1),
                None => false,
            },
            _ => false,
        }
    }

    /// Counts a value read of `subject`, which can be no state option, under
    /// what it reads.
    fn note_outside(&mut self, subject: &Expr) {
        let reads = match subject {
            Expr::Binding(_) => outside::BINDING,
            Expr::FieldAccess { .. } => outside::MEMBER,
            // `m.get(k)`, and the key `value` of a state map.
            Expr::MapGet { .. } | Expr::MapValue { .. } | Expr::Field(_) => outside::LOOKUP,
            // `m.get_cloned(k)` lowers to this conditional.
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } if matches!(**condition, Expr::MapContainsKey { .. })
                && matches!(**then_expr, Expr::Some(_))
                && matches!(**else_expr, Expr::None) =>
            {
                outside::LOOKUP
            }
            Expr::Call { .. } => outside::HELPER_RESULT,
            Expr::Some(_) | Expr::None => outside::LITERAL,
            other => {
                let rendered = format!("{other:?}");
                let shape: String = rendered
                    .chars()
                    .take_while(|c| c.is_alphanumeric())
                    .collect();
                self.unknown_shapes.insert(shape);
                return;
            }
        };
        *self.outside.entry(reads).or_default() += 1;
    }

    fn inline(&self, helper: &str, args: &[Expr], depth: usize) -> Option<Expr> {
        if depth >= MAX_INLINE_DEPTH {
            return None;
        }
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

    /// The cases in which the boolean `expr` has the value `truth`.
    fn established(&self, expr: &Expr, truth: bool, depth: usize) -> Vec<Case> {
        match expr {
            // A literal has its own value and never the other one.
            Expr::Bool(literal) => {
                if *literal == truth {
                    nothing_known()
                } else {
                    Vec::new()
                }
            }
            Expr::Eq(left, right) | Expr::Neq(left, right) => {
                let equality = matches!(expr, Expr::Eq(..));
                // `b == true` is `b`, `b == false` is `!b`; `!=` the reverse.
                match (&**left, &**right) {
                    (other, Expr::Bool(literal)) | (Expr::Bool(literal), other) => {
                        let value = if equality {
                            *literal == truth
                        } else {
                            *literal != truth
                        };
                        return self.established(other, value, depth);
                    }
                    _ => {}
                }
                let compared = self
                    .option_field(left)
                    .map(|field| (field, &**right))
                    .or_else(|| self.option_field(right).map(|field| (field, &**left)));
                // Whether the comparison holds as an equality.
                let equal = equality == truth;
                let Some((field, other)) = compared else {
                    return Self::compared_with_a_constant(left, right, equal);
                };
                match other {
                    Expr::None if equal => vec![Case::absent(field)],
                    Expr::None => vec![Case::present(field)],
                    Expr::Some(_) if equal => vec![Case::present(field)],
                    // Not that value: absent, or another value.
                    _ => nothing_known(),
                }
            }
            Expr::Not(inner) => self.established(inner, !truth, depth),
            Expr::And(terms) | Expr::Or(terms) => {
                let parts = terms
                    .iter()
                    .map(|term| self.established(term, truth, depth));
                if matches!(expr, Expr::And(..)) == truth {
                    // A true `&&` and a false `||` fix every term.
                    parts.fold(nothing_known(), |all, next| both(&all, &next))
                } else {
                    // The other two readings fix one term, which one is not
                    // known: one case for each.
                    parts.fold(Vec::new(), either)
                }
            }
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => either(
                both(
                    &self.established(condition, true, depth),
                    &self.established(then_expr, truth, depth),
                ),
                both(
                    &self.established(condition, false, depth),
                    &self.established(else_expr, truth, depth),
                ),
            ),
            Expr::Call { helper, args } => self
                .inline(helper, args, depth)
                .map_or_else(nothing_known, |body| {
                    self.established(&body, truth, depth + 1)
                }),
            _ => nothing_known(),
        }
    }

    /// What a comparison of a state field or the phase with a constant
    /// says, where `equal` tells whether the two are equal.
    fn compared_with_a_constant(left: &Expr, right: &Expr, equal: bool) -> Vec<Case> {
        let subject = |expr: &Expr| match expr {
            Expr::CurrentPhase => Some(PHASE.to_owned()),
            Expr::Field(field) => Some(field.as_str().to_owned()),
            _ => None,
        };
        let compared = subject(left)
            .zip(Constant::of(right))
            .or_else(|| subject(right).zip(Constant::of(left)));
        match compared {
            Some((subject, constant)) => vec![Case::compared(&subject, constant, equal)],
            None => nothing_known(),
        }
    }

    /// How the option value `expr` stands in `case`: present, absent, or
    /// (`None`) not known.
    fn standing(&self, expr: &Expr, case: &Case, depth: usize) -> Option<bool> {
        match expr {
            Expr::Some(_) => Some(true),
            Expr::None => Some(false),
            Expr::Field(field) => {
                if case.present.contains(field.as_str()) {
                    Some(true)
                } else if case.absent.contains(field.as_str()) {
                    Some(false)
                } else {
                    None
                }
            }
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => {
                let here = std::slice::from_ref(case);
                let then_cases = both(here, &self.established(condition, true, depth));
                let else_cases = both(here, &self.established(condition, false, depth));
                let mut standings = then_cases
                    .iter()
                    .map(|sub| self.standing(then_expr, sub, depth))
                    .chain(
                        else_cases
                            .iter()
                            .map(|sub| self.standing(else_expr, sub, depth)),
                    );
                let first = standings.next()?;
                standings.all(|next| next == first).then_some(first)?
            }
            Expr::Call { helper, args } => self
                .inline(helper, args, depth)
                .and_then(|body| self.standing(&body, case, depth + 1)),
            _ => None,
        }
    }

    /// Records every read `expr` evaluates, each with what is known where it
    /// is evaluated.
    fn scan(&mut self, expr: &Expr, known: &Known, section: Section, depth: usize) {
        if let Some(subject) = Self::value_subject(expr)
            && !self.judge(subject, known, section, depth)
        {
            self.note_outside(subject);
        }
        // What the subject of a value read evaluates on its way (a
        // condition, a helper's arguments, a lookup's key) is scanned below
        // as part of the expression.
        match expr {
            Expr::And(terms) | Expr::Or(terms) => {
                // A later term is evaluated only where every earlier one was
                // true (`&&`) or false (`||`).
                let earlier = matches!(expr, Expr::And(..));
                let mut running = known.clone();
                for term in terms {
                    self.scan(term, &running, section, depth);
                    running = running.with(&self.established(term, earlier, depth));
                }
            }
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => {
                self.scan(condition, known, section, depth);
                let then_known = known.with(&self.established(condition, true, depth));
                self.scan(then_expr, &then_known, section, depth);
                let else_known = known.with(&self.established(condition, false, depth));
                self.scan(else_expr, &else_known, section, depth);
            }
            Expr::Call { helper, args } => {
                for arg in args {
                    self.scan(arg, known, section, depth);
                }
                match self.inline(helper, args, depth) {
                    Some(body) => self.scan(&body, known, section, depth + 1),
                    // A helper the schema does not define is a native one:
                    // typed Rust that takes its arguments as values, with no
                    // lenient read in it. A defined helper must be readable.
                    None => {
                        if self.helpers.iter().any(|schema| schema.name == *helper) {
                            self.opaque_calls.insert(helper.clone());
                        }
                    }
                }
            }
            Expr::Quantified { over, body, .. } => {
                self.scan(over, known, section, depth);
                self.scan(body, &known.for_a_body(), section, depth);
            }
            other => {
                for child in children(other) {
                    self.scan(child, known, section, depth);
                }
            }
        }
    }

    /// Applies `updates` in order to what is `known`.
    fn apply(&mut self, updates: &[Update], known: &mut Known) {
        for update in updates {
            match update {
                Update::Assign { field, expr } => {
                    self.scan(expr, known, Section::Update, 0);
                    let name = field.as_str();
                    if !self.options.contains(name) {
                        // What the field was known to equal is gone.
                        known.forget(name);
                        continue;
                    }
                    let mut left_absent = false;
                    let mut cases = BTreeSet::new();
                    for case in &known.cases {
                        let mut next = case.clone();
                        next.forget(name);
                        match self.standing(expr, case, 0) {
                            Some(true) => {
                                next.present.insert(name.to_owned());
                            }
                            Some(false) => {
                                next.absent.insert(name.to_owned());
                                left_absent = true;
                            }
                            None => {}
                        }
                        cases.insert(next);
                    }
                    known.cases = cases.into_iter().collect();
                    if left_absent {
                        known.cleared.insert(name.to_owned());
                    } else {
                        known.cleared.remove(name);
                    }
                }
                Update::Increment { .. }
                | Update::Decrement { .. }
                | Update::SeqPopFront { .. } => {}
                Update::MapInsert { key, value, .. } => {
                    self.scan(key, known, Section::Update, 0);
                    self.scan(value, known, Section::Update, 0);
                }
                Update::MapIncrement { key: expr, .. }
                | Update::MapDecrement { key: expr, .. }
                | Update::MapRemove { key: expr, .. }
                | Update::SetInsert { value: expr, .. }
                | Update::SetRemove { value: expr, .. }
                | Update::SeqAppend { value: expr, .. }
                | Update::SeqRemoveValue { value: expr, .. }
                | Update::SeqPrepend { values: expr, .. }
                | Update::SeqRemoveAll { values: expr, .. } => {
                    self.scan(expr, known, Section::Update, 0);
                }
                Update::Conditional {
                    condition,
                    then_updates,
                    else_updates,
                } => {
                    self.scan(condition, known, Section::Update, 0);
                    let mut then_known = known.with(&self.established(condition, true, 0));
                    self.apply(then_updates, &mut then_known);
                    let mut else_known = known.with(&self.established(condition, false, 0));
                    self.apply(else_updates, &mut else_known);
                    known.cases = either(then_known.cases, else_known.cases);
                    known.cleared = then_known
                        .cleared
                        .union(&else_known.cleared)
                        .cloned()
                        .collect();
                }
                Update::ForEach { over, updates, .. } => {
                    self.scan(over, known, Section::Update, 0);
                    let mut body = known.for_a_body();
                    self.apply(updates, &mut body);
                    // The body may run any number of times, zero included:
                    // what it writes is unknown after it.
                    let mut written = BTreeSet::new();
                    written_fields(updates, &mut written);
                    for name in &written {
                        known.forget(name);
                    }
                    known.cleared.extend(body.cleared);
                }
            }
            // An update of another kind says nothing the walk can use: the
            // field it names is unknown after it.
            if let Some(field) = written_in_place(update) {
                known.forget(field.as_str());
                known.cleared.remove(field.as_str());
            }
        }
    }

    fn walk(&mut self, transition: &TransitionSchema) {
        self.walk_assuming(transition, &[]);
    }

    /// Walks `transition` from a state in which every one of `invariants`
    /// holds.
    fn walk_assuming(&mut self, transition: &TransitionSchema, invariants: &[&Expr]) {
        let mut known = Known::at_entry(&transition.from);
        for invariant in invariants {
            known = known.with(&self.established(invariant, true, 0));
        }
        for guard in &transition.guards {
            self.scan(&guard.expr, &known, Section::Guard, 0);
            known = known.with(&self.established(&guard.expr, true, 0));
        }
        // The guards are evaluated in the phase the transition leaves. What
        // an update or an effect payload reads as the phase is not assumed,
        // and what an update's own test says of it does not reach the
        // effects.
        known.forget(PHASE);
        self.apply(&transition.updates, &mut known);
        known.forget(PHASE);
        for emit in &transition.emit {
            for payload in emit.fields.values() {
                self.scan(payload, &known, Section::Effect, 0);
            }
        }
    }
}

/// The state field an update writes in place, when it is no assignment.
fn written_in_place(update: &Update) -> Option<&FieldId> {
    match update {
        Update::Increment { field, .. }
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
        | Update::SeqRemoveAll { field, .. } => Some(field),
        Update::Assign { .. } | Update::Conditional { .. } | Update::ForEach { .. } => None,
    }
}

/// The state fields `updates` write, on any path.
fn written_fields(updates: &[Update], out: &mut BTreeSet<String>) {
    for update in updates {
        let written = match update {
            Update::Assign { field, .. } => Some(field),
            Update::Conditional {
                then_updates,
                else_updates,
                ..
            } => {
                written_fields(then_updates, out);
                written_fields(else_updates, out);
                None
            }
            Update::ForEach { updates, .. } => {
                written_fields(updates, out);
                None
            }
            in_place => written_in_place(in_place),
        };
        if let Some(field) = written {
            out.insert(field.as_str().to_owned());
        }
    }
}

/// The direct subexpressions of `expr`.
fn children(expr: &Expr) -> Vec<&Expr> {
    match expr {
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
        | Expr::None => Vec::new(),
        Expr::FieldAccess { base: inner, .. }
        | Expr::EnumVariantIs { value: inner, .. }
        | Expr::EnumStringSetPayload { value: inner, .. }
        | Expr::Not(inner)
        | Expr::Some(inner)
        | Expr::SeqElements(inner)
        | Expr::Len(inner)
        | Expr::Head(inner)
        | Expr::MapKeys(inner) => vec![inner],
        Expr::Eq(a, b)
        | Expr::Neq(a, b)
        | Expr::Add(a, b)
        | Expr::Sub(a, b)
        | Expr::Gt(a, b)
        | Expr::Gte(a, b)
        | Expr::Lt(a, b)
        | Expr::Lte(a, b)
        | Expr::Contains {
            collection: a,
            value: b,
        }
        | Expr::Count {
            collection: a,
            value: b,
        }
        | Expr::MapContainsKey { map: a, key: b }
        | Expr::MapGet { map: a, key: b }
        | Expr::MapValue { map: a, key: b }
        | Expr::SeqStartsWith { seq: a, prefix: b } => vec![a, b],
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => vec![condition, then_expr, else_expr],
        Expr::And(items)
        | Expr::Or(items)
        | Expr::SeqLiteral(items)
        | Expr::Call { args: items, .. } => items.iter().collect(),
        Expr::MapLiteral(entries) => entries
            .iter()
            .flat_map(|(key, value)| [key, value])
            .collect(),
        Expr::Quantified { over, body, .. } => vec![over, body],
    }
}

// The two functions below are copied from `transition_arm_exclusivity.rs`,
// unchanged: helper inlining needs the same capture-avoiding substitution.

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

/// `expr` with each named parameter replaced by its argument, never inside
/// a quantifier that rebinds the name.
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

/// One option a transition reads without proving it present.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OpenRead {
    machine: String,
    transition: String,
    field: String,
}

impl std::fmt::Display for OpenRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {}", self.machine, self.transition, self.field)
    }
}

/// The value reads the walk meets in the canonical machines.
#[derive(Debug, Default)]
struct Census {
    /// The reads of a state option's value, in any section: one for each
    /// option a read can be of, and a helper's read once at each call.
    reads: usize,
    proved: usize,
    /// How many of them stand inside a loop or quantifier body.
    in_a_body: usize,
    /// Transition and option of every read the transition does not prove,
    /// with the number of such reads.
    open: BTreeMap<OpenRead, usize>,
    /// Those among them whose option an update of the transition cleared.
    cleared: BTreeSet<OpenRead>,
    /// Helper calls the walk could not read, as `machine transition helper`.
    opaque: BTreeSet<String>,
    /// The value reads of what can be no state option, by what they read.
    outside: BTreeMap<&'static str, usize>,
    /// Value reads of a shape the walk does not know, as
    /// `machine transition shape`.
    unknown_shapes: BTreeSet<String>,
}

fn census(machines: &[MachineSchema]) -> Census {
    let mut census = Census::default();
    for machine in machines {
        let mut walker = Walker::new(machine);
        for transition in &machine.transitions {
            walker.walk(transition);
            for read in std::mem::take(&mut walker.reads) {
                census.reads += 1;
                if read.verdict == Verdict::Proved {
                    census.proved += 1;
                    continue;
                }
                let open = OpenRead {
                    machine: machine.machine.as_str().to_owned(),
                    transition: transition.name.as_str().to_owned(),
                    field: read.field,
                };
                if read.verdict == Verdict::Cleared {
                    census.cleared.insert(open.clone());
                }
                *census.open.entry(open).or_default() += 1;
            }
            for helper in std::mem::take(&mut walker.opaque_calls) {
                census
                    .opaque
                    .insert(format!("{} {} {helper}", machine.machine, transition.name));
            }
            for shape in std::mem::take(&mut walker.unknown_shapes) {
                census
                    .unknown_shapes
                    .insert(format!("{} {} {shape}", machine.machine, transition.name));
            }
        }
        census.in_a_body += walker.reads_in_a_body;
        for (reads, count) in walker.outside {
            *census.outside.entry(reads).or_default() += count;
        }
    }
    census
}

/// One open read the baseline lists.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    read: OpenRead,
    reason: String,
    /// On an `unproven` line, how many reads of the option nothing supports.
    unsupported: usize,
}

/// The baseline entries. One line names a machine, a transition, the options
/// the transition reads without proof (joined by `,`) and the reason they
/// share. On an `unproven` line an option read more than once without
/// support carries the number of such reads, as `option*2`. A line that
/// starts with `#` is a comment.
fn parse_baseline(baseline: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut listed = BTreeSet::new();
    for line in baseline
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [machine, transition, options, reason] = fields[..] else {
            panic!("baseline line must have 4 fields: {line}");
        };
        for option in options.split(',') {
            let (field, unsupported) = match option.split_once('*') {
                Some((field, count)) => {
                    let count: usize = count
                        .parse()
                        .unwrap_or_else(|_| panic!("baseline count is no number: {line}"));
                    assert!(
                        reason == UNPROVEN && count > 1,
                        "a count stands on an `unproven` line and is more than one: {line}"
                    );
                    (field, count)
                }
                None => (option, 1),
            };
            let read = OpenRead {
                machine: machine.to_owned(),
                transition: transition.to_owned(),
                field: field.to_owned(),
            };
            assert!(
                listed.insert(read.clone()),
                "baseline lists a read twice: {read}"
            );
            entries.push(Entry {
                read,
                reason: reason.to_owned(),
                unsupported,
            });
        }
    }
    entries
}

/// Whether the walk proves every read of `field` in `transition` when it
/// starts from a state in which `invariants` hold.
fn proved_assuming(
    machine: &MachineSchema,
    transition: &TransitionSchema,
    field: &str,
    invariants: &[&Expr],
) -> bool {
    let mut walker = Walker::new(machine);
    walker.walk_assuming(transition, invariants);
    walker
        .reads
        .iter()
        .filter(|read| read.field == field)
        .all(|read| read.verdict == Verdict::Proved)
}

/// `reason` names invariants the machine declares, each once. From a state
/// in which all of them hold the walk proves every read of the option in the
/// transition, and without any one of them it does not.
fn invariants_prove(
    machine: &MachineSchema,
    transition: &TransitionSchema,
    field: &str,
    reason: &str,
) -> bool {
    let Some(names) = reason.strip_prefix(INVARIANT_PREFIX) else {
        return false;
    };
    let names: Vec<&str> = names.split('+').collect();
    let distinct: BTreeSet<&str> = names.iter().copied().collect();
    if names.len() != distinct.len() {
        return false;
    }
    let mut named = Vec::new();
    for name in names {
        let Some(invariant) = machine
            .invariants
            .iter()
            .find(|invariant| invariant.name == name)
        else {
            return false;
        };
        named.push(&invariant.expr);
    }
    proved_assuming(machine, transition, field, &named)
        && (0..named.len()).all(|left_out| {
            let others: Vec<&Expr> = named
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != left_out)
                .map(|(_, invariant)| *invariant)
                .collect();
            !proved_assuming(machine, transition, field, &others)
        })
}

/// The reason the walk itself finds for an open read: the first invariant
/// the machine declares under which it proves the read, or `unproven` when
/// no declared invariant does so alone.
fn found_reason(machines: &[MachineSchema], read: &OpenRead) -> String {
    machines
        .iter()
        .find(|machine| machine.machine.as_str() == read.machine)
        .and_then(|machine| {
            let transition = machine
                .transitions
                .iter()
                .find(|transition| transition.name.as_str() == read.transition)?;
            machine.invariants.iter().find(|invariant| {
                proved_assuming(machine, transition, &read.field, &[&invariant.expr])
            })
        })
        .map_or_else(
            || UNPROVEN.to_owned(),
            |invariant| format!("{INVARIANT_PREFIX}{}", invariant.name),
        )
}

/// What the contract refuses.
#[derive(Debug, Default, PartialEq, Eq)]
struct Drift {
    /// Reads the transition does not prove and the baseline does not list.
    new: Vec<String>,
    /// Baseline lines whose read is proved now, or whose transition or
    /// option is gone.
    stale: Vec<String>,
    /// Baseline reasons that are neither `unproven` nor declared invariants
    /// of the machine under which the walk proves the read, each of them
    /// needed.
    unjustified: Vec<String>,
    /// `unproven` entries whose number of unsupported reads is not the one
    /// the baseline pins.
    miscounted: Vec<String>,
    /// Reads of an option an update of the same transition cleared. No
    /// baseline line accepts one.
    cleared: Vec<String>,
    /// Helper calls the walk could not read.
    opaque: Vec<String>,
    /// Value reads of a shape the walk does not know.
    unknown_shapes: Vec<String>,
}

fn definedness_drift(machines: &[MachineSchema], baseline: &str) -> Drift {
    let census = census(machines);
    let entries = parse_baseline(baseline);
    let listed: BTreeSet<&OpenRead> = entries.iter().map(|entry| &entry.read).collect();
    let mut drift = Drift {
        new: census
            .open
            .keys()
            .filter(|read| !listed.contains(read) && !census.cleared.contains(read))
            .map(ToString::to_string)
            .collect(),
        cleared: census.cleared.iter().map(ToString::to_string).collect(),
        opaque: census.opaque.iter().cloned().collect(),
        unknown_shapes: census.unknown_shapes.iter().cloned().collect(),
        ..Drift::default()
    };
    for Entry {
        read,
        reason,
        unsupported,
    } in &entries
    {
        let Some(found) = census.open.get(read) else {
            drift.stale.push(read.to_string());
            continue;
        };
        let justified = if reason == UNPROVEN {
            if found != unsupported {
                drift.miscounted.push(format!(
                    "{read}: the baseline pins {unsupported}, the walk finds {found}"
                ));
            }
            found_reason(machines, read) == UNPROVEN
        } else {
            machines
                .iter()
                .find(|machine| machine.machine.as_str() == read.machine)
                .is_some_and(|machine| {
                    machine
                        .transitions
                        .iter()
                        .find(|transition| transition.name.as_str() == read.transition)
                        .is_some_and(|transition| {
                            invariants_prove(machine, transition, &read.field, reason)
                        })
                })
        };
        if !justified {
            drift.unjustified.push(format!("{read} {reason}"));
        }
    }
    drift
}

#[test]
fn state_option_reads_are_proved_or_baselined() {
    let machines = canonical_machine_schemas();
    let census = census(&machines);
    assert!(
        census.proved > census.open.len() && !census.open.is_empty(),
        "positive control: of {} reads the walk proves {} and leaves some open",
        census.reads,
        census.proved
    );
    assert_eq!(definedness_drift(&machines, BASELINE), Drift::default());
}

/// Prints the current open reads in baseline form (with the reason the walk
/// finds where the baseline has none), for a reviewed baseline update.
#[test]
#[ignore = "prints the baseline for a reviewed update"]
fn print_definedness_baseline() {
    let machines = canonical_machine_schemas();
    let total = census(&machines);
    let reasons: BTreeMap<OpenRead, String> = parse_baseline(BASELINE)
        .into_iter()
        .map(|entry| (entry.read, entry.reason))
        .collect();
    // Under `--nocapture` libtest has already printed `test <name> ... `
    // without a newline: start the entries on a line of their own.
    println!();
    eprintln!(
        "# {} reads of a state option's value, {} proved, {} open (transition, option) entries, {} cleared, {} unreadable helper calls, {} reads inside a loop or quantifier body",
        total.reads,
        total.proved,
        total.open.len(),
        total.cleared.len(),
        total.opaque.len(),
        total.in_a_body
    );
    for machine in &machines {
        let count = census(std::slice::from_ref(machine));
        if count.reads > 0 {
            eprintln!(
                "# {}: {} reads, {} proved, {} open entries",
                machine.machine,
                count.reads,
                count.proved,
                count.open.len()
            );
        }
    }
    for read in &total.cleared {
        eprintln!("# cleared: {read}");
    }
    for call in &total.opaque {
        eprintln!("# unreadable: {call}");
    }
    for shape in &total.unknown_shapes {
        eprintln!("# unknown shape: {shape}");
    }
    for (reads, count) in &total.outside {
        eprintln!("# outside the contract: {count} value reads of {reads}");
    }
    // One line for each transition and reason, its options in name order. A
    // read the baseline does not list gets the reason the walk finds, and an
    // `unproven` option read more than once without support its count.
    let mut lines: BTreeMap<(&str, &str, String), Vec<String>> = BTreeMap::new();
    let mut unsupported = 0;
    for (read, count) in &total.open {
        let reason = reasons
            .get(read)
            .cloned()
            .unwrap_or_else(|| found_reason(&machines, read));
        let option = if reason == UNPROVEN {
            unsupported += count;
            if *count > 1 {
                format!("{}*{count}", read.field)
            } else {
                read.field.clone()
            }
        } else {
            read.field.clone()
        };
        lines
            .entry((&read.machine, &read.transition, reason))
            .or_default()
            .push(option);
    }
    eprintln!("# reads nothing declared supports: {unsupported}");
    for ((machine, transition, reason), options) in lines {
        println!("{machine} {transition} {} {reason}", options.join(","));
    }
}

// ---------------------------------------------------------------------------
// Rows. Each builds one transition over two real options of MeerkatMachine
// and reads its verdicts, or changes one real arm and reads the contract.
// ---------------------------------------------------------------------------

const MEERKAT: &str = "MeerkatMachine";
/// The arm the synthetic rows are built in: its effect reads `REQUEST`,
/// `TARGET` and `TURNS`.
const HOST_ARM: &str = "AdmitPendingFiniteSwitchTurnIdle";
const REQUEST: &str = "model_routing_turn_request_id";
const TARGET: &str = "model_routing_turn_target_model";
const TURNS: &str = "model_routing_turn_remaining_turns";
const PENDING: &str = "model_routing_pending_switch_request_id";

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

fn field(name: &str) -> Expr {
    Expr::Field(FieldId::parse(name).expect("field id"))
}

/// `subject.get("value")`.
fn value(subject: Expr) -> Expr {
    Expr::MapGet {
        map: Box::new(subject),
        key: Box::new(Expr::String(OPTION_PAYLOAD_KEY.into())),
    }
}

fn value_of(name: &str) -> Expr {
    value(field(name))
}

fn is_present(name: &str) -> Expr {
    Expr::Neq(Box::new(field(name)), Box::new(Expr::None))
}

fn is_absent(name: &str) -> Expr {
    Expr::Eq(Box::new(field(name)), Box::new(Expr::None))
}

fn text(value: &str) -> Expr {
    Expr::String(value.into())
}

fn some(value: Expr) -> Expr {
    Expr::Some(Box::new(value))
}

fn equals(a: Expr, b: Expr) -> Expr {
    Expr::Eq(Box::new(a), Box::new(b))
}

fn guard(expr: Expr) -> Guard {
    Guard {
        name: String::new(),
        expr,
    }
}

fn assign(name: &str, expr: Expr) -> Update {
    Update::Assign {
        field: FieldId::parse(name).expect("field id"),
        expr,
    }
}

fn when(condition: Expr, then_updates: Vec<Update>, else_updates: Vec<Update>) -> Update {
    Update::Conditional {
        condition,
        then_updates,
        else_updates,
    }
}

/// The weakest verdict among the reads of each option in each section of a
/// transition with the host arm's trigger and effect and the given guards
/// and updates.
fn verdicts(guards: Vec<Expr>, updates: Vec<Update>) -> BTreeMap<(Section, &'static str), Verdict> {
    verdicts_with_helpers(guards, updates, Vec::new()).0
}

fn verdicts_with_helpers(
    guards: Vec<Expr>,
    updates: Vec<Update>,
    helpers: Vec<HelperSchema>,
) -> (BTreeMap<(Section, &'static str), Verdict>, BTreeSet<String>) {
    let mut machines = canonical_machine_schemas();
    let meerkat = machine(&mut machines, MEERKAT);
    meerkat.helpers.extend(helpers);
    let mut transition = arm(meerkat, HOST_ARM).clone();
    transition.guards = guards.into_iter().map(guard).collect();
    transition.updates = updates;
    let mut walker = Walker::new(meerkat);
    walker.walk(&transition);
    let mut weakest = BTreeMap::new();
    for read in &walker.reads {
        let name = [REQUEST, TARGET, TURNS, PENDING]
            .into_iter()
            .find(|name| *name == read.field)
            .unwrap_or_else(|| panic!("a row reads only its four options: {}", read.field));
        let verdict = weakest.entry((read.section, name)).or_insert(read.verdict);
        *verdict = (*verdict).max(read.verdict);
    }
    (weakest, walker.opaque_calls)
}

/// The host arm's effect reads three options. With no guard and no update
/// nothing proves them; the rows below start from here.
#[test]
fn a_read_nothing_supports_is_open() {
    let verdicts = verdicts(Vec::new(), Vec::new());
    assert_eq!(
        verdicts,
        BTreeMap::from([
            ((Section::Effect, REQUEST), Verdict::Unproved),
            ((Section::Effect, TARGET), Verdict::Unproved),
            ((Section::Effect, TURNS), Verdict::Unproved),
        ])
    );
}

#[test]
fn guards_are_one_conjunction_in_declaration_order() {
    // The second guard reads what the first established; the first guard's
    // own read comes before anything is known.
    let verdicts = verdicts(
        vec![
            equals(value_of(PENDING), text("x")),
            is_present(PENDING),
            equals(value_of(PENDING), text("x")),
            Expr::And(vec![
                is_present(REQUEST),
                equals(value_of(REQUEST), text("x")),
            ]),
            Expr::And(vec![
                equals(value_of(TARGET), text("x")),
                is_present(TARGET),
            ]),
        ],
        Vec::new(),
    );
    assert_eq!(verdicts[&(Section::Guard, PENDING)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Guard, REQUEST)], Verdict::Proved);
    // A conjunct does not prove a read that stands before it, though the
    // guard as a whole proves the effect's read.
    assert_eq!(verdicts[&(Section::Guard, TARGET)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Effect, TARGET)], Verdict::Proved);
    assert_eq!(verdicts[&(Section::Effect, REQUEST)], Verdict::Proved);
}

#[test]
fn a_comparison_of_the_read_value_proves_nothing() {
    let verdicts = verdicts(
        vec![
            equals(value_of(REQUEST), text("x")),
            Expr::Gt(Box::new(value_of(TURNS)), Box::new(Expr::U64(1))),
        ],
        Vec::new(),
    );
    assert_eq!(verdicts[&(Section::Effect, REQUEST)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Effect, TURNS)], Verdict::Unproved);
}

#[test]
fn equality_with_some_proves_and_a_disjunction_keeps_only_what_every_side_gives() {
    let verdicts = verdicts(
        vec![
            equals(field(REQUEST), some(text("x"))),
            Expr::Or(vec![is_present(TARGET), is_present(TURNS)]),
        ],
        Vec::new(),
    );
    assert_eq!(verdicts[&(Section::Effect, REQUEST)], Verdict::Proved);
    assert_eq!(verdicts[&(Section::Effect, TARGET)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Effect, TURNS)], Verdict::Unproved);

    let both = verdicts_of_guard(Expr::Or(vec![
        Expr::And(vec![is_present(TARGET), is_present(TURNS)]),
        is_present(TARGET),
    ]));
    assert_eq!(both[&(Section::Effect, TARGET)], Verdict::Proved);
    assert_eq!(both[&(Section::Effect, TURNS)], Verdict::Unproved);
}

fn verdicts_of_guard(expr: Expr) -> BTreeMap<(Section, &'static str), Verdict> {
    verdicts(vec![expr], Vec::new())
}

#[test]
fn negation_exchanges_the_two_readings() {
    let negated_absent = verdicts_of_guard(Expr::Not(Box::new(Expr::Or(vec![
        is_absent(REQUEST),
        is_absent(TARGET),
    ]))));
    assert_eq!(negated_absent[&(Section::Effect, REQUEST)], Verdict::Proved);
    assert_eq!(negated_absent[&(Section::Effect, TARGET)], Verdict::Proved);

    let negated_present = verdicts_of_guard(Expr::Not(Box::new(is_present(REQUEST))));
    assert_eq!(
        negated_present[&(Section::Effect, REQUEST)],
        Verdict::Unproved
    );

    // `!(a && b)` says one of them fails, not which.
    let negated_both = verdicts_of_guard(Expr::Not(Box::new(Expr::And(vec![
        is_absent(REQUEST),
        is_absent(TARGET),
    ]))));
    assert_eq!(negated_both[&(Section::Effect, REQUEST)], Verdict::Unproved);
    assert_eq!(negated_both[&(Section::Effect, TARGET)], Verdict::Unproved);
}

/// `||` leaves one case for each side, and a later test removes the cases
/// it contradicts: with "both present or both absent" and then "the first
/// is present", the second is present too.
#[test]
fn a_later_test_removes_the_cases_it_contradicts() {
    let together = || {
        Expr::Or(vec![
            Expr::And(vec![is_present(REQUEST), is_present(TARGET)]),
            Expr::And(vec![is_absent(REQUEST), is_absent(TARGET)]),
        ])
    };
    let alone = verdicts_of_guard(together());
    assert_eq!(alone[&(Section::Effect, REQUEST)], Verdict::Unproved);
    assert_eq!(alone[&(Section::Effect, TARGET)], Verdict::Unproved);

    let then_one_present = verdicts(vec![together(), is_present(REQUEST)], Vec::new());
    assert_eq!(
        then_one_present[&(Section::Effect, REQUEST)],
        Verdict::Proved
    );
    assert_eq!(
        then_one_present[&(Section::Effect, TARGET)],
        Verdict::Proved
    );

    // Inside one guard too: behind `request == None ||` only the case with
    // both present is left.
    let behind_the_test = verdicts(
        vec![
            together(),
            Expr::Or(vec![
                is_absent(REQUEST),
                equals(value_of(TARGET), text("x")),
            ]),
        ],
        Vec::new(),
    );
    assert_eq!(behind_the_test[&(Section::Guard, TARGET)], Verdict::Proved);

    // The other way round nothing follows: "the first is absent" leaves the
    // case with both absent.
    let then_one_absent = verdicts(vec![together(), is_absent(REQUEST)], Vec::new());
    assert_eq!(
        then_one_absent[&(Section::Effect, TARGET)],
        Verdict::Unproved
    );
}

#[test]
fn one_expression_evaluates_in_order_and_stops_early() {
    let behind_the_test = verdicts_of_guard(Expr::Or(vec![
        is_absent(PENDING),
        equals(value_of(PENDING), text("x")),
    ]));
    assert_eq!(behind_the_test[&(Section::Guard, PENDING)], Verdict::Proved);

    let before_the_test = verdicts_of_guard(Expr::Or(vec![
        equals(value_of(PENDING), text("x")),
        is_absent(PENDING),
    ]));
    assert_eq!(
        before_the_test[&(Section::Guard, PENDING)],
        Verdict::Unproved
    );

    let in_a_conditional = verdicts_of_guard(Expr::IfElse {
        condition: Box::new(is_present(PENDING)),
        then_expr: Box::new(equals(value_of(PENDING), text("x"))),
        else_expr: Box::new(Expr::Bool(true)),
    });
    assert_eq!(
        in_a_conditional[&(Section::Guard, PENDING)],
        Verdict::Proved
    );

    let in_the_other_branch = verdicts_of_guard(Expr::IfElse {
        condition: Box::new(is_present(PENDING)),
        then_expr: Box::new(Expr::Bool(true)),
        else_expr: Box::new(equals(value_of(PENDING), text("x"))),
    });
    assert_eq!(
        in_the_other_branch[&(Section::Guard, PENDING)],
        Verdict::Unproved
    );
}

/// The two shapes the evaluation order decides. The effect reads the state
/// the updates leave: an option the arm's own update set is present there
/// whatever the guards say, and one it cleared is absent there whatever the
/// guards say.
#[test]
fn an_effect_reads_the_state_its_updates_leave() {
    let set_by_the_update = verdicts(Vec::new(), vec![assign(REQUEST, some(text("x")))]);
    assert_eq!(
        set_by_the_update[&(Section::Effect, REQUEST)],
        Verdict::Proved
    );

    let cleared_by_the_update =
        verdicts(vec![is_present(REQUEST)], vec![assign(REQUEST, Expr::None)]);
    assert_eq!(
        cleared_by_the_update[&(Section::Effect, REQUEST)],
        Verdict::Cleared
    );
}

#[test]
fn updates_apply_in_order() {
    let verdicts = verdicts(
        vec![is_present(PENDING)],
        vec![
            // Before its own assignment the option is unknown.
            assign(TARGET, some(value_of(REQUEST))),
            // A copy takes over what is known of its source.
            assign(REQUEST, field(PENDING)),
            assign(TURNS, some(Expr::U64(1))),
            // An assignment of anything else leaves the option unknown.
            assign(PENDING, Expr::Binding("unknown".into())),
            assign(TARGET, some(value_of(PENDING))),
        ],
    );
    assert_eq!(verdicts[&(Section::Update, REQUEST)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Update, PENDING)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Effect, REQUEST)], Verdict::Proved);
    assert_eq!(verdicts[&(Section::Effect, TARGET)], Verdict::Proved);
    assert_eq!(verdicts[&(Section::Effect, TURNS)], Verdict::Proved);
}

/// An update of another kind that names an option leaves it unknown,
/// whatever was known before it: neither present nor cleared.
#[test]
fn an_update_in_place_leaves_its_option_unknown() {
    let in_place = |update: Update, before: Vec<Update>| {
        let mut updates = before;
        updates.push(update);
        updates.push(assign(TARGET, some(value_of(PENDING))));
        verdicts(vec![is_present(PENDING)], updates)
    };
    let removed_in_place = in_place(
        Update::MapRemove {
            field: FieldId::parse(PENDING).expect("field id"),
            key: text(OPTION_PAYLOAD_KEY),
        },
        Vec::new(),
    );
    assert_eq!(
        removed_in_place[&(Section::Update, PENDING)],
        Verdict::Unproved
    );
    let cleared_then_inserted_in_place = in_place(
        Update::MapInsert {
            field: FieldId::parse(PENDING).expect("field id"),
            key: text(OPTION_PAYLOAD_KEY),
            value: text("x"),
        },
        vec![assign(PENDING, Expr::None)],
    );
    assert_eq!(
        cleared_then_inserted_in_place[&(Section::Update, PENDING)],
        Verdict::Unproved
    );
}

/// `self.supervisor_binding_kind == SupervisorBindingKind::<variant>`.
fn kind_is(variant: &str) -> Expr {
    equals(
        field("supervisor_binding_kind"),
        Expr::NamedVariant {
            enum_name: EnumTypeId::parse("SupervisorBindingKind").expect("enum"),
            variant: EnumVariantId::parse(variant).expect("variant"),
        },
    )
}

/// A comparison of a field with a constant proves no read. It removes the
/// cases that a later comparison of the same field contradicts, until the
/// field is written.
#[test]
fn a_comparison_with_a_constant_removes_the_cases_it_contradicts() {
    // The option is absent with one kind and present with the other.
    let by_kind = || {
        Expr::Or(vec![
            Expr::And(vec![kind_is("Unbound"), is_absent(REQUEST)]),
            Expr::And(vec![kind_is("Bound"), is_present(REQUEST)]),
        ])
    };
    let read_after = |test: Expr| {
        let read = equals(value_of(REQUEST), text("x"));
        verdicts(vec![by_kind(), test, read], Vec::new())[&(Section::Guard, REQUEST)]
    };
    assert_eq!(read_after(kind_is("Bound")), Verdict::Proved);
    assert_eq!(
        read_after(Expr::Not(Box::new(kind_is("Unbound")))),
        Verdict::Proved
    );
    assert_eq!(read_after(kind_is("Unbound")), Verdict::Unproved);
    assert_eq!(read_after(Expr::Bool(true)), Verdict::Unproved);
    // Of two constants of different kinds nothing is known.
    assert_eq!(
        read_after(equals(field("supervisor_binding_kind"), text("Bound"))),
        Verdict::Unproved
    );

    let read_where_bound = || {
        when(
            kind_is("Bound"),
            vec![assign(TARGET, some(value_of(REQUEST)))],
            Vec::new(),
        )
    };
    let kept = verdicts(vec![by_kind()], vec![read_where_bound()]);
    assert_eq!(kept[&(Section::Update, REQUEST)], Verdict::Proved);
    let written = verdicts(
        vec![by_kind()],
        vec![
            assign("supervisor_binding_kind", Expr::Binding("unknown".into())),
            read_where_bound(),
        ],
    );
    assert_eq!(written[&(Section::Update, REQUEST)], Verdict::Unproved);
}

/// `CurrentPhase == <phase>`.
fn phase_is(phase: &str) -> Expr {
    equals(
        Expr::CurrentPhase,
        Expr::Phase(PhaseId::parse(phase).expect("phase")),
    )
}

/// The guards are evaluated in a phase the transition leaves, so a test of
/// the phase there removes the cases of every other phase. An update and an
/// effect payload do not take the phase from the guards.
#[test]
fn the_guards_know_the_phase_the_transition_leaves() {
    // The host arm leaves `Idle`.
    let read_where_present_in = |phase: &str| {
        let present_in_the_phase = Expr::Or(vec![
            Expr::Not(Box::new(phase_is(phase))),
            is_present(REQUEST),
        ]);
        let read = equals(value_of(REQUEST), text("x"));
        verdicts(vec![present_in_the_phase, read], Vec::new())[&(Section::Guard, REQUEST)]
    };
    assert_eq!(read_where_present_in("Idle"), Verdict::Proved);
    assert_eq!(read_where_present_in("Running"), Verdict::Unproved);

    // An arm that leaves two phases, with the option present in one and
    // absent in the other.
    let mut machines = canonical_machine_schemas();
    let meerkat = machine(&mut machines, MEERKAT);
    let mut transition = arm(meerkat, HOST_ARM).clone();
    transition.from = ["Idle", "Running"]
        .map(|phase| PhaseId::parse(phase).expect("phase"))
        .to_vec();
    transition.guards = vec![
        guard(Expr::Or(vec![
            Expr::And(vec![phase_is("Idle"), is_present(REQUEST)]),
            Expr::And(vec![phase_is("Running"), is_absent(REQUEST)]),
        ])),
        guard(Expr::Or(vec![
            Expr::Not(Box::new(phase_is("Idle"))),
            equals(value_of(REQUEST), text("x")),
        ])),
    ];
    transition.updates = vec![when(
        phase_is("Idle"),
        vec![assign(TARGET, some(value_of(REQUEST)))],
        Vec::new(),
    )];
    transition.emit = Vec::new();
    let mut walker = Walker::new(meerkat);
    walker.walk(&transition);
    let weakest = |section: Section| {
        walker
            .reads
            .iter()
            .filter(|read| read.section == section && read.field == REQUEST)
            .map(|read| read.verdict)
            .max()
    };
    assert_eq!(weakest(Section::Guard), Some(Verdict::Proved));
    assert_eq!(weakest(Section::Update), Some(Verdict::Unproved));

    // What an update's own test says of the phase does not reach the
    // effects: they are rendered in the phase the transition enters.
    let mut transition = arm(meerkat, HOST_ARM).clone();
    transition.guards = Vec::new();
    transition.updates = vec![when(
        phase_is("Idle"),
        vec![assign(REQUEST, some(text("x")))],
        vec![assign(REQUEST, Expr::None)],
    )];
    transition.emit.truncate(1);
    let fields = &mut transition.emit[0].fields;
    let first = fields.keys().next().cloned().expect("a payload field");
    fields.retain(|name, _| *name == first);
    fields.insert(
        first,
        Expr::IfElse {
            condition: Box::new(phase_is("Idle")),
            then_expr: Box::new(value_of(REQUEST)),
            else_expr: Box::new(text("")),
        },
    );
    let mut walker = Walker::new(meerkat);
    walker.walk(&transition);
    let verdicts: Vec<Verdict> = walker.reads.iter().map(|read| read.verdict).collect();
    assert_eq!(verdicts, [Verdict::Cleared]);
}

/// Past `MAX_CASES` the walk keeps one case, which holds only what every
/// case holds: an option present in all of them or absent in all of them, a
/// subject that equals the same constant in all, a difference that all of
/// them state.
#[test]
fn past_the_case_bound_only_what_every_case_holds_is_kept() {
    let number = |value: usize| Constant {
        kind: "number".to_owned(),
        value: value.to_string(),
    };
    let cases: Vec<Case> = (0..=MAX_CASES)
        .map(|index| {
            let mut case = Case::present("in_all");
            case.present.insert(format!("in_one_{index}"));
            case.absent.insert("gone_in_all".to_owned());
            case.absent.insert(format!("gone_in_one_{index}"));
            case.equals.insert("same".to_owned(), number(7));
            case.equals.insert("varies".to_owned(), number(index));
            case.differs.insert(("never".to_owned(), number(7)));
            case.differs.insert(("sometimes".to_owned(), number(index)));
            case
        })
        .collect();
    let mut in_every_case = Case::present("in_all");
    in_every_case.absent.insert("gone_in_all".to_owned());
    in_every_case.equals.insert("same".to_owned(), number(7));
    in_every_case
        .differs
        .insert(("never".to_owned(), number(7)));
    assert_eq!(bounded(cases.clone()), [in_every_case]);
    // At the bound itself nothing is joined.
    let at_the_bound = cases[..MAX_CASES].to_vec();
    assert_eq!(bounded(at_the_bound.clone()), at_the_bound);

    // The same through one guard: seven tests of a counter, two ways each,
    // make 128 cases beside a present option and a binding kind.
    let one_or_two =
        |index: usize, value: u64| equals(field(&format!("row_counter_{index}")), Expr::U64(value));
    let mut terms = vec![is_present(REQUEST), kind_is("Bound")];
    terms.extend((0..7).map(|index| Expr::Or(vec![one_or_two(index, 1), one_or_two(index, 2)])));
    let verdicts = verdicts(
        vec![
            Expr::And(terms),
            // What every case held is still known: the option, and the kind
            // that selects the present side of this test.
            equals(value_of(REQUEST), text("x")),
            Expr::Or(vec![
                Expr::And(vec![kind_is("Unbound"), is_absent(PENDING)]),
                Expr::And(vec![kind_is("Bound"), is_present(PENDING)]),
            ]),
            equals(value_of(PENDING), text("x")),
            // What only some cases held is not: the first counter may be
            // either value, so neither side of this test is selected.
            Expr::Or(vec![
                Expr::And(vec![one_or_two(0, 2), is_absent(TARGET)]),
                Expr::And(vec![one_or_two(0, 1), is_present(TARGET)]),
            ]),
            equals(value_of(TARGET), text("x")),
        ],
        Vec::new(),
    );
    assert_eq!(verdicts[&(Section::Guard, REQUEST)], Verdict::Proved);
    assert_eq!(verdicts[&(Section::Guard, PENDING)], Verdict::Proved);
    assert_eq!(verdicts[&(Section::Guard, TARGET)], Verdict::Unproved);
}

#[test]
fn a_conditional_update_keeps_what_holds_on_both_sides() {
    // The shape of RunFailed: set where absent, known present otherwise.
    let set_where_absent = verdicts(
        Vec::new(),
        vec![when(
            is_absent(REQUEST),
            vec![assign(REQUEST, some(text("x")))],
            Vec::new(),
        )],
    );
    assert_eq!(
        set_where_absent[&(Section::Effect, REQUEST)],
        Verdict::Proved
    );

    let set_on_one_side = verdicts(
        Vec::new(),
        vec![when(
            is_absent(PENDING),
            vec![assign(REQUEST, some(text("x")))],
            Vec::new(),
        )],
    );
    assert_eq!(
        set_on_one_side[&(Section::Effect, REQUEST)],
        Verdict::Unproved
    );

    let cleared_on_one_side = verdicts(
        vec![is_present(REQUEST)],
        vec![when(
            is_absent(PENDING),
            vec![assign(REQUEST, Expr::None)],
            Vec::new(),
        )],
    );
    assert_eq!(
        cleared_on_one_side[&(Section::Effect, REQUEST)],
        Verdict::Cleared
    );

    // Inside a branch the condition counts.
    let read_in_the_branch = verdicts(
        Vec::new(),
        vec![when(
            is_present(PENDING),
            vec![assign(TARGET, some(value_of(PENDING)))],
            vec![assign(TARGET, some(value_of(PENDING)))],
        )],
    );
    assert_eq!(
        read_in_the_branch[&(Section::Update, PENDING)],
        Verdict::Unproved,
        "the else side reads it where the condition says it is absent"
    );
    let read_on_the_proving_side = verdicts(
        Vec::new(),
        vec![when(
            is_present(PENDING),
            vec![assign(TARGET, some(value_of(PENDING)))],
            Vec::new(),
        )],
    );
    assert_eq!(
        read_on_the_proving_side[&(Section::Update, PENDING)],
        Verdict::Proved
    );
}

#[test]
fn a_loop_body_proves_its_own_reads() {
    let each = |updates: Vec<Update>| Update::ForEach {
        binding: "item".into(),
        over: Expr::SeqLiteral(vec![text("a")]),
        updates,
    };
    let guarded_outside = verdicts(
        vec![is_present(PENDING)],
        vec![each(vec![assign(TARGET, some(value_of(PENDING)))])],
    );
    assert_eq!(
        guarded_outside[&(Section::Update, PENDING)],
        Verdict::Unproved
    );

    let guarded_inside = verdicts(
        Vec::new(),
        vec![each(vec![when(
            is_present(PENDING),
            vec![assign(TARGET, some(value_of(PENDING)))],
            Vec::new(),
        )])],
    );
    assert_eq!(guarded_inside[&(Section::Update, PENDING)], Verdict::Proved);

    // The body may not run: what it sets is unknown after it, and what was
    // known before it of an option the body assigns is unknown too.
    let set_in_the_body = verdicts(
        vec![is_present(TARGET)],
        vec![each(vec![
            assign(REQUEST, some(text("x"))),
            assign(TARGET, Expr::Binding("unknown".into())),
        ])],
    );
    assert_eq!(
        set_in_the_body[&(Section::Effect, REQUEST)],
        Verdict::Unproved
    );
    assert_eq!(
        set_in_the_body[&(Section::Effect, TARGET)],
        Verdict::Unproved
    );
}

#[test]
fn a_quantifier_body_proves_its_own_reads() {
    use meerkat_machine_schema::Quantifier;
    let any = |body: Expr| Expr::Quantified {
        quantifier: Quantifier::Any,
        binding: "item".into(),
        over: Box::new(Expr::SeqLiteral(vec![text("a")])),
        body: Box::new(body),
    };
    let verdicts = verdicts(
        vec![
            is_present(PENDING),
            any(equals(value_of(PENDING), Expr::Binding("item".into()))),
            any(Expr::And(vec![
                is_present(REQUEST),
                equals(value_of(REQUEST), Expr::Binding("item".into())),
            ])),
        ],
        Vec::new(),
    );
    assert_eq!(verdicts[&(Section::Guard, PENDING)], Verdict::Unproved);
    assert_eq!(verdicts[&(Section::Guard, REQUEST)], Verdict::Proved);
}

#[test]
fn a_helper_is_read_at_each_call_site() {
    use meerkat_machine_schema::{FieldDisclosure, FieldSchema, TypeRef};
    let parameter = |name: &str| FieldSchema {
        name: FieldId::parse(name).expect("parameter"),
        ty: TypeRef::Option(Box::new(TypeRef::String)),
        disclosure: FieldDisclosure::Visible,
    };
    let read_parameter = || Expr::MapGet {
        map: Box::new(Expr::Binding("option".into())),
        key: Box::new(Expr::String(OPTION_PAYLOAD_KEY.into())),
    };
    let helpers = || {
        vec![
            // Reads its parameter without a test of its own.
            HelperSchema {
                name: "row_payload".into(),
                params: vec![parameter("option")],
                returns: TypeRef::String,
                body: read_parameter(),
            },
            // Tests its parameter before it reads it.
            HelperSchema {
                name: "row_payload_or_empty".into(),
                params: vec![parameter("option")],
                returns: TypeRef::String,
                body: Expr::IfElse {
                    condition: Box::new(Expr::Neq(
                        Box::new(Expr::Binding("option".into())),
                        Box::new(Expr::None),
                    )),
                    then_expr: Box::new(read_parameter()),
                    else_expr: Box::new(text("")),
                },
            },
            // Never reads its parameter's value.
            HelperSchema {
                name: "row_ignores".into(),
                params: vec![FieldSchema {
                    name: FieldId::parse("ignored").expect("parameter"),
                    ty: TypeRef::String,
                    disclosure: FieldDisclosure::Visible,
                }],
                returns: TypeRef::Bool,
                body: Expr::Bool(true),
            },
        ]
    };
    let call = |helper: &str, arg: Expr| Expr::Call {
        helper: helper.into(),
        args: vec![arg],
    };

    // A read of a parameter is judged with the caller's knowledge.
    let (unguarded_caller, opaque) = verdicts_with_helpers(
        vec![equals(call("row_payload", field(PENDING)), text("x"))],
        Vec::new(),
        helpers(),
    );
    assert!(opaque.is_empty());
    assert_eq!(
        unguarded_caller[&(Section::Guard, PENDING)],
        Verdict::Unproved
    );
    let (guarded_caller, _) = verdicts_with_helpers(
        vec![
            is_present(PENDING),
            equals(call("row_payload", field(PENDING)), text("x")),
        ],
        Vec::new(),
        helpers(),
    );
    assert_eq!(guarded_caller[&(Section::Guard, PENDING)], Verdict::Proved);

    // A test inside the body proves the body's read.
    let (tested_in_the_body, _) = verdicts_with_helpers(
        vec![equals(
            call("row_payload_or_empty", field(PENDING)),
            text("x"),
        )],
        Vec::new(),
        helpers(),
    );
    assert_eq!(
        tested_in_the_body[&(Section::Guard, PENDING)],
        Verdict::Proved
    );

    // An argument is evaluated before the body, whatever the body does with
    // it.
    let (read_in_an_argument, _) = verdicts_with_helpers(
        vec![call("row_ignores", value_of(PENDING))],
        Vec::new(),
        helpers(),
    );
    assert_eq!(
        read_in_an_argument[&(Section::Guard, PENDING)],
        Verdict::Unproved
    );

    // A helper the schema does not define is native Rust: it takes values
    // and holds no lenient read, so only its arguments are judged.
    let (native, opaque) = verdicts_with_helpers(
        vec![
            is_present(PENDING),
            call("row_not_declared", value_of(PENDING)),
        ],
        Vec::new(),
        helpers(),
    );
    assert!(opaque.is_empty());
    assert_eq!(native[&(Section::Guard, PENDING)], Verdict::Proved);

    // A defined helper whose body cannot be read is reported, not passed
    // over: here a call with the wrong number of arguments.
    let (_, opaque) = verdicts_with_helpers(
        vec![Expr::Call {
            helper: "row_payload".into(),
            args: vec![field(PENDING), field(PENDING)],
        }],
        Vec::new(),
        helpers(),
    );
    assert_eq!(opaque, BTreeSet::from(["row_payload".to_owned()]));
}

/// The value of a conditional, or of the result of a helper the schema
/// defines, can be one state option or another. A read of it is a read of
/// each, with what the condition establishes on its side.
#[test]
fn a_read_through_a_conditional_or_a_helper_result_reads_each_option_it_can_be() {
    use meerkat_machine_schema::{FieldDisclosure, FieldSchema, TypeRef};
    let request_or_pending = || Expr::IfElse {
        condition: Box::new(is_present(REQUEST)),
        then_expr: Box::new(field(REQUEST)),
        else_expr: Box::new(field(PENDING)),
    };
    let unguarded = verdicts_of_guard(equals(value(request_or_pending()), text("x")));
    assert_eq!(unguarded[&(Section::Guard, REQUEST)], Verdict::Proved);
    assert_eq!(unguarded[&(Section::Guard, PENDING)], Verdict::Unproved);
    let guarded = verdicts(
        vec![
            is_present(PENDING),
            equals(value(request_or_pending()), text("x")),
        ],
        Vec::new(),
    );
    assert_eq!(guarded[&(Section::Guard, REQUEST)], Verdict::Proved);
    assert_eq!(guarded[&(Section::Guard, PENDING)], Verdict::Proved);

    // The same choice made by a helper that returns one of its parameters.
    let parameter = |name: &str| FieldSchema {
        name: FieldId::parse(name).expect("parameter"),
        ty: TypeRef::Option(Box::new(TypeRef::String)),
        disclosure: FieldDisclosure::Visible,
    };
    let first_present = || HelperSchema {
        name: "row_first_present".into(),
        params: vec![parameter("first"), parameter("second")],
        returns: TypeRef::Option(Box::new(TypeRef::String)),
        body: Expr::IfElse {
            condition: Box::new(Expr::Neq(
                Box::new(Expr::Binding("first".into())),
                Box::new(Expr::None),
            )),
            then_expr: Box::new(Expr::Binding("first".into())),
            else_expr: Box::new(Expr::Binding("second".into())),
        },
    };
    let result = || Expr::Call {
        helper: "row_first_present".into(),
        args: vec![field(REQUEST), field(PENDING)],
    };
    let (unguarded, opaque) = verdicts_with_helpers(
        vec![equals(value(result()), text("x"))],
        Vec::new(),
        vec![first_present()],
    );
    assert!(opaque.is_empty());
    assert_eq!(unguarded[&(Section::Guard, REQUEST)], Verdict::Proved);
    assert_eq!(unguarded[&(Section::Guard, PENDING)], Verdict::Unproved);
    let (guarded, _) = verdicts_with_helpers(
        vec![is_present(PENDING), equals(value(result()), text("x"))],
        Vec::new(),
        vec![first_present()],
    );
    assert_eq!(guarded[&(Section::Guard, PENDING)], Verdict::Proved);
}

/// What the walk notes of the value reads in one guard of the host arm that
/// are of no state option: the count for each thing read, and the shapes it
/// does not know.
fn outside_of_guard(expr: Expr) -> (BTreeMap<&'static str, usize>, BTreeSet<String>) {
    let mut machines = canonical_machine_schemas();
    let meerkat = machine(&mut machines, MEERKAT);
    let mut transition = arm(meerkat, HOST_ARM).clone();
    transition.guards = vec![guard(expr)];
    transition.updates = Vec::new();
    transition.emit = Vec::new();
    let mut walker = Walker::new(meerkat);
    walker.walk(&transition);
    assert!(walker.reads.is_empty(), "the guard reads no state option");
    (walker.outside, walker.unknown_shapes)
}

/// A value read of what can be no state option is counted, not judged. One
/// of a shape the walk does not know is refused: nothing says it reads no
/// state option.
#[test]
fn a_value_read_of_no_state_option_is_counted_and_an_unknown_shape_is_refused() {
    let lookup = || Expr::MapGet {
        map: Box::new(Expr::Binding("table".into())),
        key: Box::new(Expr::Binding("key".into())),
    };
    let cloned_lookup = || Expr::IfElse {
        condition: Box::new(Expr::MapContainsKey {
            map: Box::new(Expr::Binding("table".into())),
            key: Box::new(Expr::Binding("key".into())),
        }),
        then_expr: Box::new(some(lookup())),
        else_expr: Box::new(Expr::None),
    };
    let (counted, unknown) = outside_of_guard(Expr::And(vec![
        equals(value(Expr::Binding("input".into())), text("x")),
        equals(
            value(Expr::FieldAccess {
                base: Box::new(Expr::Binding("record".into())),
                field: FieldId::parse("approval").expect("member"),
            }),
            text("x"),
        ),
        equals(value(lookup()), text("x")),
        equals(value(cloned_lookup()), text("x")),
        equals(
            value(Expr::Call {
                helper: "row_not_declared".into(),
                args: Vec::new(),
            }),
            text("x"),
        ),
        equals(value(some(text("x"))), text("x")),
    ]));
    assert!(unknown.is_empty());
    assert_eq!(
        counted,
        BTreeMap::from([
            (outside::BINDING, 1),
            (outside::MEMBER, 1),
            (outside::LOOKUP, 2),
            (outside::HELPER_RESULT, 1),
            (outside::LITERAL, 1),
        ])
    );

    let head_of_a_list = || value(Expr::Head(Box::new(Expr::Binding("items".into()))));
    let (counted, unknown) = outside_of_guard(equals(head_of_a_list(), text("x")));
    assert!(counted.is_empty());
    assert_eq!(unknown, BTreeSet::from(["Head".to_owned()]));

    let mut machines = canonical_machine_schemas();
    arm(machine(&mut machines, MEERKAT), HOST_ARM)
        .guards
        .push(guard(equals(head_of_a_list(), text("x"))));
    assert_eq!(
        definedness_drift(&machines, BASELINE),
        Drift {
            unknown_shapes: vec![format!("{MEERKAT} {HOST_ARM} Head")],
            ..Drift::default()
        }
    );
}

fn assigns(update: &Update, name: &str) -> bool {
    matches!(update, Update::Assign { field, .. } if field.as_str() == name)
}

/// The arm that had the defect. Its effect names the request it restored;
/// with the clearing update back, the contract refuses the arm, and the
/// baseline line that lists the read does not accept it.
#[test]
fn the_restore_arm_with_its_clearing_update_back_is_refused() {
    let mut machines = canonical_machine_schemas();
    let restore = arm(
        machine(&mut machines, MEERKAT),
        "RestoreConsumedFiniteSwitchTurnIdle",
    );
    assert!(
        !restore
            .updates
            .iter()
            .any(|update| assigns(update, REQUEST)),
        "the arm leaves the request id in place"
    );
    restore.updates.push(assign(REQUEST, Expr::None));
    let drift = definedness_drift(&machines, BASELINE);
    assert_eq!(
        drift.cleared,
        [format!(
            "{MEERKAT} RestoreConsumedFiniteSwitchTurnIdle {REQUEST}"
        )]
    );
    assert!(drift.new.is_empty() && drift.stale.is_empty());
}

/// The activation sets what its effect reads. Without the update that sets
/// the request id, that read is open and the contract refuses it.
#[test]
fn the_activation_arm_without_its_setting_update_is_refused() {
    let mut machines = canonical_machine_schemas();
    assert_eq!(definedness_drift(&machines, BASELINE), Drift::default());
    arm(machine(&mut machines, MEERKAT), HOST_ARM)
        .updates
        .retain(|update| !assigns(update, REQUEST));
    assert_eq!(
        definedness_drift(&machines, BASELINE).new,
        [format!("{MEERKAT} {HOST_ARM} {REQUEST}")]
    );
}

/// The destroy arm announces a runtime by its id and its fence. Without the
/// guard that requires both, its effect reads two options nothing proves.
#[test]
fn the_destroy_arm_without_its_binding_guard_is_refused() {
    let mut machines = canonical_machine_schemas();
    arm(machine(&mut machines, MEERKAT), "Destroy")
        .guards
        .retain(|guard| guard.name != "runtime_binding_present");
    assert_eq!(
        definedness_drift(&machines, BASELINE).new,
        [
            format!("{MEERKAT} Destroy active_fence_token"),
            format!("{MEERKAT} Destroy active_runtime_id"),
        ]
    );
}

/// The adoption arm compares the current fence and generation behind
/// `active_runtime_id == None ||`. Its consistency guard (the three binding
/// options are all present or all absent) is what makes them present there:
/// without it both reads are open.
#[test]
fn the_adoption_arm_without_its_consistency_guard_is_refused() {
    let mut machines = canonical_machine_schemas();
    let adoption = "AuthorizeInteractionTerminalOutboxAdoptionIdle";
    arm(machine(&mut machines, MEERKAT), adoption)
        .guards
        .retain(|guard| guard.name != "current_runtime_binding_consistent");
    assert_eq!(
        definedness_drift(&machines, BASELINE).new,
        [
            format!("{MEERKAT} {adoption} active_fence_token"),
            format!("{MEERKAT} {adoption} active_runtime_generation"),
        ]
    );
}

fn first_baseline_line() -> &'static str {
    BASELINE
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .expect("the baseline has an entry")
}

#[test]
fn a_dropped_baseline_line_is_refused() {
    let machines = canonical_machine_schemas();
    let dropped = first_baseline_line();
    let shorter = BASELINE.replacen(dropped, "", 1);
    let reads: Vec<String> = parse_baseline(dropped)
        .into_iter()
        .map(|entry| entry.read.to_string())
        .collect();
    assert_eq!(definedness_drift(&machines, &shorter).new, reads);
}

#[test]
fn a_stale_baseline_entry_is_refused() {
    let machines = canonical_machine_schemas();
    // The activation proves this read itself.
    let stale = format!("{MEERKAT} {HOST_ARM} {REQUEST}");
    let longer = format!("{BASELINE}\n{stale} {UNPROVEN}\n");
    assert_eq!(definedness_drift(&machines, &longer).stale, [stale]);
}

#[test]
fn a_baseline_reason_must_be_declared_invariants_that_prove_the_read() {
    let machines = canonical_machine_schemas();
    let line = first_baseline_line();
    let (head, _) = line.rsplit_once(' ').expect("a line ends in its reason");
    let with_reason = |reason: &str| {
        let baseline = BASELINE.replacen(line, &format!("{head} {reason}"), 1);
        definedness_drift(&machines, &baseline).unjustified
    };
    let refused = |reason: &str| -> Vec<String> {
        parse_baseline(line)
            .into_iter()
            .map(|entry| format!("{} {reason}", entry.read))
            .collect()
    };
    assert_eq!(
        with_reason("invariant:no_such_invariant"),
        refused("invariant:no_such_invariant")
    );
    assert_eq!(with_reason("because"), refused("because"));
    // The first line names an invariant that proves its read.
    assert!(line.contains(INVARIANT_PREFIX));
    assert_eq!(with_reason(UNPROVEN), refused(UNPROVEN));

    // A declared invariant under which the walk does not prove the read is
    // no reason. Beside the one that proves it, it is not needed, and a
    // reason names only what its proof needs, once.
    let read = format!("{MEERKAT} CancelAfterBoundary current_run_id");
    let proving = "invariant:running_has_current_run";
    let listed = format!("{read} {proving}");
    assert!(BASELINE.contains(&listed));
    let with_reason = |reason: &str| {
        let baseline = BASELINE.replacen(&listed, &format!("{read} {reason}"), 1);
        definedness_drift(&machines, &baseline).unjustified
    };
    assert!(with_reason(proving).is_empty());
    for reason in [
        "invariant:supervisor_binding_consistency",
        "invariant:running_has_current_run+supervisor_binding_consistency",
        "invariant:running_has_current_run+running_has_current_run",
    ] {
        assert_eq!(with_reason(reason), [format!("{read} {reason}")]);
    }
}

/// `unproven` says that no declared invariant proves the read by itself. A
/// line that says so of a read an invariant proves is refused, and the
/// printer proposes that invariant.
#[test]
fn unproven_is_refused_where_a_declared_invariant_proves_the_read() {
    let machines = canonical_machine_schemas();
    let read = OpenRead {
        machine: MEERKAT.into(),
        transition: "CancelAfterBoundary".into(),
        field: "current_run_id".into(),
    };
    let proving = "invariant:running_has_current_run";
    assert_eq!(found_reason(&machines, &read), proving);
    let listed = format!("{read} {proving}");
    assert!(BASELINE.contains(&listed));
    let baseline = BASELINE.replacen(&listed, &format!("{read} {UNPROVEN}"), 1);
    assert_eq!(
        definedness_drift(&machines, &baseline),
        Drift {
            unjustified: vec![format!("{read} {UNPROVEN}")],
            ..Drift::default()
        }
    );

    let nothing_declared = OpenRead {
        machine: MEERKAT.into(),
        transition: HOST_ARM.into(),
        field: "model_routing_pending_switch_target_model".into(),
    };
    assert_eq!(found_reason(&machines, &nothing_declared), UNPROVEN);
}

/// A reason may name two invariants that prove a read only together: here
/// one says that the binding is bound in `Running`, the other that a bound
/// binding has a run. Either order is accepted, each alone is refused, and
/// so is a third beside them that their proof does not need. `unproven` is
/// accepted for such a read: no single declared invariant proves it.
#[test]
fn a_reason_may_name_two_invariants_that_are_both_needed() {
    let mut machines = canonical_machine_schemas();
    let meerkat = machine(&mut machines, MEERKAT);
    let run_invariant = "running_has_current_run";
    meerkat
        .invariants
        .retain(|invariant| invariant.name != run_invariant);
    meerkat.invariants.push(InvariantSchema {
        name: "row_running_is_bound".into(),
        expr: Expr::Or(vec![
            Expr::Not(Box::new(phase_is("Running"))),
            kind_is("Bound"),
        ]),
    });
    meerkat.invariants.push(InvariantSchema {
        name: "row_bound_has_a_run".into(),
        expr: Expr::Or(vec![
            Expr::Not(Box::new(kind_is("Bound"))),
            is_present("current_run_id"),
        ]),
    });

    let read = format!("{MEERKAT} CancelAfterBoundary current_run_id");
    let listed = format!("{read} invariant:{run_invariant}");
    assert!(BASELINE.contains(&listed));
    let with_reason = |reason: &str| {
        let baseline = BASELINE.replacen(&listed, &format!("{read} {reason}"), 1);
        definedness_drift(&machines, &baseline)
    };
    for accepted in [
        "invariant:row_running_is_bound+row_bound_has_a_run",
        "invariant:row_bound_has_a_run+row_running_is_bound",
        UNPROVEN,
    ] {
        assert_eq!(with_reason(accepted), Drift::default(), "{accepted}");
    }
    for refused in [
        "invariant:row_running_is_bound",
        "invariant:row_bound_has_a_run",
        "invariant:row_running_is_bound+row_bound_has_a_run+supervisor_binding_consistency",
    ] {
        assert_eq!(
            with_reason(refused),
            Drift {
                unjustified: vec![format!("{read} {refused}")],
                ..Drift::default()
            }
        );
    }
}

/// An invariant proves a read only on an arm that meets the invariant's own
/// condition. The run invariant speaks of the `Running` phase: on the same
/// arm leaving another phase it proves nothing, and the line is refused.
#[test]
fn an_invariant_is_no_reason_on_an_arm_outside_its_phase() {
    let mut machines = canonical_machine_schemas();
    assert_eq!(definedness_drift(&machines, BASELINE), Drift::default());
    arm(machine(&mut machines, MEERKAT), "CancelAfterBoundary").from =
        vec![PhaseId::parse("Idle").expect("phase")];
    assert_eq!(
        definedness_drift(&machines, BASELINE),
        Drift {
            unjustified: vec![format!(
                "{MEERKAT} CancelAfterBoundary current_run_id invariant:running_has_current_run"
            )],
            ..Drift::default()
        }
    );
}

/// The pending revoke's invariant holds its options present together or
/// absent together. The arm's guards compare two of them with its input,
/// which makes the group present. Without those guards the two are open
/// reads themselves, and the invariant alone proves nothing of the key the
/// effect reads: its line is refused.
#[test]
fn an_invariant_is_no_reason_on_an_arm_without_the_guard_that_selects_its_case() {
    let mut machines = canonical_machine_schemas();
    let revoked = "SupervisorTrustEdgeRevokedIdle";
    arm(machine(&mut machines, MEERKAT), revoked)
        .guards
        .retain(|guard| !guard.name.ends_with("_matches_pending_revoke"));
    assert_eq!(
        definedness_drift(&machines, BASELINE),
        Drift {
            new: vec![
                format!("{MEERKAT} {revoked} supervisor_revoke_pending_epoch"),
                format!("{MEERKAT} {revoked} supervisor_revoke_pending_peer_id"),
            ],
            unjustified: vec![format!(
                "{MEERKAT} {revoked} supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency"
            )],
            ..Drift::default()
        }
    );
}

/// An invariant speaks of the state a transition starts from. A read that
/// follows the arm's own write of the option is not covered by it: with the
/// run id overwritten by a value of unknown standing before the arm reads
/// it, the line is refused though the baseline lists the pair.
#[test]
fn an_invariant_is_no_reason_for_a_read_after_the_arms_own_write() {
    let mut machines = canonical_machine_schemas();
    arm(machine(&mut machines, MEERKAT), "CancelAfterBoundary")
        .updates
        .insert(0, assign("current_run_id", Expr::Binding("unknown".into())));
    assert_eq!(
        definedness_drift(&machines, BASELINE),
        Drift {
            unjustified: vec![format!(
                "{MEERKAT} CancelAfterBoundary current_run_id invariant:running_has_current_run"
            )],
            ..Drift::default()
        }
    );
}

/// The binding invariant has an unbound case and a bound case, and a guard
/// of the arm selects the bound one. A read of a bound option that stands
/// before that guard is evaluated in both cases: the line is refused though
/// the baseline lists the pair. (Unbound, the authority would read zero
/// there and the interpreter would refuse the input.)
#[test]
fn an_invariant_is_no_reason_for_a_read_before_the_guard_that_selects_its_case() {
    let mut machines = canonical_machine_schemas();
    let authorize = "AuthorizeSupervisorIdle";
    arm(machine(&mut machines, MEERKAT), authorize)
        .guards
        .insert(
            0,
            guard(Expr::Gt(
                Box::new(Expr::Binding("epoch".into())),
                Box::new(value_of("supervisor_bound_epoch")),
            )),
        );
    assert_eq!(
        definedness_drift(&machines, BASELINE),
        Drift {
            unjustified: vec![format!(
                "{MEERKAT} {authorize} supervisor_bound_epoch invariant:supervisor_binding_consistency"
            )],
            ..Drift::default()
        }
    );
}

/// Without the guard that tests the binding kind, an arm that has nothing
/// else to select the bound case loses its reason for all five bound
/// options. The authorization arm keeps it: its next guard compares the
/// bound peer id with the input, which no unbound binding satisfies.
#[test]
fn the_guard_on_the_binding_kind_is_what_selects_the_bound_case() {
    let without_the_kind_guard = |name: &str| {
        let mut machines = canonical_machine_schemas();
        let transition = arm(machine(&mut machines, MEERKAT), name);
        let guards = transition.guards.len();
        transition
            .guards
            .retain(|guard| guard.name != "supervisor_bound");
        assert_eq!(transition.guards.len(), guards - 1, "{name}");
        definedness_drift(&machines, BASELINE)
    };

    let submit = "SubmitSupervisorRotationNewIdle";
    assert_eq!(
        without_the_kind_guard(submit),
        Drift {
            unjustified: [
                "supervisor_bound_address",
                "supervisor_bound_epoch",
                "supervisor_bound_name",
                "supervisor_bound_peer_id",
                "supervisor_bound_signing_public_key",
            ]
            .map(|option| {
                format!("{MEERKAT} {submit} {option} invariant:supervisor_binding_consistency")
            })
            .to_vec(),
            ..Drift::default()
        }
    );

    assert_eq!(
        without_the_kind_guard("AuthorizeSupervisorIdle"),
        Drift::default()
    );
}

/// An `unproven` line pins how many reads of each of its options nothing
/// supports. One more such read on the same arm is refused though the
/// baseline lists the pair, and so is a pin the walk does not reach.
#[test]
fn an_unproven_line_pins_the_number_of_unsupported_reads() {
    let mut machines = canonical_machine_schemas();
    let option = "model_routing_pending_switch_target_model";
    arm(machine(&mut machines, MEERKAT), HOST_ARM)
        .guards
        .push(guard(equals(value_of(option), text("x"))));
    assert_eq!(
        definedness_drift(&machines, BASELINE),
        Drift {
            miscounted: vec![format!(
                "{MEERKAT} {HOST_ARM} {option}: the baseline pins 1, the walk finds 2"
            )],
            ..Drift::default()
        }
    );

    let machines = canonical_machine_schemas();
    let decrement = format!("{MEERKAT} DecrementFiniteSwitchTurnIdle {TURNS}");
    let listed = format!("{decrement}*2 {UNPROVEN}");
    assert!(BASELINE.contains(&listed));
    let higher = BASELINE.replacen(&listed, &format!("{decrement}*3 {UNPROVEN}"), 1);
    assert_eq!(
        definedness_drift(&machines, &higher),
        Drift {
            miscounted: vec![format!(
                "{decrement}: the baseline pins 3, the walk finds 2"
            )],
            ..Drift::default()
        }
    );
}

/// The reads the walk leaves open: `machine transition option[,option]
/// reason`, one line for each transition and reason. On an `unproven` line
/// `option*2` pins two reads of the option that nothing supports. The test
/// checks every reason by walking the transition under the named invariant.
/// In words, what that walk finds:
///
/// * `invariant:supervisor_binding_consistency`: the invariant has an unbound
///   case, all five bound options absent, and a bound case, all five
///   present. The arm's guards leave the bound case: they test the binding
///   kind for `Bound`, or compare a bound option with an input.
/// * `invariant:supervisor_rotation_receipt_consistency`: the arm requires
///   the rotation's operation id to equal its input's, which leaves the
///   cases of the invariant that hold the options it reads present.
/// * `invariant:supervisor_revoke_pending_consistency`: the arm compares the
///   pending revoke's peer id and epoch with its input's, which leaves the
///   case that holds the pending revoke's options present together.
/// * `invariant:running_has_current_run`: the arm's phase is `Running`.
/// * `invariant:active_execution_requires_attempt_authority`: the arm's
///   phase is `RetryScheduled`.
/// * `invariant:evidence_projection_is_typed`: each arm's phase is one of
///   the four evidence projection phases.
/// * `invariant:ended_wait_records_its_end`: each arm's phase is `Satisfied`,
///   `TimedOut` or `ItemClosed`, none of them `Waiting`.
/// * `unproven`, the switch turn arms of `MeerkatMachine`: a pending
///   switch's request id, target model and realtime mark are written
///   together, and an active turn override's id is written with its request
///   id and its turns left. The guards test one option of each group, and no
///   invariant says that it brings the others.
/// * `unproven`, the launch arms of `WorkExecutionLifecycleMachine`: the
///   phases of a failed, uncertain or quarantined launch are entered with a
///   failure detail, and no invariant says so.
const BASELINE: &str = r"
DetachedJobMachine ClaimRetryScheduled current_attempt_id invariant:active_execution_requires_attempt_authority
MeerkatMachine AdmitPendingFiniteSwitchTurnAttached model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine AdmitPendingFiniteSwitchTurnIdle model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine AdmitPendingFiniteSwitchTurnRunning model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine AuthorizeSupervisorAttached supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine AuthorizeSupervisorIdle supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine AuthorizeSupervisorRetired supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine AuthorizeSupervisorRunning supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine AuthorizeSupervisorStopped supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine CancelAfterBoundary current_run_id invariant:running_has_current_run
MeerkatMachine CompleteUntilChangedSwitchTurnReconfigureAttached model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine CompleteUntilChangedSwitchTurnReconfigureIdle model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine CompleteUntilChangedSwitchTurnReconfigureRetired model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine CompleteUntilChangedSwitchTurnReconfigureRunning model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine CompleteUntilChangedSwitchTurnReconfigureStopped model_routing_pending_switch_realtime,model_routing_pending_switch_target_model unproven
MeerkatMachine DecrementFiniteSwitchTurnAttached model_routing_turn_remaining_turns*2 unproven
MeerkatMachine DecrementFiniteSwitchTurnIdle model_routing_turn_remaining_turns*2 unproven
MeerkatMachine DecrementFiniteSwitchTurnRunning model_routing_turn_remaining_turns*2 unproven
MeerkatMachine ResolveSupervisorAuthorizeAdmissionIdentityChangeRejectedAttached supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionIdentityChangeRejectedIdle supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionIdentityChangeRejectedRunning supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionProceedAttached supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionProceedIdle supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionProceedRunning supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionRotationNotAllowedDestroyed supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionRotationNotAllowedRetired supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionRotationNotAllowedStopped supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionSenderMismatchAttached supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionSenderMismatchDestroyed supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionSenderMismatchIdle supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionSenderMismatchRetired supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionSenderMismatchRunning supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionSenderMismatchStopped supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionStaleSupervisorAttached supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionStaleSupervisorDestroyed supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionStaleSupervisorIdle supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionStaleSupervisorRetired supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionStaleSupervisorRunning supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine ResolveSupervisorAuthorizeAdmissionStaleSupervisorStopped supervisor_bound_epoch invariant:supervisor_binding_consistency
MeerkatMachine RestoreConsumedFiniteSwitchTurnAttached model_routing_turn_remaining_turns,model_routing_turn_request_id*2 unproven
MeerkatMachine RestoreConsumedFiniteSwitchTurnIdle model_routing_turn_remaining_turns,model_routing_turn_request_id*2 unproven
MeerkatMachine RestoreConsumedFiniteSwitchTurnRunning model_routing_turn_remaining_turns,model_routing_turn_request_id*2 unproven
MeerkatMachine ResumeSupervisorRotationNextPublishAttached supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationNextPublishDestroyed supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationNextPublishIdle supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationNextPublishRetired supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationNextPublishRunning supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationNextPublishStopped supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationPreviousRevokeAttached supervisor_rotation_previous_epoch,supervisor_rotation_previous_peer_id invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationPreviousRevokeDestroyed supervisor_rotation_previous_epoch,supervisor_rotation_previous_peer_id invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationPreviousRevokeIdle supervisor_rotation_previous_epoch,supervisor_rotation_previous_peer_id invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationPreviousRevokeRetired supervisor_rotation_previous_epoch,supervisor_rotation_previous_peer_id invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationPreviousRevokeRunning supervisor_rotation_previous_epoch,supervisor_rotation_previous_peer_id invariant:supervisor_rotation_receipt_consistency
MeerkatMachine ResumeSupervisorRotationPreviousRevokeStopped supervisor_rotation_previous_epoch,supervisor_rotation_previous_peer_id invariant:supervisor_rotation_receipt_consistency
MeerkatMachine RevokeSupervisorAttached supervisor_bound_address,supervisor_bound_name,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine RevokeSupervisorDestroyed supervisor_bound_address,supervisor_bound_name,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine RevokeSupervisorIdle supervisor_bound_address,supervisor_bound_name,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine RevokeSupervisorRetired supervisor_bound_address,supervisor_bound_name,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine RevokeSupervisorRunning supervisor_bound_address,supervisor_bound_name,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine RevokeSupervisorStopped supervisor_bound_address,supervisor_bound_name,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationNewAttached supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationNewIdle supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationNewRunning supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationPersistPreflightRejectedAttached supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationPersistPreflightRejectedIdle supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationPersistPreflightRejectedRunning supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationPersistRejectedAttached supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationPersistRejectedIdle supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SubmitSupervisorRotationPersistRejectedRunning supervisor_bound_address,supervisor_bound_epoch,supervisor_bound_name,supervisor_bound_peer_id,supervisor_bound_signing_public_key invariant:supervisor_binding_consistency
MeerkatMachine SupervisorRotationNextPublishedAttached supervisor_rotation_next_address,supervisor_rotation_next_name,supervisor_rotation_next_signing_public_key,supervisor_rotation_previous_address,supervisor_rotation_previous_epoch,supervisor_rotation_previous_name,supervisor_rotation_previous_peer_id,supervisor_rotation_previous_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationNextPublishedDestroyed supervisor_rotation_next_address,supervisor_rotation_next_name,supervisor_rotation_next_signing_public_key,supervisor_rotation_previous_address,supervisor_rotation_previous_epoch,supervisor_rotation_previous_name,supervisor_rotation_previous_peer_id,supervisor_rotation_previous_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationNextPublishedIdle supervisor_rotation_next_address,supervisor_rotation_next_name,supervisor_rotation_next_signing_public_key,supervisor_rotation_previous_address,supervisor_rotation_previous_epoch,supervisor_rotation_previous_name,supervisor_rotation_previous_peer_id,supervisor_rotation_previous_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationNextPublishedRetired supervisor_rotation_next_address,supervisor_rotation_next_name,supervisor_rotation_next_signing_public_key,supervisor_rotation_previous_address,supervisor_rotation_previous_epoch,supervisor_rotation_previous_name,supervisor_rotation_previous_peer_id,supervisor_rotation_previous_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationNextPublishedRunning supervisor_rotation_next_address,supervisor_rotation_next_name,supervisor_rotation_next_signing_public_key,supervisor_rotation_previous_address,supervisor_rotation_previous_epoch,supervisor_rotation_previous_name,supervisor_rotation_previous_peer_id,supervisor_rotation_previous_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationNextPublishedStopped supervisor_rotation_next_address,supervisor_rotation_next_name,supervisor_rotation_next_signing_public_key,supervisor_rotation_previous_address,supervisor_rotation_previous_epoch,supervisor_rotation_previous_name,supervisor_rotation_previous_peer_id,supervisor_rotation_previous_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationPreviousRevokedAttached supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationPreviousRevokedDestroyed supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationPreviousRevokedIdle supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationPreviousRevokedRetired supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationPreviousRevokedRunning supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorRotationPreviousRevokedStopped supervisor_rotation_next_address,supervisor_rotation_next_epoch,supervisor_rotation_next_name,supervisor_rotation_next_peer_id,supervisor_rotation_next_signing_public_key invariant:supervisor_rotation_receipt_consistency
MeerkatMachine SupervisorTrustEdgeRevokedAttached supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency
MeerkatMachine SupervisorTrustEdgeRevokedDestroyed supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency
MeerkatMachine SupervisorTrustEdgeRevokedIdle supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency
MeerkatMachine SupervisorTrustEdgeRevokedRetired supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency
MeerkatMachine SupervisorTrustEdgeRevokedRunning supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency
MeerkatMachine SupervisorTrustEdgeRevokedStopped supervisor_revoke_pending_signing_public_key invariant:supervisor_revoke_pending_consistency
WorkExecutionLifecycleMachine CommitLaunchFailureEvidenceProjection last_failure_detail unproven
WorkExecutionLifecycleMachine RecoverEvidenceProjection evidence_kind invariant:evidence_projection_is_typed
WorkExecutionLifecycleMachine RecoverFlowCancellationEvidenceProjection evidence_kind invariant:evidence_projection_is_typed
WorkExecutionLifecycleMachine RecoverFlowFailureEvidenceProjection evidence_kind invariant:evidence_projection_is_typed
WorkExecutionLifecycleMachine RecoverLaunchFailure last_failure_detail unproven
WorkExecutionLifecycleMachine RecoverLaunchFailureEvidenceProjection evidence_kind invariant:evidence_projection_is_typed
WorkExecutionLifecycleMachine RecoverLaunchFailureEvidenceProjection last_failure_detail unproven
WorkExecutionLifecycleMachine RecoverQuarantinedLaunch last_failure_detail unproven
WorkExecutionLifecycleMachine RecoverUncertainLaunch last_failure_detail unproven
WorkWaitLifecycleMachine NeverDeliveredHereOwnerWakeEndedTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereOwnerWakeTooEarlyTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereWaiterWakeEndedItemClosed deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereWaiterWakeEndedSatisfied deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereWaiterWakeEndedTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereWaiterWakeTooEarlyItemClosed deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereWaiterWakeTooEarlySatisfied deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine NeverDeliveredHereWaiterWakeTooEarlyTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundOwnerWakeEndedTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundOwnerWakeTooEarlyTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundWaiterWakeEndedItemClosed deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundWaiterWakeEndedSatisfied deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundWaiterWakeEndedTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundWaiterWakeTooEarlyItemClosed deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundWaiterWakeTooEarlySatisfied deadline_utc_ms invariant:ended_wait_records_its_end
WorkWaitLifecycleMachine OwnerNotFoundWaiterWakeTooEarlyTimedOut deadline_utc_ms invariant:ended_wait_records_its_end
";
