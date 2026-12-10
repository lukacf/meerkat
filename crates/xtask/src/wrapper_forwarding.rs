//! Wrapper forwarding gate.
//!
//! A trait gains a PROVIDED method, and a production wrapper of that trait
//! compiles unchanged: it keeps the trait's default (a typed refusal, a
//! constant, an empty answer) where the service it wraps has a real one. The
//! compiler cannot see it, and the caller gets the default.
//!
//! This gate reads the declaration file `ci/trait-wrapper-forwarding.toml`
//! and the source, and fails closed on these things:
//!
//! - a declared trait that parses to fewer methods than its declared
//!   minimum (the read is stale, and the gate would pass on nothing);
//! - a production impl of a declared trait that the file does not declare,
//!   as a `wrapper`, as a `base` with the reason it wraps nothing, or as
//!   `unused` with its reason, and a declared impl the source no longer has;
//! - a wrapper impl that does not define a method of its trait, unless the
//!   method is listed under the impl's `keeps_default` with a reason;
//! - a `keeps_default` line that outlived its cause: the impl defines the
//!   method now, or the trait no longer has it;
//! - a `keeps_default` line that names, under `also_default_in`, the
//!   implementor the wrapper hands its calls to, once a production impl of
//!   the trait for that type defines the method, or when no such impl is
//!   read;
//! - a type declared `unused` that production code of its crate names
//!   outside its own definition and impls.
//!
//! The three roles. A `wrapper` holds another implementor of the trait and
//! must name every method. A `base` answers for itself; its methods are not
//! checked. An `unused` type holds another implementor, but no production
//! code constructs it (its crate's tests do): its methods are not checked
//! either, and the gate reads its crate to hold the claim, so the day a
//! shipped path names the type the gate fails and the type becomes a
//! wrapper. Every run prints each `unused` type with its reason.
//!
//! A `keeps_default` line may carry a `note`: what a first read of the
//! method's callers found, kept for whoever judges the line. The gate
//! decides nothing from it.
//!
//! A `keeps_default` line may carry `also_default_in`, the self type of the
//! implementor the wrapper hands its calls to. It is for a reason of one
//! kind: the wrapper keeps the default because that implementor keeps it
//! too, so a forward would answer the same. The gate reads that fact and
//! fails the line when it stops being true, where a written reason alone
//! would go stale without a sound.
//!
//! The gate checks that a method is NAMED in the wrapper's impl block. A
//! method the wrapper answers with a body of its own passes: whether that
//! body is right is a reader's judgment, not a parse's.
//!
//! A wrapper may be a `whichever` partial impl block: an impl under
//! `#[whichever::dispatch(..)]`, which the attribute completes with a
//! forward of every method the block does not show. The gate reads it as
//! `whichever` documents a tool should read one from its source. It
//! defines the methods it writes in full, the methods it marks
//! `#[dispatch(*)]` or with a list of variants (forwarded; a mark without a
//! body is verbatim to `syn` and is parsed as a trait method), and every
//! method its `forward(..)` list names. A method marked
//! `#[dispatch(default)]` keeps the trait's default: it is not defined and
//! needs its `keeps_default` line, and a `keeps_default` line of such a
//! block needs the mark, the one way the block keeps a default. A block
//! without `forward(..)` gets no credit for the methods it does not show:
//! it forwards them, and a method the trait gains later too, without a
//! word, so the gate fails on each as on a hand-written impl until the
//! block lists it in `forward(..)`, writes it or marks it. The block's
//! attribute is matched by its path as written, `whichever::dispatch`: a
//! block under a bare `dispatch` imported by `use` is read as written by
//! hand. A mark is matched as `whichever` matches it, by the last segment
//! of its path, `dispatch`.
//!
//! What counts as production follows `storage_ambient_gate`: files under
//! `tests`, `examples`, `benches`, `generated` and `target` directories and
//! files named `tests.rs` or `*_tests.rs` are not read; items under
//! `#[cfg(test)]` or `#[cfg(all(test, ...))]` are stripped. A module file
//! is test-only when EVERY `mod` declaration that reaches it is: the gate
//! reads the files of the directories above it (and every file under the
//! scan roots that holds a `#[path]` attribute), resolves each declaration
//! to the file it names (inline modules add their directories, `#[path]`
//! is followed), and takes the file for production as soon as one
//! declaration compiles outside tests, or when it finds none. A declaration
//! in a file that is itself test-only counts as test-only. An item under
//! `#[cfg(any(test, ...))]` also compiles outside tests and is read. A
//! trait method under a test-only attribute is never required.
//!
//! An impl is found wherever an item can stand: at the top of a file, in an
//! inline module, in a function body or a block.
//!
//! A feature-gated trait method is required like any other. Where the
//! wrapper's crate can build without the feature, the forward carries the
//! same attribute, or the method is listed with that reason.
//!
//! Limits, stated (the run prints them too):
//!
//! - Macros. A macro body under the scan roots that spells `impl ... <a
//!   declared trait> ... for` fails the gate, since the impl in it cannot
//!   be read. An impl a macro produces without spelling the trait (the
//!   trait passed in as a parameter), and an impl produced by a call of a
//!   macro defined outside the scan roots, are not seen. Methods a macro
//!   call inside an impl block would define are not seen and count as
//!   missing.
//! - Renamed imports. The trait of an impl is matched by the last segment
//!   of its path as written, under the trait's own name or under a name a
//!   `use ... as` gives it in a production file of the same crate (`use
//!   path::Trait as Other; impl Other for T` is read as an impl of `Trait`
//!   in every file of that crate: a child module can take its parent's
//!   rename with `use super::*`). A rename of such a name gives the trait
//!   that name too, to the end of the chain. The crate of a file is the
//!   nearest directory above it that holds a `Cargo.toml`. The name is
//!   followed in no other crate: another crate's own `Other` is not the
//!   trait. The match is by name alone: a rename of another item that has
//!   a declared trait's name gives a name too, and inside the renaming
//!   crate an unrelated trait of a taken name would be read as the
//!   declared one; either can only make the gate fail, on an impl under
//!   that name. Not followed, so an impl under such a name is not seen: a
//!   name one crate gives the trait and another crate imports (a re-export
//!   under a new name), and a rename made outside the scan roots.
//! - An inline module that carries a `#[path]` attribute of its own is
//!   resolved as if it had none.
//! - Module declarations the walk does not see. Three forms of a `mod`
//!   declaration are not taken for what they are: one that stands inside a
//!   macro call; one in a crate root that is not named `lib.rs`, `main.rs`
//!   or `mod.rs` (a file under `src/bin`, a manifest `path`), which is
//!   resolved as an ordinary module file, one directory too low; and one
//!   with `#[path]` in a production file outside the scan roots. Each
//!   matters only where another declaration of the same file IS seen and
//!   gates it for tests: the file is then taken for test-only although the
//!   unseen declaration compiles it for production. A file with no seen
//!   declaration is production.
//! - The `unused` hold reads the type's own crate and does not look at the
//!   type's visibility: a public type that another crate constructs is not
//!   caught.
//! - An enum's `whichever` block. On an enum, a provided method without a
//!   receiver that the `forward(..)` list names keeps the trait's default,
//!   since there is no variant to forward it to; the read counts it as
//!   forwarded.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use quote::ToTokens;
use serde::Deserialize;
use syn::visit::Visit;

use crate::storage_ambient_gate::{attr_requires_test, strip_test_only_items, walk_rs_files};

/// The declaration file, relative to the repository root.
pub const DECLARATION_FILE: &str = "ci/trait-wrapper-forwarding.toml";

/// The reason of a `keeps_default` line nobody has judged yet: the method
/// was already kept at its default when the gate landed. The clean line
/// counts these, so the debt is printed on every run.
pub const INHERITED_REASON: &str = "inherited at the gate's landing, not yet judged";

/// What this read does not see, printed at the head of every run.
pub const LIMITS_LINE: &str = "wrapper-forwarding gate: not seen by this read: an impl a macro \
     produces without spelling the trait, or by a call of a macro defined outside the scan roots; \
     an impl under a name a declared trait is given by a rename in another crate (a re-export \
     under a new name) or outside the scan roots; a `mod` declaration inside a macro \
     call, in a crate root not named lib.rs, main.rs or mod.rs, or with `#[path]` in a file \
     outside the scan roots (a file such a declaration compiles for production is taken for \
     test-only when a seen declaration gates it for tests); a type declared unused that \
     another crate constructs (the hold reads its own crate, not its visibility); a provided \
     method without a receiver that an enum's whichever block names in forward(..), which \
     keeps the trait's default";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    /// Directories, relative to the repository root, whose Rust files are
    /// read for impls of the declared traits.
    scan_roots: Vec<String>,
    #[serde(rename = "trait", default)]
    traits: Vec<TraitDeclaration>,
    #[serde(rename = "impl", default)]
    impls: Vec<ImplDeclaration>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TraitDeclaration {
    name: String,
    /// The file that defines the trait, relative to the repository root.
    file: String,
    /// A read that finds fewer methods than this is stale, not lucky.
    min_methods: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImplDeclaration {
    #[serde(rename = "trait")]
    trait_name: String,
    /// The impl's self type as written, without whitespace.
    target: String,
    file: String,
    role: Role,
    /// Required for a base and for an unused type: why it is not a wrapper.
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    keeps_default: Vec<KeepsDefault>,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Role {
    /// Holds another implementor of the trait: must name every method.
    Wrapper,
    /// Answers for itself: its methods are not checked.
    Base,
    /// Holds another implementor, and no production code constructs it:
    /// its methods are not checked, and the gate reads its crate for a
    /// production mention of the type.
    Unused,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeepsDefault {
    method: String,
    reason: String,
    /// What a first read of the method's callers found, kept for the reader
    /// who judges the line. It decides nothing here.
    #[serde(default)]
    note: Option<String>,
    /// The self type, as written, of the implementor this wrapper hands its
    /// calls to. With it the line rests on a fact the gate reads: that
    /// implementor keeps the method at the trait's default too, so the
    /// default is what a forward would answer. The line fails once a
    /// production impl of the trait for that type defines the method.
    #[serde(default)]
    also_default_in: Option<String>,
}

/// What one run found, and the lines it prints when it found nothing.
#[derive(Debug)]
pub struct WrapperForwardingReport {
    pub findings: Vec<String>,
    pub traits: usize,
    pub wrapper_impls: usize,
    pub base_impls: usize,
    pub unused_impls: usize,
    pub keeps_default_lines: usize,
    pub inherited_lines: usize,
    /// One line per type declared `unused`, with its reason.
    pub unused_types: Vec<String>,
}

impl WrapperForwardingReport {
    pub fn clean_line(&self) -> String {
        format!(
            "wrapper-forwarding gate clean: {} trait(s), {} wrapper impl(s) naming every method, \
             {} base impl(s), {} impl(s) of a type no production code constructs; \
             {} keeps-default line(s), {} of them inherited and not yet judged",
            self.traits,
            self.wrapper_impls,
            self.base_impls,
            self.unused_impls,
            self.keeps_default_lines,
            self.inherited_lines,
        )
    }
}

pub fn run_wrapper_forwarding_gate() -> Result<()> {
    let root = crate::public_contracts::repo_root()?;
    println!("{LIMITS_LINE}");
    let report = check_wrapper_forwarding(&root)?;
    for line in &report.unused_types {
        println!("{line}");
    }
    if report.findings.is_empty() {
        println!("{}", report.clean_line());
        return Ok(());
    }
    for finding in &report.findings {
        eprintln!("{finding}");
    }
    eprintln!(
        "a wrapper that omits a provided method answers the trait's default instead of the \
         implementor it wraps: forward the method, or list it under keeps_default in \
         {DECLARATION_FILE} with the reason"
    );
    bail!(
        "wrapper-forwarding gate failed: {} finding(s)",
        report.findings.len()
    );
}

/// Reads the repository's declaration file and checks the tree against it.
pub fn check_wrapper_forwarding(root: &Path) -> Result<WrapperForwardingReport> {
    let path = root.join(DECLARATION_FILE);
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let declaration: Declaration =
        toml::from_str(&text).with_context(|| format!("parse {DECLARATION_FILE}"))?;
    check_declaration(root, &declaration)
}

#[derive(Debug, Clone, Copy)]
struct MethodFacts {
    provided: bool,
    test_only: bool,
}

type TraitMethods = BTreeMap<String, MethodFacts>;

#[derive(Debug)]
struct FoundImpl {
    trait_name: String,
    target: String,
    file: String,
    line: usize,
    /// The methods the block defines: the ones it writes and, in a
    /// `whichever` block, the ones it forwards by a mark or names in its
    /// `forward(..)` list.
    methods: BTreeSet<String>,
    form: BlockForm,
    /// The methods a `whichever` block marks `#[dispatch(default)]`: kept at
    /// the trait's default, so not in `methods`.
    kept_default: BTreeSet<String>,
}

/// How an impl block is written, which decides what the gate reads as
/// defined in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockForm {
    /// By hand: the block defines the methods it writes.
    Hand,
    /// A `whichever` partial impl block, under `#[whichever::dispatch]`.
    /// `whichever` completes the impl with forwards of every method the
    /// block does not show; with `forward(..)` the build holds the block to
    /// name each of them in the list.
    Dispatch { forward_list: bool },
}

fn check_declaration(root: &Path, declaration: &Declaration) -> Result<WrapperForwardingReport> {
    let mut findings = Vec::new();
    declaration_findings(declaration, &mut findings);

    let mut traits: BTreeMap<&str, TraitMethods> = BTreeMap::new();
    for entry in &declaration.traits {
        if let Some(methods) = read_trait(root, entry, &mut findings)? {
            traits.insert(entry.name.as_str(), methods);
        }
    }

    let trait_names: BTreeSet<&str> = declaration
        .traits
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    let found = scan_impls(root, &declaration.scan_roots, &trait_names, &mut findings)?;

    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut wrapper_impls = 0;
    let mut base_impls = 0;
    let mut unused_impls = 0;
    for found_impl in &found {
        let declared = declaration.impls.iter().enumerate().find(|(_, entry)| {
            entry.trait_name == found_impl.trait_name
                && entry.target == found_impl.target
                && entry.file == found_impl.file
        });
        let Some((index, entry)) = declared else {
            findings.push(format!(
                "{}:{}: `impl {} for {}` is not declared in {DECLARATION_FILE}: add it with \
                 role = \"wrapper\", with role = \"base\" and the reason it wraps no other \
                 implementor, or with role = \"unused\" and the reason no production code \
                 constructs it",
                found_impl.file, found_impl.line, found_impl.trait_name, found_impl.target,
            ));
            continue;
        };
        seen.insert(index);
        match entry.role {
            Role::Base => base_impls += 1,
            Role::Unused => unused_impls += 1,
            Role::Wrapper => {
                wrapper_impls += 1;
                if let Some(methods) = traits.get(found_impl.trait_name.as_str()) {
                    wrapper_findings(found_impl, entry, methods, &mut findings);
                }
            }
        }
    }
    for (index, entry) in declaration.impls.iter().enumerate() {
        if !seen.contains(&index) {
            findings.push(format!(
                "{DECLARATION_FILE}: declared `impl {} for {}` was not found in {}: remove the \
                 entry, or correct its target or file",
                entry.trait_name, entry.target, entry.file,
            ));
        }
        if let Some(methods) = traits.get(entry.trait_name.as_str()) {
            for line in &entry.keeps_default {
                match methods.get(&line.method) {
                    None => findings.push(format!(
                        "{DECLARATION_FILE}: keeps_default line `{}` of `impl {} for {}` names a \
                         method the trait does not have: remove the line",
                        line.method, entry.trait_name, entry.target,
                    )),
                    Some(facts) if facts.test_only => findings.push(format!(
                        "{DECLARATION_FILE}: keeps_default line `{}` of `impl {} for {}` names a \
                         test-only method, which is never required: remove the line",
                        line.method, entry.trait_name, entry.target,
                    )),
                    Some(_) => {
                        if let Some(held) = &line.also_default_in {
                            held_default_findings(&found, entry, line, held, &mut findings);
                        }
                    }
                }
            }
        }
    }

    let unused_types = unused_type_lines(root, declaration, &mut findings)?;

    findings.sort();
    findings.dedup();
    let keeps_default_lines = declaration
        .impls
        .iter()
        .map(|entry| entry.keeps_default.len())
        .sum();
    let inherited_lines = declaration
        .impls
        .iter()
        .flat_map(|entry| &entry.keeps_default)
        .filter(|line| line.reason == INHERITED_REASON)
        .count();
    Ok(WrapperForwardingReport {
        findings,
        traits: traits.len(),
        wrapper_impls,
        base_impls,
        unused_impls,
        keeps_default_lines,
        inherited_lines,
        unused_types,
    })
}

/// What the declaration file says wrongly about itself, before any source
/// is read.
fn declaration_findings(declaration: &Declaration, findings: &mut Vec<String>) {
    if declaration.scan_roots.is_empty() {
        findings.push(format!("{DECLARATION_FILE}: scan_roots is empty"));
    }
    let mut trait_names = BTreeSet::new();
    for entry in &declaration.traits {
        if !trait_names.insert(entry.name.as_str()) {
            findings.push(format!(
                "{DECLARATION_FILE}: trait `{}` is declared more than once",
                entry.name
            ));
        }
    }
    let mut impl_keys = BTreeSet::new();
    let mut unused_reasons: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for entry in &declaration.impls {
        let name = format!("`impl {} for {}`", entry.trait_name, entry.target);
        if !trait_names.contains(entry.trait_name.as_str()) {
            findings.push(format!(
                "{DECLARATION_FILE}: {name} names a trait the file does not declare"
            ));
        }
        if !impl_keys.insert((&entry.trait_name, &entry.target, &entry.file)) {
            findings.push(format!(
                "{DECLARATION_FILE}: {name} in {} is declared more than once",
                entry.file
            ));
        }
        let reason = entry
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty());
        match entry.role {
            Role::Wrapper => {}
            Role::Base | Role::Unused => {
                let role = if entry.role == Role::Base {
                    "base"
                } else {
                    "unused"
                };
                if reason.is_none() {
                    findings.push(format!(
                        "{DECLARATION_FILE}: {role} {name} needs the reason it is not a wrapper"
                    ));
                }
                if !entry.keeps_default.is_empty() {
                    findings.push(format!(
                        "{DECLARATION_FILE}: {role} {name} carries keeps_default lines; its \
                         methods are not checked"
                    ));
                }
            }
        }
        if entry.role == Role::Unused
            && let Some(reason) = reason
        {
            // One type, one reason: the run prints it once.
            let known = unused_reasons
                .entry((entry.target.as_str(), entry.file.as_str()))
                .or_insert(reason);
            if *known != reason {
                findings.push(format!(
                    "{DECLARATION_FILE}: unused type {} in {} is given two different reasons",
                    entry.target, entry.file
                ));
            }
        }
        let mut methods = BTreeSet::new();
        for line in &entry.keeps_default {
            if line.reason.trim().is_empty() {
                findings.push(format!(
                    "{DECLARATION_FILE}: keeps_default line `{}` of {name} has no reason",
                    line.method
                ));
            }
            if line
                .note
                .as_deref()
                .is_some_and(|note| note.trim().is_empty())
            {
                findings.push(format!(
                    "{DECLARATION_FILE}: keeps_default line `{}` of {name} has an empty note",
                    line.method
                ));
            }
            if !methods.insert(line.method.as_str()) {
                findings.push(format!(
                    "{DECLARATION_FILE}: keeps_default line `{}` of {name} is written more than once",
                    line.method
                ));
            }
        }
    }
}

fn wrapper_findings(
    found_impl: &FoundImpl,
    entry: &ImplDeclaration,
    methods: &TraitMethods,
    findings: &mut Vec<String>,
) {
    for (method, facts) in methods {
        if facts.test_only {
            continue;
        }
        let defined = found_impl.methods.contains(method);
        let listed = entry
            .keeps_default
            .iter()
            .any(|line| &line.method == method);
        match (defined, listed) {
            (true, true) => findings.push(format!(
                "{DECLARATION_FILE}: keeps_default line `{method}` of `impl {} for {}` is stale: \
                 the impl in {} defines the method; remove the line",
                found_impl.trait_name, found_impl.target, found_impl.file,
            )),
            (false, false) => findings.push(undefined_method_finding(found_impl, method, *facts)),
            // A `whichever` block keeps a method at the default only by the
            // mark: a method it does not show is forwarded, or, under
            // `forward(..)`, stops its build.
            (false, true)
                if found_impl.form != BlockForm::Hand
                    && !found_impl.kept_default.contains(method) =>
            {
                findings.push(format!(
                    "{DECLARATION_FILE}: keeps_default line `{method}` of `impl {} for {}` says \
                     the method keeps the trait's default, and the `#[whichever::dispatch]` \
                     block in {} does not mark it `#[dispatch(default)]`, the one way such a \
                     block keeps a default: mark it there, or remove the line",
                    found_impl.trait_name, found_impl.target, found_impl.file,
                ));
            }
            _ => {}
        }
    }
}

/// The finding for a method of the trait that a wrapper's block does not
/// define and its declaration does not list, worded for the way the block
/// is written.
fn undefined_method_finding(found_impl: &FoundImpl, method: &str, facts: MethodFacts) -> String {
    let at = format!(
        "{}:{}: wrapper `impl {} for {}` does not define `{method}`",
        found_impl.file, found_impl.line, found_impl.trait_name, found_impl.target,
    );
    let kind = if facts.provided {
        "a provided method: the trait's default answers"
    } else {
        "a required method"
    };
    match found_impl.form {
        BlockForm::Hand => format!(
            "{at} ({kind}): forward it, or list it under keeps_default in {DECLARATION_FILE} \
             with the reason"
        ),
        BlockForm::Dispatch { .. } if found_impl.kept_default.contains(method) => format!(
            "{at}: the block marks it `#[dispatch(default)]`, which keeps the trait's default: \
             list it under keeps_default in {DECLARATION_FILE} with the reason, or forward it"
        ),
        BlockForm::Dispatch { forward_list: true } => format!(
            "{at} ({kind}): the `#[whichever::dispatch(forward(..))]` block does not list, \
             write or mark it; list it in `forward(..)` to forward it as it is, write it, or \
             mark it `#[dispatch(default)]` and list it under keeps_default in \
             {DECLARATION_FILE} with the reason"
        ),
        BlockForm::Dispatch {
            forward_list: false,
        } => format!(
            "{at}: the block is `#[whichever::dispatch]` without a `forward(..)` list, which \
             forwards every method it does not show, one the trait gains later too, without a \
             word, so the gate counts only the methods it shows; list `{method}` in a \
             `forward(..)` list on the block's attribute (with every other method it forwards \
             as it is), write it, or mark it, `#[dispatch(*)]` to forward it or \
             `#[dispatch(default)]` with a keeps_default line in {DECLARATION_FILE} to keep the \
             default"
        ),
    }
}

/// Holds a keeps_default line that rests on the implementor the wrapper
/// hands its calls to (`also_default_in`): a production impl of the trait
/// for that type must be read under the scan roots, and none may define the
/// method. Once one does, the wrapper's default no longer answers what that
/// implementor answers, and the line fails.
fn held_default_findings(
    found: &[FoundImpl],
    entry: &ImplDeclaration,
    line: &KeepsDefault,
    held: &str,
    findings: &mut Vec<String>,
) {
    if held == entry.target {
        findings.push(format!(
            "{DECLARATION_FILE}: keeps_default line `{}` of `impl {} for {}` names the wrapper \
             itself under also_default_in: name the implementor it hands its calls to",
            line.method, entry.trait_name, entry.target,
        ));
        return;
    }
    let mut read = false;
    for held_impl in found
        .iter()
        .filter(|held_impl| held_impl.trait_name == entry.trait_name && held_impl.target == held)
    {
        read = true;
        if held_impl.methods.contains(&line.method) {
            findings.push(format!(
                "{}:{}: `impl {} for {held}` defines `{}`, which the keeps_default line of \
                 `impl {} for {}` in {DECLARATION_FILE} says that type keeps at the default \
                 (also_default_in): the wrapper's default no longer answers what the \
                 implementor it hands on to answers; forward the method and remove the line",
                held_impl.file,
                held_impl.line,
                held_impl.trait_name,
                line.method,
                entry.trait_name,
                entry.target,
            ));
        }
    }
    if !read {
        findings.push(format!(
            "{DECLARATION_FILE}: keeps_default line `{}` of `impl {} for {}` rests on `{held}` \
             (also_default_in), and no production impl of the trait for that type was read: \
             correct the name, or give the reason without it",
            line.method, entry.trait_name, entry.target,
        ));
    }
}

/// Parses the declared trait. `None` when a finding already says why it
/// could not be read.
fn read_trait(
    root: &Path,
    entry: &TraitDeclaration,
    findings: &mut Vec<String>,
) -> Result<Option<TraitMethods>> {
    let path = root.join(&entry.file);
    if !path.is_file() {
        findings.push(format!(
            "{DECLARATION_FILE}: trait `{}` names the file {}, which does not exist",
            entry.name, entry.file
        ));
        return Ok(None);
    }
    let source = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let mut parsed = syn::parse_file(&source)
        .with_context(|| format!("wrapper-forwarding gate cannot parse {}", entry.file))?;
    strip_test_only_items(&mut parsed.items);
    let mut matches = Vec::new();
    collect_traits(&parsed.items, &entry.name, &mut matches);
    let [item_trait] = matches.as_slice() else {
        findings.push(format!(
            "{}:1: expected exactly one `trait {}`, found {}",
            entry.file,
            entry.name,
            matches.len()
        ));
        return Ok(None);
    };
    let mut methods = TraitMethods::new();
    for item in &item_trait.items {
        if let syn::TraitItem::Fn(method) = item {
            methods.insert(
                method.sig.ident.to_string(),
                MethodFacts {
                    provided: method.default.is_some(),
                    test_only: method.attrs.iter().any(attr_requires_test),
                },
            );
        }
    }
    if methods.len() < entry.min_methods {
        findings.push(format!(
            "{}:{}: read only {} method(s) of `trait {}`, fewer than the declared minimum {}: \
             the read is stale and the gate would pass on nothing",
            entry.file,
            item_trait.trait_token.span.start().line,
            methods.len(),
            entry.name,
            entry.min_methods,
        ));
        return Ok(None);
    }
    Ok(Some(methods))
}

fn collect_traits<'a>(items: &'a [syn::Item], name: &str, output: &mut Vec<&'a syn::ItemTrait>) {
    for item in items {
        match item {
            syn::Item::Trait(item_trait) if item_trait.ident == name => output.push(item_trait),
            syn::Item::Mod(module) => {
                if let Some((_, nested)) = &module.content {
                    collect_traits(nested, name, output);
                }
            }
            _ => {}
        }
    }
}

/// The production Rust files under one directory, sorted.
fn production_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    walk_rs_files(dir, &mut |path| {
        files.push(path.to_path_buf());
        Ok(())
    })?;
    files.sort();
    Ok(files)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Every production impl of a declared trait under the scan roots.
fn scan_impls(
    root: &Path,
    scan_roots: &[String],
    trait_names: &BTreeSet<&str>,
    findings: &mut Vec<String>,
) -> Result<Vec<FoundImpl>> {
    let mut files: Vec<PathBuf> = Vec::new();
    for scan_root in scan_roots {
        let dir = root.join(scan_root);
        if !dir.is_dir() {
            findings.push(format!(
                "{DECLARATION_FILE}: scan root {scan_root} is not a directory"
            ));
            continue;
        }
        files.extend(production_files(&dir)?);
    }
    files.sort();
    files.dedup();

    // First pass, text only: the files that spell a declared trait's name,
    // and the files whose `#[path]` attributes can declare a module file
    // from anywhere.
    let mut modules = ModuleTree::default();
    let mut naming = Vec::new();
    for path in &files {
        let source =
            fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        if source.contains("#[path") {
            modules.path_attr_files.push(path.clone());
        }
        if trait_names.iter().any(|name| source.contains(name)) {
            naming.push(path.clone());
        }
    }

    // Second pass: parse the files that spell a declared trait's name, and
    // take every other name a `use ... as` gives one of them, to a fixed
    // point: a rename of a name the trait already has gives it that name
    // too. A rename can only stand where the renamed name is spelled, so
    // each sweep reads the parsed files again with the names known so far,
    // and then parses the files of a crate that gained a name and spell one
    // of its names. A name is taken once and never changed, and each sweep
    // but the last takes one that a file spells, so the sweeps end; a
    // rename of a name to itself, or back to a name already taken, takes
    // none. A name is followed in every file of the crate that makes it (a
    // child module takes its parent's renamed import with `use super::*`)
    // and in no other crate, where the same name can be an unrelated item.
    let mut parsed: BTreeMap<PathBuf, syn::File> = BTreeMap::new();
    for path in &naming {
        parsed.insert(path.clone(), parse_production_file(root, path)?);
    }
    let mut aliases: BTreeMap<PathBuf, BTreeMap<String, String>> = BTreeMap::new();
    let mut rename_findings: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut grew: BTreeSet<PathBuf> = BTreeSet::new();
        for (path, file) in &parsed {
            let scope = crate_scope(root, path);
            let names = aliases.entry(scope.clone()).or_default();
            let before = names.len();
            let mut renames = RenameCollector {
                trait_names,
                aliases: names,
                findings: &mut rename_findings,
                rel: relative(root, path),
            };
            renames.visit_file(file);
            if names.len() > before {
                grew.insert(scope);
            }
        }
        if grew.is_empty() {
            break;
        }
        for path in &files {
            if parsed.contains_key(path) {
                continue;
            }
            let scope = crate_scope(root, path);
            if !grew.contains(&scope) {
                continue;
            }
            let Some(names) = aliases.get(&scope) else {
                continue;
            };
            let source =
                fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
            if names.keys().any(|alias| source.contains(alias.as_str())) {
                parsed.insert(path.clone(), parse_production_file(root, path)?);
            }
        }
    }
    findings.extend(rename_findings);

    // The parsed files are the ones that can hold an impl of a declared
    // trait or a macro body naming one: those that spell its name, and
    // those that spell a name a rename of their own crate gave it. A file
    // that spells neither holds none: skipping its parse is sound.
    let no_aliases = BTreeMap::new();
    let mut found = Vec::new();
    for (path, file) in &parsed {
        let rel = relative(root, path);
        let mut collector = ImplCollector {
            trait_names,
            aliases: aliases.get(&crate_scope(root, path)).unwrap_or(&no_aliases),
            rel: &rel,
            found: Vec::new(),
            findings: Vec::new(),
        };
        collector.visit_file(file);
        if collector.found.is_empty() && collector.findings.is_empty() {
            continue;
        }
        if modules.test_only(root, path, 0)? {
            continue;
        }
        found.extend(collector.found);
        findings.extend(collector.findings);
    }
    Ok(found)
}

/// One production file, parsed, without its test-only items. Fail closed on
/// production code the gate cannot parse.
fn parse_production_file(root: &Path, path: &Path) -> Result<syn::File> {
    let source = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut parsed = syn::parse_file(&source).with_context(|| {
        format!(
            "wrapper-forwarding gate cannot parse {}",
            relative(root, path)
        )
    })?;
    strip_test_only_items(&mut parsed.items);
    Ok(parsed)
}

/// The crate a file belongs to, as a directory: the nearest one above the
/// file and below the repository root that holds a `Cargo.toml`; without
/// one, the directory that holds the path's first `src`; without that, the
/// file's own directory.
fn crate_scope(root: &Path, path: &Path) -> PathBuf {
    let mut dir = path.parent();
    while let Some(current) = dir {
        if current == root || !current.starts_with(root) {
            break;
        }
        if current.join("Cargo.toml").is_file() {
            return current.to_path_buf();
        }
        dir = current.parent();
    }
    let mut scope = root.to_path_buf();
    for component in path.strip_prefix(root).unwrap_or(path).components() {
        if component.as_os_str() == "src" {
            return scope;
        }
        scope.push(component);
    }
    path.parent().unwrap_or(root).to_path_buf()
}

/// Takes the names a `use ... as` gives a declared trait in one crate:
/// `use path::Service as CoreService` makes `CoreService` a name of
/// `Service` there, and a rename of `CoreService` then gives it one more.
/// `as _` gives no name. A name two declared traits are renamed to in one
/// crate is a finding: the gate could not say which trait an impl under it
/// is of, and keeps the name for the trait that took it first.
struct RenameCollector<'a> {
    trait_names: &'a BTreeSet<&'a str>,
    aliases: &'a mut BTreeMap<String, String>,
    findings: &'a mut BTreeSet<String>,
    rel: String,
}

impl<'ast> Visit<'ast> for RenameCollector<'_> {
    fn visit_use_rename(&mut self, rename: &'ast syn::UseRename) {
        let written = rename.ident.to_string();
        let alias = rename.rename.to_string();
        if alias == "_" || self.trait_names.contains(alias.as_str()) {
            return;
        }
        let original = if self.trait_names.contains(written.as_str()) {
            written
        } else if let Some(known) = self.aliases.get(&written) {
            known.clone()
        } else {
            return;
        };
        match self.aliases.get(&alias) {
            Some(known) if known != &original => {
                self.findings.insert(format!(
                    "{}:{}: `{alias}` renames `{original}` here and `{known}` elsewhere in this \
                     crate: the gate cannot tell which trait an impl under that name is of",
                    self.rel,
                    rename.rename.span().start().line,
                ));
            }
            Some(_) => {}
            None => {
                self.aliases.insert(alias, original);
            }
        }
    }
}

/// Finds the impls of the declared traits wherever an item can stand, and
/// the macro bodies that spell one. A trait is matched by the last segment
/// of its path as written, under its own name or a name a rename of the
/// file's crate gave it.
struct ImplCollector<'a> {
    trait_names: &'a BTreeSet<&'a str>,
    aliases: &'a BTreeMap<String, String>,
    rel: &'a str,
    found: Vec<FoundImpl>,
    /// A macro body that spells an impl of a declared trait, and a
    /// `forward(..)` list the read cannot take apart.
    findings: Vec<String>,
}

impl<'ast> Visit<'ast> for ImplCollector<'_> {
    fn visit_item_impl(&mut self, item_impl: &'ast syn::ItemImpl) {
        if let Some((_, path, _)) = &item_impl.trait_
            && let Some(segment) = path.segments.last()
        {
            let written = segment.ident.to_string();
            let trait_name = if self.trait_names.contains(written.as_str()) {
                Some(written)
            } else {
                self.aliases.get(&written).cloned()
            };
            if let Some(trait_name) = trait_name {
                let target = type_text(&item_impl.self_ty);
                let line = item_impl.impl_token.span.start().line;
                let block = read_block(item_impl);
                if let Some(error) = &block.unreadable_list {
                    self.findings.push(format!(
                        "{}:{line}: the `forward(..)` list of `impl {trait_name} for {target}` \
                         does not read as method names separated by commas ({error}), and the \
                         gate gives the block no credit for it: correct the list",
                        self.rel,
                    ));
                }
                self.found.push(FoundImpl {
                    trait_name,
                    target,
                    file: self.rel.to_owned(),
                    line,
                    methods: block.defined,
                    form: block.form,
                    kept_default: block.kept_default,
                });
            }
        }
        syn::visit::visit_item_impl(self, item_impl);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // Copies of the two references: the names borrow from the scan, not
        // from this collector.
        let trait_names = self.trait_names;
        let aliases = self.aliases;
        let own = trait_names.iter().map(|name| (*name, *name));
        let renamed = aliases
            .iter()
            .map(|(alias, name)| (alias.as_str(), name.as_str()));
        let mut named: BTreeSet<&str> = BTreeSet::new();
        for (written, trait_name) in own.chain(renamed) {
            if !named.contains(trait_name) && tokens_hold_an_impl_of(mac.tokens.clone(), written) {
                named.insert(trait_name);
            }
        }
        for trait_name in named {
            self.findings.push(format!(
                "{}:{}: a macro body holds an impl of `{trait_name}`, which the gate cannot \
                 read: write the impl out",
                self.rel,
                mac.path
                    .segments
                    .first()
                    .map_or(1, |segment| segment.ident.span().start().line),
            ));
        }
        syn::visit::visit_macro(self, mac);
    }
}

/// What an impl block defines, read by the way it is written.
struct BlockReading {
    form: BlockForm,
    defined: BTreeSet<String>,
    kept_default: BTreeSet<String>,
    /// Why the block's `forward(..)` list could not be read, when it could
    /// not; the block then has no credit for the list.
    unreadable_list: Option<String>,
}

/// Reads an impl block as `whichever` documents a tool should read a
/// partial impl block from its source. A method written in full is the
/// block's own. In a block under `#[whichever::dispatch]`, a method without
/// a body that carries a mark (`syn` 2 leaves it verbatim) is forwarded when
/// the mark is `*` or a list of variants and kept at the trait's default
/// when it is `default`, and every name in the attribute's `forward(..)`
/// list is forwarded. A method the block does not show is defined only by
/// that list, so a block without one gets no credit for it.
fn read_block(item_impl: &syn::ItemImpl) -> BlockReading {
    let mut reading = BlockReading {
        form: BlockForm::Hand,
        defined: BTreeSet::new(),
        kept_default: BTreeSet::new(),
        unreadable_list: None,
    };
    let mut is_dispatch = false;
    let mut forward_list = false;
    for attr in item_impl
        .attrs
        .iter()
        .filter(|attr| is_whichever_dispatch(attr))
    {
        is_dispatch = true;
        match forwarded_names(attr) {
            Ok(Some(names)) => {
                forward_list = true;
                reading.defined.extend(names);
            }
            Ok(None) => {}
            Err(error) => {
                forward_list = true;
                reading.unreadable_list = Some(error);
            }
        }
    }
    if is_dispatch {
        reading.form = BlockForm::Dispatch { forward_list };
    }
    for impl_item in &item_impl.items {
        match impl_item {
            syn::ImplItem::Fn(method) => {
                reading.defined.insert(method.sig.ident.to_string());
            }
            syn::ImplItem::Verbatim(tokens) if is_dispatch => {
                let Ok(method) = syn::parse2::<syn::TraitItemFn>(tokens.clone()) else {
                    continue;
                };
                // The strip of test-only items does not see into verbatim
                // tokens.
                if method.attrs.iter().any(attr_requires_test) {
                    continue;
                }
                let name = method.sig.ident.to_string();
                match method.attrs.iter().find(|attr| is_mark(attr)) {
                    Some(mark) if mark_keeps_default(mark) => {
                        reading.kept_default.insert(name);
                    }
                    Some(_) => {
                        reading.defined.insert(name);
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
    reading
}

/// `whichever`'s attribute on an impl block, matched by its path as written:
/// `whichever::dispatch`, with or without a leading `::`. A bare `dispatch`
/// is not matched, since the name alone does not say whose attribute it is:
/// a block under one is read as written by hand.
fn is_whichever_dispatch(attr: &syn::Attribute) -> bool {
    let mut segments = attr.path().segments.iter();
    matches!(
        (segments.next(), segments.next(), segments.next()),
        (Some(first), Some(second), None)
            if first.ident == "whichever" && second.ident == "dispatch"
    )
}

/// A mark on a method of a `whichever` block, matched as `whichever` matches
/// one: by the last segment of its path, `dispatch`.
fn is_mark(attr: &syn::Attribute) -> bool {
    attr.path()
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "dispatch")
}

/// Whether a mark is `#[dispatch(default)]`; every other mark forwards.
fn mark_keeps_default(mark: &syn::Attribute) -> bool {
    mark.parse_args::<syn::Ident>()
        .is_ok_and(|word| word == "default")
}

/// The names in the `forward(..)` option of a block's attribute, `None`
/// when it has none. The option is an entry of the attribute's own list
/// that starts with `forward` and a parenthesized group; the other options
/// (overrides, `mismatch(..)`) are passed over. `Err` says why a list does
/// not read as names separated by commas.
fn forwarded_names(attr: &syn::Attribute) -> Result<Option<Vec<String>>, String> {
    use syn::parse::Parser;

    let syn::Meta::List(list) = &attr.meta else {
        return Ok(None);
    };
    let mut names: Option<Vec<String>> = None;
    let mut at_entry_start = true;
    let mut tokens = list.tokens.clone().into_iter().peekable();
    while let Some(token) = tokens.next() {
        if let proc_macro2::TokenTree::Punct(punct) = &token
            && punct.as_char() == ','
        {
            at_entry_start = true;
            continue;
        }
        if at_entry_start
            && let proc_macro2::TokenTree::Ident(ident) = &token
            && ident == "forward"
            && let Some(proc_macro2::TokenTree::Group(group)) = tokens.peek()
            && group.delimiter() == proc_macro2::Delimiter::Parenthesis
        {
            let entries =
                syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated
                    .parse2(group.stream())
                    .map_err(|error| error.to_string())?;
            names
                .get_or_insert_with(Vec::new)
                .extend(entries.iter().map(ToString::to_string));
        }
        at_entry_start = false;
    }
    Ok(names)
}

/// The self type as written, without whitespace: `Wrapper`,
/// `other_crate::Service<B>`.
fn type_text(ty: &syn::Type) -> String {
    ty.to_token_stream()
        .to_string()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// True when the tokens hold `impl`, then the trait's name, then `for`,
/// with no braced block between them, at any nesting depth.
fn tokens_hold_an_impl_of(tokens: proc_macro2::TokenStream, trait_name: &str) -> bool {
    // 0: nothing yet; 1: `impl` seen; 2: the trait's name seen after it.
    let mut stage = 0u8;
    for token in tokens {
        match token {
            proc_macro2::TokenTree::Ident(ident) => {
                if ident == "impl" {
                    stage = 1;
                } else if stage >= 1 && ident == trait_name {
                    stage = 2;
                } else if stage == 2 && ident == "for" {
                    return true;
                }
            }
            proc_macro2::TokenTree::Group(group) => {
                if tokens_hold_an_impl_of(group.stream(), trait_name) {
                    return true;
                }
                if group.delimiter() == proc_macro2::Delimiter::Brace {
                    stage = 0;
                }
            }
            proc_macro2::TokenTree::Punct(punct) => {
                if punct.as_char() == ';' {
                    stage = 0;
                }
            }
            proc_macro2::TokenTree::Literal(_) => {}
        }
    }
    false
}

/// Decides whether a module file is reached only through test-only `mod`
/// declarations. Fail closed: a file is test-only when at least one
/// declaration reaches it and every one of them is test-only, by its own
/// attributes, by an inline module around it, or because the file that
/// holds it is itself test-only.
#[derive(Default)]
struct ModuleTree {
    /// Files under the scan roots whose text holds a `#[path]` attribute:
    /// they can declare a module file from any directory.
    path_attr_files: Vec<PathBuf>,
    parsed: BTreeMap<PathBuf, Option<syn::File>>,
    verdicts: BTreeMap<PathBuf, bool>,
}

/// One `mod` declaration that names a given file.
struct Reach {
    declared_in: PathBuf,
    test_only: bool,
}

impl ModuleTree {
    fn test_only(&mut self, root: &Path, file: &Path, depth: usize) -> Result<bool> {
        if let Some(verdict) = self.verdicts.get(file) {
            return Ok(*verdict);
        }
        // A module tree deeper than this is not one the repository has; a
        // declaration cycle ends here as production.
        if depth > 64 {
            return Ok(false);
        }
        let reaches = self.reaches(root, file)?;
        let mut verdict = !reaches.is_empty();
        for reach in &reaches {
            if !reach.test_only && !self.test_only(root, &reach.declared_in, depth + 1)? {
                verdict = false;
                break;
            }
        }
        self.verdicts.insert(file.to_path_buf(), verdict);
        Ok(verdict)
    }

    /// Every declaration, in the files that can hold one, that names `file`.
    fn reaches(&mut self, root: &Path, file: &Path) -> Result<Vec<Reach>> {
        let Some((module_name, file_name)) = module_names(file) else {
            return Ok(Vec::new());
        };
        // A crate root is declared by its manifest, not by a `mod`.
        if matches!(file_name.as_str(), "lib.rs" | "main.rs") {
            return Ok(Vec::new());
        }
        let needle = format!("mod {module_name}");
        let mut candidates: Vec<PathBuf> = Vec::new();
        // The files of every directory from the file's own up to its crate.
        let mut dir = file.parent();
        while let Some(current) = dir {
            if current == root || !current.starts_with(root) {
                break;
            }
            for entry in
                fs::read_dir(current).with_context(|| format!("read dir {}", current.display()))?
            {
                let path = entry?.path();
                if path.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
                    candidates.push(path);
                }
            }
            if current.join("Cargo.toml").is_file() {
                break;
            }
            dir = current.parent();
        }
        candidates.extend(self.path_attr_files.iter().cloned());
        candidates.sort();
        candidates.dedup();

        let target = normalize(file);
        let mut reaches = Vec::new();
        for candidate in candidates {
            if candidate == file {
                continue;
            }
            if !self.parsed.contains_key(&candidate) {
                let source = fs::read_to_string(&candidate)
                    .with_context(|| format!("read {}", candidate.display()))?;
                // Parse only a file that can name the module: by a `mod`
                // of its name, or by a `#[path]` to its file. A file left
                // unparsed here is asked again for the next module.
                if !(source.contains(&needle)
                    || (source.contains("#[path") && source.contains(file_name.as_str())))
                {
                    continue;
                }
                // A file the gate cannot parse declares nothing it can use;
                // what it would have gated is read as production.
                self.parsed
                    .insert(candidate.clone(), syn::parse_file(&source).ok());
            }
            let Some(Some(parsed)) = self.parsed.get(&candidate) else {
                continue;
            };
            let mut inline = Vec::new();
            collect_reaches(
                &parsed.items,
                &candidate,
                &mut inline,
                false,
                &target,
                &mut reaches,
            );
        }
        Ok(reaches)
    }
}

/// The module name a file answers to and its file name: `x` for `x.rs`,
/// the directory's name for `mod.rs`.
fn module_names(file: &Path) -> Option<(String, String)> {
    let file_name = file.file_name()?.to_str()?.to_owned();
    let module_name = if file_name == "mod.rs" {
        file.parent()?.file_name()?.to_str()?.to_owned()
    } else {
        file.file_stem()?.to_str()?.to_owned()
    };
    Some((module_name, file_name))
}

/// Adds every `mod name;` of `items` that resolves to `target`. `inline` is
/// the chain of inline modules around the items; `inherited` is true once
/// one of them is test-only.
fn collect_reaches(
    items: &[syn::Item],
    declared_in: &Path,
    inline: &mut Vec<String>,
    inherited: bool,
    target: &Path,
    reaches: &mut Vec<Reach>,
) {
    for item in items {
        let syn::Item::Mod(module) = item else {
            continue;
        };
        let test_only = inherited || module.attrs.iter().any(attr_requires_test);
        match &module.content {
            Some((_, nested)) => {
                inline.push(module.ident.to_string());
                collect_reaches(nested, declared_in, inline, test_only, target, reaches);
                inline.pop();
            }
            None => {
                let named = declared_files(
                    declared_in,
                    inline,
                    &module.ident.to_string(),
                    path_attribute(&module.attrs).as_deref(),
                );
                if named.iter().any(|path| path == target) {
                    reaches.push(Reach {
                        declared_in: declared_in.to_path_buf(),
                        test_only,
                    });
                }
            }
        }
    }
}

/// The files a `mod name;` can name, by the language's rules: beside a
/// `mod.rs`, `lib.rs` or `main.rs`, in the directory named after any other
/// file, below the directories of the inline modules around it; a `#[path]`
/// replaces the file name, from the declaring file's directory when no
/// inline module surrounds the declaration.
fn declared_files(
    declared_in: &Path,
    inline: &[String],
    name: &str,
    path_attr: Option<&str>,
) -> Vec<PathBuf> {
    let Some(dir) = declared_in.parent() else {
        return Vec::new();
    };
    let file_name = declared_in
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut base = dir.to_path_buf();
    if !matches!(file_name, "mod.rs" | "lib.rs" | "main.rs")
        && let Some(stem) = declared_in.file_stem()
    {
        base.push(stem);
    }
    for module in inline {
        base.push(module);
    }
    match path_attr {
        Some(path) if inline.is_empty() => vec![normalize(&dir.join(path))],
        Some(path) => vec![normalize(&base.join(path))],
        None => vec![
            normalize(&base.join(format!("{name}.rs"))),
            normalize(&base.join(name).join("mod.rs")),
        ],
    }
}

/// The value of a `#[path = "..."]` attribute.
fn path_attribute(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("path") {
            return None;
        }
        match &attr.meta {
            syn::Meta::NameValue(name_value) => match &name_value.value {
                syn::Expr::Lit(literal) => match &literal.lit {
                    syn::Lit::Str(value) => Some(value.value()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    })
}

/// Lexical normalization: `.` and `..` resolved without the file system.
fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Holds the claim of every type declared `unused`: production code of its
/// crate names it only in its own definition and impls. Returns one line
/// per such type, with its reason, for the run to print.
fn unused_type_lines(
    root: &Path,
    declaration: &Declaration,
    findings: &mut Vec<String>,
) -> Result<Vec<String>> {
    let mut types: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for entry in &declaration.impls {
        if entry.role == Role::Unused {
            types
                .entry((entry.target.as_str(), entry.file.as_str()))
                .or_insert(entry.reason.as_deref().unwrap_or_default().trim());
        }
    }
    let mut lines = Vec::new();
    for ((target, file), reason) in types {
        lines.push(format!(
            "wrapper-forwarding gate: no production code constructs `{target}` ({file}), by a \
             read of its crate: {reason}"
        ));
        let type_name = target
            .rsplit("::")
            .next()
            .unwrap_or(target)
            .split('<')
            .next()
            .unwrap_or(target);
        // The crate's source directory: the declared path up to its `src`.
        let mut crate_src = PathBuf::new();
        let mut has_src = false;
        for component in Path::new(file).components() {
            crate_src.push(component);
            if component.as_os_str() == "src" {
                has_src = true;
                break;
            }
        }
        if !has_src {
            findings.push(format!(
                "{DECLARATION_FILE}: unused type {target} names the file {file}, which is under \
                 no `src` directory: the gate cannot read its crate"
            ));
            continue;
        }
        let crate_src = root.join(crate_src);
        if !crate_src.is_dir() {
            continue;
        }
        let mut modules = ModuleTree::default();
        let files = production_files(&crate_src)?;
        for path in &files {
            let source =
                fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
            if source.contains("#[path") {
                modules.path_attr_files.push(path.clone());
            }
        }
        for path in &files {
            let source =
                fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
            if !source.contains(type_name) {
                continue;
            }
            let rel = relative(root, path);
            let mut parsed = syn::parse_file(&source)
                .with_context(|| format!("wrapper-forwarding gate cannot parse {rel}"))?;
            strip_test_only_items(&mut parsed.items);
            let mut mentions = Vec::new();
            collect_mentions(&parsed.items, type_name, &mut mentions);
            if mentions.is_empty() || modules.test_only(root, path, 0)? {
                continue;
            }
            for line in mentions {
                findings.push(format!(
                    "{rel}:{line}: production code names `{type_name}`, which \
                     {DECLARATION_FILE} declares as constructed by no production code: \
                     declare its impls as wrappers"
                ));
            }
        }
    }
    Ok(lines)
}

/// The lines where `type_name` is named outside its own struct item and
/// the impl blocks for it.
fn collect_mentions(items: &[syn::Item], type_name: &str, lines: &mut Vec<usize>) {
    for item in items {
        match item {
            syn::Item::Struct(item_struct) if item_struct.ident == type_name => {}
            syn::Item::Impl(item_impl) if type_ends_in(&item_impl.self_ty, type_name) => {}
            syn::Item::Mod(module) if module.content.is_some() => {
                if let Some((_, nested)) = &module.content {
                    collect_mentions(nested, type_name, lines);
                }
            }
            other => ident_lines(other.to_token_stream(), type_name, lines),
        }
    }
}

fn type_ends_in(ty: &syn::Type, type_name: &str) -> bool {
    match ty {
        syn::Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == type_name),
        syn::Type::Group(group) => type_ends_in(&group.elem, type_name),
        syn::Type::Paren(paren) => type_ends_in(&paren.elem, type_name),
        _ => false,
    }
}

fn ident_lines(tokens: proc_macro2::TokenStream, name: &str, lines: &mut Vec<usize>) {
    for token in tokens {
        match token {
            proc_macro2::TokenTree::Ident(ident) if ident == name => {
                lines.push(ident.span().start().line);
            }
            proc_macro2::TokenTree::Group(group) => ident_lines(group.stream(), name, lines),
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    const SERVICE_TRAIT: &str = r"
pub trait Service {
    fn required(&self) -> u8;
    fn provided(&self) -> u8 {
        0
    }
    fn refused(&self) -> Result<u8, ()> {
        Err(())
    }
    #[cfg(test)]
    fn for_tests(&self) {}
}
";

    const BASE_IMPL: &str = r"
pub struct Real;
impl crate::service::Service for Real {
    fn required(&self) -> u8 { 7 }
    fn provided(&self) -> u8 { 8 }
    fn refused(&self) -> Result<u8, ()> { Ok(9) }
}
";

    const DECLARATION_HEAD: &str = r#"
scan_roots = ["crates"]

[[trait]]
name = "Service"
file = "crates/demo/src/service.rs"
min_methods = 4

[[impl]]
trait = "Service"
target = "Real"
file = "crates/demo/src/real.rs"
role = "base"
reason = "the service itself"
"#;

    const FULL_WRAPPER: &str = r"
pub struct Wrapper { inner: crate::real::Real }
impl crate::service::Service for Wrapper {
    fn required(&self) -> u8 { self.inner.required() }
    fn provided(&self) -> u8 { self.inner.provided() }
    fn refused(&self) -> Result<u8, ()> { self.inner.refused() }
}
";

    const WRAPPER_DECLARATION: &str = r#"
[[impl]]
trait = "Service"
target = "Wrapper"
file = "crates/demo/src/wrapper.rs"
role = "wrapper"
"#;

    fn check(files: &[(&str, &str)], declaration: &str) -> WrapperForwardingReport {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let mut all = vec![
            (
                "crates/demo/src/lib.rs",
                "pub mod real;\npub mod service;\npub mod wrapper;\n",
            ),
            ("crates/demo/src/service.rs", SERVICE_TRAIT),
            ("crates/demo/src/real.rs", BASE_IMPL),
        ];
        for (path, source) in files {
            all.retain(|(known, _)| known != path);
            all.push((*path, *source));
        }
        for (path, source) in all {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(&path, source).expect("write");
        }
        let declaration: Declaration = toml::from_str(declaration).expect("declaration");
        check_declaration(root, &declaration).expect("check")
    }

    fn joined(report: &WrapperForwardingReport) -> String {
        report.findings.join("\n")
    }

    #[test]
    fn gate_is_clean_on_the_current_tree() {
        let root = crate::public_contracts::repo_root().expect("repo root");
        let report = check_wrapper_forwarding(&root).expect("check");
        assert!(
            report.findings.is_empty(),
            "wrapper-forwarding gate found:\n{}",
            joined(&report)
        );
        // Not vacuous: the declared set is read and holds wrappers. The two
        // declared impls of the comms runtime trait are written under a
        // renamed import: a read that did not follow the rename would report
        // both as declared and not found.
        assert!(report.traits >= 6, "{}", report.clean_line());
        assert!(report.wrapper_impls >= 15, "{}", report.clean_line());
        assert!(report.base_impls >= 1, "{}", report.clean_line());
    }

    #[test]
    fn a_wrapper_that_names_every_method_is_clean() {
        let report = check(
            &[("crates/demo/src/wrapper.rs", FULL_WRAPPER)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));
        assert_eq!(
            (report.traits, report.wrapper_impls, report.base_impls),
            (1, 1, 1)
        );
    }

    #[test]
    fn a_wrapper_that_forgets_a_provided_method_is_red() {
        let forgetful = FULL_WRAPPER.replace(
            "    fn refused(&self) -> Result<u8, ()> { self.inner.refused() }\n",
            "",
        );
        let report = check(
            &[("crates/demo/src/wrapper.rs", &forgetful)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with("crates/demo/src/wrapper.rs:3: wrapper `impl Service for Wrapper` does not define `refused` (a provided method"),
            "{}",
            joined(&report)
        );

        // The same wrapper with the method listed and reasoned is clean, and
        // the line is counted.
        let listed = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"refused\", reason = \"{INHERITED_REASON}\", note = \"first read: no caller found\" }},\n]\n"
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &forgetful)], &listed);
        assert!(report.findings.is_empty(), "{}", joined(&report));
        assert_eq!((report.keeps_default_lines, report.inherited_lines), (1, 1));
    }

    #[test]
    fn an_undeclared_impl_is_red_and_so_is_a_declared_one_that_is_gone() {
        let report = check(
            &[("crates/demo/src/wrapper.rs", FULL_WRAPPER)],
            DECLARATION_HEAD,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("`impl Service for Wrapper` is not declared"),
            "{}",
            joined(&report)
        );

        let report = check(
            &[("crates/demo/src/wrapper.rs", "pub struct Wrapper;\n")],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("declared `impl Service for Wrapper` was not found"),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn a_keeps_default_line_that_outlived_its_cause_is_red() {
        // The impl defines the method now.
        let listed = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"refused\", reason = \"judged\" }},\n]\n"
        );
        let report = check(&[("crates/demo/src/wrapper.rs", FULL_WRAPPER)], &listed);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("`refused`"),
            "{}",
            joined(&report)
        );
        assert!(
            report.findings[0].contains("is stale"),
            "{}",
            joined(&report)
        );

        // The trait no longer has the method.
        let gone = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"retired\", reason = \"judged\" }},\n]\n"
        );
        let report = check(&[("crates/demo/src/wrapper.rs", FULL_WRAPPER)], &gone);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("names a method the trait does not have"),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn a_line_resting_on_the_held_implementor_holds_while_that_one_keeps_the_default() {
        let quiet_base =
            BASE_IMPL.replace("    fn refused(&self) -> Result<u8, ()> { Ok(9) }\n", "");
        let forgetful = FULL_WRAPPER.replace(
            "    fn refused(&self) -> Result<u8, ()> { self.inner.refused() }\n",
            "",
        );
        let listed = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"refused\", reason = \"the service it holds keeps it at the default too\", also_default_in = \"Real\" }},\n]\n"
        );

        // The held service keeps the method at the default, and so may the
        // wrapper: a forward would answer the same.
        let report = check(
            &[
                ("crates/demo/src/real.rs", &quiet_base),
                ("crates/demo/src/wrapper.rs", &forgetful),
            ],
            &listed,
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));
        assert_eq!(report.keeps_default_lines, 1);

        // The held service defines the method: the wrapper's default answers
        // something else now, and the line is red at that impl.
        let report = check(&[("crates/demo/src/wrapper.rs", &forgetful)], &listed);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/real.rs:3: `impl Service for Real` defines `refused`"
            ),
            "{}",
            joined(&report)
        );
        assert!(
            report.findings[0].contains("keeps_default line of `impl Service for Wrapper`"),
            "{}",
            joined(&report)
        );

        // A name no production impl carries, and the wrapper's own name.
        for (held, wanted) in [
            (
                "Gone",
                "no production impl of the trait for that type was read",
            ),
            ("Wrapper", "names the wrapper itself under also_default_in"),
        ] {
            let renamed = listed.replace(
                "also_default_in = \"Real\"",
                &format!("also_default_in = \"{held}\""),
            );
            let report = check(
                &[
                    ("crates/demo/src/real.rs", &quiet_base),
                    ("crates/demo/src/wrapper.rs", &forgetful),
                ],
                &renamed,
            );
            assert_eq!(report.findings.len(), 1, "{}", joined(&report));
            assert!(report.findings[0].contains(wanted), "{}", joined(&report));
        }
    }

    #[test]
    fn a_test_only_trait_method_is_never_required_and_cannot_be_listed() {
        // FULL_WRAPPER does not define `for_tests`, and is clean above. A
        // line for it is refused: it would outlive any judgment.
        let listed = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"for_tests\", reason = \"judged\" }},\n]\n"
        );
        let report = check(&[("crates/demo/src/wrapper.rs", FULL_WRAPPER)], &listed);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("names a test-only method"),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn impls_in_test_modules_and_test_only_files_are_not_read() {
        let with_doubles = format!(
            "{FULL_WRAPPER}
#[cfg(test)]
mod tests {{
    struct Double;
    impl crate::service::Service for Double {{
        fn required(&self) -> u8 {{ 0 }}
    }}
}}
"
        );
        let double_file = "pub struct FileDouble;\nimpl crate::service::Service for FileDouble {\n    fn required(&self) -> u8 { 0 }\n}\n";
        let report = check(
            &[
                ("crates/demo/src/wrapper.rs", &with_doubles),
                (
                    "crates/demo/src/lib.rs",
                    "pub mod real;\npub mod service;\npub mod wrapper;\n#[cfg(test)]\nmod doubles;\nmod nested;\n",
                ),
                ("crates/demo/src/doubles.rs", double_file),
                // Test-only by the module above it, two levels up.
                (
                    "crates/demo/src/nested/mod.rs",
                    "#[cfg(all(test, unix))]\nmod inner;\n",
                ),
                ("crates/demo/src/nested/inner/mod.rs", "mod deep;\n"),
                ("crates/demo/src/nested/inner/deep.rs", double_file),
                // Skipped by its name and by its directory.
                ("crates/demo/src/wrapper_tests.rs", double_file),
                ("crates/demo/tests/double.rs", double_file),
            ],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));

        // The same file declared without the attribute is production, and
        // `any(test, ...)` compiles outside tests: both are read.
        let report = check(
            &[
                ("crates/demo/src/wrapper.rs", FULL_WRAPPER),
                (
                    "crates/demo/src/lib.rs",
                    "pub mod real;\npub mod service;\npub mod wrapper;\nmod doubles;\n#[cfg(any(test, feature = \"test-support\"))]\nmod support;\n",
                ),
                ("crates/demo/src/doubles.rs", double_file),
                ("crates/demo/src/support.rs", double_file),
            ],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 2, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/doubles.rs:2: `impl Service for FileDouble` is not declared"
            ),
            "{}",
            joined(&report)
        );
        assert!(
            report.findings[1].starts_with(
                "crates/demo/src/support.rs:2: `impl Service for FileDouble` is not declared"
            ),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn an_impl_header_broken_over_lines_is_found() {
        let broken = r"
pub struct Wrapper<B> { inner: B }
impl<B>
    crate::service::Service
    for other_crate::Wrapper<B>
where
    B: crate::service::Service,
{
    fn required(&self) -> u8 { self.inner.required() }
    fn provided(&self) -> u8 { self.inner.provided() }
}
";
        let declaration = format!(
            "{DECLARATION_HEAD}{}",
            WRAPPER_DECLARATION.replace("\"Wrapper\"", "\"other_crate::Wrapper<B>\"")
        );
        let report = check(&[("crates/demo/src/wrapper.rs", broken)], &declaration);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with("crates/demo/src/wrapper.rs:3: wrapper `impl Service for other_crate::Wrapper<B>` does not define `refused`"),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn a_trait_read_below_its_minimum_is_red() {
        let declaration = format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}")
            .replace("min_methods = 4", "min_methods = 5");
        let report = check(
            &[("crates/demo/src/wrapper.rs", FULL_WRAPPER)],
            &declaration,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains(
                "read only 4 method(s) of `trait Service`, fewer than the declared minimum 5"
            ),
            "{}",
            joined(&report)
        );
        assert_eq!(report.traits, 0);
    }

    #[test]
    fn an_impl_inside_a_macro_definition_is_red() {
        let with_macro = format!(
            "{FULL_WRAPPER}
macro_rules! forward_service {{
    ($name:ident) => {{
        impl crate::service::Service for $name {{
            fn required(&self) -> u8 {{ 0 }}
        }}
    }};
}}
// A mention that is no impl header stays quiet.
macro_rules! mention {{
    () => {{
        fn takes(_: impl Fn(), service: &dyn Service) {{ for _ in 0..1 {{}} }}
    }};
}}
"
        );
        let report = check(
            &[("crates/demo/src/wrapper.rs", &with_macro)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("a macro body holds an impl of `Service`"),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn the_declaration_file_is_checked_before_the_source() {
        let declaration = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"refused\", reason = \" \", note = \"\" }},\n  {{ method = \"refused\", reason = \"twice\" }},\n]\n\n[[impl]]\ntrait = \"Unknown\"\ntarget = \"Real\"\nfile = \"crates/demo/src/real.rs\"\nrole = \"base\"\n"
        );
        let forgetful = FULL_WRAPPER.replace(
            "    fn refused(&self) -> Result<u8, ()> { self.inner.refused() }\n",
            "",
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &forgetful)], &declaration);
        let text = joined(&report);
        assert!(text.contains("has no reason"), "{text}");
        assert!(text.contains("has an empty note"), "{text}");
        assert!(text.contains("is written more than once"), "{text}");
        assert!(
            text.contains("names a trait the file does not declare"),
            "{text}"
        );
        assert!(
            text.contains("needs the reason it is not a wrapper"),
            "{text}"
        );
    }

    #[test]
    fn an_impl_inside_a_function_body_or_a_block_is_found() {
        let nested = format!(
            "{FULL_WRAPPER}
pub fn build() -> u8 {{
    struct Local;
    impl crate::service::Service for Local {{
        fn required(&self) -> u8 {{ 0 }}
    }}
    const _: () = {{
        struct InABlock;
        impl crate::service::Service for InABlock {{
            fn required(&self) -> u8 {{ 0 }}
        }}
    }};
    0
}}
"
        );
        let report = check(
            &[("crates/demo/src/wrapper.rs", &nested)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 2, "{}", joined(&report));
        assert!(
            report.findings[0].contains("`impl Service for InABlock` is not declared")
                || report.findings[1].contains("`impl Service for InABlock` is not declared"),
            "{}",
            joined(&report)
        );
        assert!(
            report.findings[0].contains("`impl Service for Local` is not declared")
                || report.findings[1].contains("`impl Service for Local` is not declared"),
            "{}",
            joined(&report)
        );
    }

    const UNUSED_DECLARATION: &str = r#"
[[impl]]
trait = "Service"
target = "Wrapper"
file = "crates/demo/src/wrapper.rs"
role = "unused"
reason = "only this crate's tests construct it"
"#;

    #[test]
    fn a_type_declared_unused_is_held_to_it_by_a_read_of_its_crate() {
        // The forgetful wrapper is not checked for its methods while nothing
        // in production names it; its tests may.
        let forgetful = format!(
            "{}
impl Wrapper {{
    fn new(inner: crate::real::Real) -> Self {{ Self {{ inner }} }}
}}
#[cfg(test)]
mod tests {{
    fn built() -> super::Wrapper {{ super::Wrapper::new(crate::real::Real) }}
}}
",
            FULL_WRAPPER.replace(
                "    fn refused(&self) -> Result<u8, ()> { self.inner.refused() }\n",
                "",
            )
        );
        let declaration = format!("{DECLARATION_HEAD}{UNUSED_DECLARATION}");
        let report = check(&[("crates/demo/src/wrapper.rs", &forgetful)], &declaration);
        assert!(report.findings.is_empty(), "{}", joined(&report));
        assert_eq!(
            (report.wrapper_impls, report.base_impls, report.unused_impls),
            (0, 1, 1)
        );
        assert_eq!(report.unused_types.len(), 1, "{:?}", report.unused_types);
        assert!(
            report.unused_types[0].contains("`Wrapper` (crates/demo/src/wrapper.rs)")
                && report.unused_types[0].ends_with("only this crate's tests construct it"),
            "{:?}",
            report.unused_types
        );

        // A shipped path that names it, in its own file or in another file
        // of the crate, fails the gate.
        let constructed_here = format!(
            "{forgetful}\npub fn shipped() -> Wrapper {{ Wrapper::new(crate::real::Real) }}\n"
        );
        let report = check(
            &[("crates/demo/src/wrapper.rs", &constructed_here)],
            &declaration,
        );
        assert!(!report.findings.is_empty(), "{}", joined(&report));
        assert!(
            report
                .findings
                .iter()
                .all(|finding| finding.starts_with("crates/demo/src/wrapper.rs:")
                    && finding.contains("production code names `Wrapper`")),
            "{}",
            joined(&report)
        );

        let report = check(
            &[
                ("crates/demo/src/wrapper.rs", &forgetful),
                (
                    "crates/demo/src/lib.rs",
                    "pub mod real;\npub mod service;\npub mod wrapper;\npub mod host;\n",
                ),
                (
                    "crates/demo/src/host.rs",
                    "pub fn shipped(inner: crate::real::Real) -> u8 {\n    let _ = crate::wrapper::Wrapper::new(inner);\n    0\n}\n",
                ),
            ],
            &declaration,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0]
                .starts_with("crates/demo/src/host.rs:2: production code names `Wrapper`"),
            "{}",
            joined(&report)
        );

        // And it needs its reason.
        let report = check(
            &[("crates/demo/src/wrapper.rs", &forgetful)],
            &declaration.replace("reason = \"only this crate's tests construct it\"\n", ""),
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("unused `impl Service for Wrapper` needs the reason"),
            "{}",
            joined(&report)
        );
    }

    const FILE_DOUBLE: &str = "pub struct FileDouble;\nimpl crate::service::Service for FileDouble {\n    fn required(&self) -> u8 { 0 }\n}\n";

    /// `doubles.rs` holds an undeclared impl. The files given decide which
    /// declarations reach it; the gate must report the impl exactly when one
    /// of them compiles outside tests.
    fn double_findings(case_files: &[(&str, &str)]) -> Vec<String> {
        let mut files = vec![
            ("crates/demo/src/wrapper.rs", FULL_WRAPPER),
            ("crates/demo/src/doubles.rs", FILE_DOUBLE),
        ];
        files.extend_from_slice(case_files);
        check(&files, &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}")).findings
    }

    fn assert_double_is_production(findings: &[String]) {
        assert_eq!(findings.len(), 1, "{}", findings.join("\n"));
        assert!(
            findings[0].starts_with(
                "crates/demo/src/doubles.rs:2: `impl Service for FileDouble` is not declared"
            ),
            "{}",
            findings.join("\n")
        );
    }

    #[test]
    fn a_file_one_crate_root_declares_for_tests_and_the_other_for_production_is_production() {
        assert_double_is_production(&double_findings(&[
            (
                "crates/demo/src/lib.rs",
                "pub mod real;\npub mod service;\npub mod wrapper;\n#[cfg(test)]\nmod doubles;\n",
            ),
            ("crates/demo/src/main.rs", "mod doubles;\nfn main() {}\n"),
        ]));
    }

    #[test]
    fn a_file_declared_under_cfg_test_and_under_cfg_not_test_is_production() {
        assert_double_is_production(&double_findings(&[(
            "crates/demo/src/lib.rs",
            "pub mod real;\npub mod service;\npub mod wrapper;\n#[cfg(test)]\nmod doubles;\n#[cfg(not(test))]\nmod doubles;\n",
        )]));
    }

    #[test]
    fn a_same_named_module_inside_an_inline_test_module_does_not_exempt_the_real_file() {
        // `mod doubles;` inside `mod checks { }` names `checks/doubles.rs`,
        // another file.
        assert_double_is_production(&double_findings(&[(
            "crates/demo/src/lib.rs",
            "pub mod real;\npub mod service;\npub mod wrapper;\n#[cfg(test)]\nmod checks {\n    mod doubles;\n}\nmod doubles;\n",
        )]));
    }

    #[test]
    fn a_file_every_declaration_gates_for_tests_stays_exempt() {
        // Both crate roots gate it.
        let findings = double_findings(&[
            (
                "crates/demo/src/lib.rs",
                "pub mod real;\npub mod service;\npub mod wrapper;\n#[cfg(test)]\nmod doubles;\n",
            ),
            (
                "crates/demo/src/main.rs",
                "#[cfg(test)]\nmod doubles;\nfn main() {}\n",
            ),
        ]);
        assert!(findings.is_empty(), "{}", findings.join("\n"));

        // The file an inline test module's declaration does name is test-only,
        // and a `#[path]` that points a test-only module at a file is followed.
        let report = check(
            &[
                ("crates/demo/src/wrapper.rs", FULL_WRAPPER),
                (
                    "crates/demo/src/lib.rs",
                    "pub mod real;\npub mod service;\npub mod wrapper;\n#[cfg(test)]\nmod checks {\n    mod doubles;\n}\n#[cfg(test)]\n#[path = \"elsewhere/moved.rs\"]\nmod moved;\n",
                ),
                ("crates/demo/src/checks/doubles.rs", FILE_DOUBLE),
                ("crates/demo/src/elsewhere/moved.rs", FILE_DOUBLE),
            ],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));
    }

    const RENAMED_WRAPPER: &str = r"
use crate::service::Service as RenamedService;
pub struct Wrapper { inner: crate::real::Real }
impl RenamedService for Wrapper {
    fn required(&self) -> u8 { self.inner.required() }
    fn provided(&self) -> u8 { self.inner.provided() }
}
";

    /// The production impl of a trait is often written under the name the
    /// file imports the trait by. The impl is read under the trait's own
    /// name: it must be declared, and a wrapper is held to every method.
    #[test]
    fn an_impl_through_a_renamed_import_is_read_as_an_impl_of_the_trait() {
        let report = check(
            &[("crates/demo/src/wrapper.rs", RENAMED_WRAPPER)],
            DECLARATION_HEAD,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:4: `impl Service for Wrapper` is not declared"
            ),
            "{}",
            joined(&report)
        );

        let report = check(
            &[("crates/demo/src/wrapper.rs", RENAMED_WRAPPER)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:4: wrapper `impl Service for Wrapper` does not define `refused`"
            ),
            "{}",
            joined(&report)
        );
    }

    /// The rename can stand in another file of the same crate (a parent
    /// module's `use`, taken by `use super::*`), in a group, and in a file
    /// that never spells the trait's own name.
    #[test]
    fn a_rename_made_in_another_file_is_followed() {
        let report = check(
            &[
                (
                    "crates/demo/src/lib.rs",
                    "pub mod real;\npub mod service;\npub mod wrapper;\nuse crate::service::{Service as Svc};\n",
                ),
                (
                    "crates/demo/src/wrapper.rs",
                    "use super::*;\npub struct Wrapper { inner: crate::real::Real }\nimpl Svc for Wrapper {\n    fn required(&self) -> u8 { self.inner.required() }\n}\n",
                ),
            ],
            DECLARATION_HEAD,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:3: `impl Service for Wrapper` is not declared"
            ),
            "{}",
            joined(&report)
        );
    }

    /// A rename of a name the trait already has gives it that name too: a
    /// chain of renames is followed to its end, into a file that spells
    /// neither the trait's own name nor its first other name, whatever the
    /// order the renames are written in. A rename of a name to itself and a
    /// ring of renames end.
    #[test]
    fn a_rename_of_a_renamed_name_is_followed_to_its_end() {
        const RENAMING_ROOT: &str = "pub mod real;\npub mod service;\npub mod wrapper;\nuse crate::service::Service as Svc;\n";
        let report = check(
            &[
                ("crates/demo/src/lib.rs", RENAMING_ROOT),
                (
                    "crates/demo/src/wrapper.rs",
                    "use crate::Svc as Again;\npub struct Wrapper { inner: crate::real::Real }\nimpl Again for Wrapper {\n    fn required(&self) -> u8 { self.inner.required() }\n}\n",
                ),
            ],
            DECLARATION_HEAD,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:3: `impl Service for Wrapper` is not declared"
            ),
            "{}",
            joined(&report)
        );

        let report = check(
            &[
                ("crates/demo/src/lib.rs", RENAMING_ROOT),
                (
                    "crates/demo/src/wrapper.rs",
                    "use crate::Mid as Last;\nuse crate::Svc as Mid;\nuse crate::Last as Svc;\nuse crate::Last as Last;\npub struct Wrapper { inner: crate::real::Real }\nimpl Last for Wrapper {\n    fn required(&self) -> u8 { self.inner.required() }\n}\n",
                ),
            ],
            DECLARATION_HEAD,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:6: `impl Service for Wrapper` is not declared"
            ),
            "{}",
            joined(&report)
        );
    }

    /// A rename names the trait in the crate that makes it, and in no other:
    /// another crate's own trait of that name is not the declared trait, and
    /// an impl of it is no finding. The crate is told by its `src` directory
    /// where it has no manifest, and by the nearest manifest above the file
    /// where there is one: a crate nested under another's `src` is its own.
    #[test]
    fn a_rename_in_one_crate_names_nothing_in_another_crate() {
        const RENAMING_ROOT: &str = "pub mod real;\npub mod service;\npub mod wrapper;\nuse crate::service::Service as Svc;\n";
        const OTHER_CRATE: &str = "pub trait Svc {\n    fn own(&self) -> u8;\n}\npub struct Thing;\nimpl Svc for Thing {\n    fn own(&self) -> u8 { 1 }\n}\n";
        let report = check(
            &[
                ("crates/demo/src/lib.rs", RENAMING_ROOT),
                ("crates/demo/src/wrapper.rs", "pub struct Unrelated;\n"),
                ("crates/other/src/lib.rs", OTHER_CRATE),
            ],
            DECLARATION_HEAD,
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));

        let report = check(
            &[
                ("crates/demo/src/lib.rs", RENAMING_ROOT),
                ("crates/demo/src/wrapper.rs", "pub struct Unrelated;\n"),
                (
                    "crates/demo/src/nested/Cargo.toml",
                    "[package]\nname = \"nested\"\n",
                ),
                ("crates/demo/src/nested/lib.rs", OTHER_CRATE),
            ],
            DECLARATION_HEAD,
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));
    }

    /// One name given to two declared traits cannot be told apart in an impl
    /// head: the gate says so. The name stays with the trait that took it
    /// first.
    #[test]
    fn a_name_that_renames_two_declared_traits_is_a_finding() {
        let declaration = format!(
            "{DECLARATION_HEAD}\n[[trait]]\nname = \"Other\"\nfile = \"crates/demo/src/other.rs\"\nmin_methods = 1\n"
        );
        let report = check(
            &[
                (
                    "crates/demo/src/lib.rs",
                    "pub mod other;\npub mod real;\npub mod service;\npub mod wrapper;\n",
                ),
                (
                    "crates/demo/src/other.rs",
                    "pub trait Other {\n    fn other(&self) -> u8 { 0 }\n}\nuse crate::service::Service as Shared;\n",
                ),
                (
                    "crates/demo/src/wrapper.rs",
                    "use crate::other::Other as Shared;\n",
                ),
            ],
            &declaration,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:1: `Shared` renames `Other` here and `Service` elsewhere"
            ),
            "{}",
            joined(&report)
        );
    }

    /// A macro body that spells the impl under the renamed import fails the
    /// gate like one that spells the trait's own name; `as _` names nothing.
    #[test]
    fn a_renamed_import_is_followed_into_macro_bodies_and_underscore_is_no_name() {
        let report = check(
            &[(
                "crates/demo/src/wrapper.rs",
                "use crate::service::Service as RenamedService;\nmacro_rules! wrap {\n    ($t:ty) => {\n        impl RenamedService for $t {\n            fn required(&self) -> u8 { 1 }\n        }\n    };\n}\n",
            )],
            DECLARATION_HEAD,
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("a macro body holds an impl of `Service`"),
            "{}",
            joined(&report)
        );

        let report = check(
            &[(
                "crates/demo/src/wrapper.rs",
                "use crate::service::Service as _;\npub struct Wrapper;\n",
            )],
            DECLARATION_HEAD,
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));
    }

    /// A wrapper written as a `whichever` partial impl block: the attribute
    /// forwards what its `forward(..)` list names, and the block writes the
    /// one method it answers itself.
    const DISPATCH_WRAPPER: &str = r"
#[whichever::dispatch]
pub struct Wrapper {
    #[dispatch(deref)]
    inner: crate::real::Real,
}
#[whichever::dispatch(forward(required, provided))]
impl crate::service::Service for Wrapper {
    fn refused(&self) -> Result<u8, ()> { self.inner.refused().map(|value| value + 1) }
}
";

    const WRITTEN_REFUSED: &str =
        "    fn refused(&self) -> Result<u8, ()> { self.inner.refused().map(|value| value + 1) }\n";

    #[test]
    fn a_whichever_block_that_accounts_for_every_method_is_clean() {
        let declaration = format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}");
        let report = check(
            &[("crates/demo/src/wrapper.rs", DISPATCH_WRAPPER)],
            &declaration,
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));
        assert_eq!((report.wrapper_impls, report.keeps_default_lines), (1, 0));

        // The list is read among the attribute's other options, over lines,
        // past comments and a trailing comma, under a leading `::`, and
        // below another attribute.
        let spelled = DISPATCH_WRAPPER.replace(
            "#[whichever::dispatch(forward(required, provided))]\n",
            "#[async_trait::async_trait]\n#[::whichever::dispatch(mismatch(same = false), forward(\n    // Handed on as they are.\n    required,\n    provided,\n))]\n",
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &spelled)], &declaration);
        assert!(report.findings.is_empty(), "{}", joined(&report));
    }

    #[test]
    fn a_method_a_whichever_block_neither_lists_writes_nor_marks_is_red() {
        let declaration = format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}");
        let short = DISPATCH_WRAPPER.replace("forward(required, provided)", "forward(required)");
        let report = check(&[("crates/demo/src/wrapper.rs", &short)], &declaration);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:8: wrapper `impl Service for Wrapper` does not define \
                 `provided` (a provided method: the trait's default answers): the \
                 `#[whichever::dispatch(forward(..))]` block does not list, write or mark it; \
                 list it in `forward(..)` to forward it as it is"
            ),
            "{}",
            joined(&report)
        );

        // A list the read cannot take apart gives the block no credit, and
        // the gate says so.
        let garbled =
            DISPATCH_WRAPPER.replace("forward(required, provided)", "forward(required provided)");
        let report = check(&[("crates/demo/src/wrapper.rs", &garbled)], &declaration);
        assert_eq!(report.findings.len(), 3, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:8: the `forward(..)` list of `impl Service for \
                 Wrapper` does not read as method names separated by commas"
            ),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn a_default_mark_needs_its_keeps_default_line_and_the_line_needs_the_mark() {
        let marked = DISPATCH_WRAPPER.replace(
            WRITTEN_REFUSED,
            "    #[dispatch(default)]\n    fn refused(&self) -> Result<u8, ()>;\n",
        );
        // The mark keeps the trait's default: the method is not defined, and
        // the declaration file names it with the reason.
        let report = check(
            &[("crates/demo/src/wrapper.rs", &marked)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:8: wrapper `impl Service for Wrapper` does not define \
                 `refused`: the block marks it `#[dispatch(default)]`, which keeps the trait's \
                 default: list it under keeps_default"
            ),
            "{}",
            joined(&report)
        );

        let listed = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"refused\", reason = \"a retry would repeat the side effect\" }},\n]\n"
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &marked)], &listed);
        assert!(report.findings.is_empty(), "{}", joined(&report));
        assert_eq!(report.keeps_default_lines, 1);

        // The line without the mark: such a block keeps a default only by
        // the mark, and forwards the method it does not show.
        let unmarked = r"
#[whichever::dispatch]
pub struct Wrapper {
    #[dispatch(deref)]
    inner: crate::real::Real,
}
#[whichever::dispatch]
impl crate::service::Service for Wrapper {
    fn required(&self) -> u8 { self.inner.required() }
    fn provided(&self) -> u8 { self.inner.provided() }
}
";
        let report = check(&[("crates/demo/src/wrapper.rs", unmarked)], &listed);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "ci/trait-wrapper-forwarding.toml: keeps_default line `refused` of `impl Service \
                 for Wrapper` says the method keeps the trait's default, and the \
                 `#[whichever::dispatch]` block in crates/demo/src/wrapper.rs does not mark it \
                 `#[dispatch(default)]`"
            ),
            "{}",
            joined(&report)
        );
    }

    #[test]
    fn a_bodiless_forward_mark_counts_as_defined() {
        let marked = DISPATCH_WRAPPER
            .replace("forward(required, provided)", "forward(required)")
            .replace(
                WRITTEN_REFUSED,
                "    #[dispatch(*)]\n    fn provided(&self) -> u8;\n    #[dispatch(*)]\n    fn refused(&self) -> Result<u8, ()>;\n",
            );
        let report = check(
            &[("crates/demo/src/wrapper.rs", &marked)],
            &format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}"),
        );
        assert!(report.findings.is_empty(), "{}", joined(&report));

        // Defined, so a keeps_default line for it has outlived its cause.
        let listed = format!(
            "{DECLARATION_HEAD}{WRAPPER_DECLARATION}keeps_default = [\n  {{ method = \"provided\", reason = \"judged\" }},\n]\n"
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &marked)], &listed);
        assert_eq!(report.findings.len(), 1, "{}", joined(&report));
        assert!(
            report.findings[0].contains("keeps_default line `provided`")
                && report.findings[0].contains("is stale"),
            "{}",
            joined(&report)
        );
    }

    /// Without `forward(..)` the block forwards every method it does not
    /// show, a method the trait gains later too, and nothing stops its
    /// build: the gate fails on each such method as on a hand-written impl,
    /// so a new trait method still waits for someone to decide.
    #[test]
    fn a_whichever_block_without_a_forward_list_gets_no_credit_for_what_it_does_not_show() {
        let declaration = format!("{DECLARATION_HEAD}{WRAPPER_DECLARATION}");
        let unlisted = DISPATCH_WRAPPER.replace(
            "#[whichever::dispatch(forward(required, provided))]",
            "#[whichever::dispatch]",
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &unlisted)], &declaration);
        assert_eq!(report.findings.len(), 2, "{}", joined(&report));
        for (finding, method) in report.findings.iter().zip(["provided", "required"]) {
            assert!(
                finding.starts_with(&format!(
                    "crates/demo/src/wrapper.rs:8: wrapper `impl Service for Wrapper` does not \
                     define `{method}`: the block is `#[whichever::dispatch]` without a \
                     `forward(..)` list"
                )) && finding.contains(&format!("list `{method}` in a `forward(..)` list")),
                "{}",
                joined(&report)
            );
        }

        // A bare `dispatch` imported from `whichever` is not matched: the
        // block is read as written by hand.
        let bare = format!(
            "use whichever::dispatch;{}",
            DISPATCH_WRAPPER.replace("#[whichever::dispatch(forward(", "#[dispatch(forward(")
        );
        let report = check(&[("crates/demo/src/wrapper.rs", &bare)], &declaration);
        assert_eq!(report.findings.len(), 2, "{}", joined(&report));
        assert!(
            report.findings[0].starts_with(
                "crates/demo/src/wrapper.rs:8: wrapper `impl Service for Wrapper` does not define \
                 `provided` (a provided method: the trait's default answers): forward it"
            ),
            "{}",
            joined(&report)
        );
    }
}
