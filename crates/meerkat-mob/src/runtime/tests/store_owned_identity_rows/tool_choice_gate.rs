//! The gate on tool choices ([`IdentityToolChoiceGate`]). A store-owned
//! identity's row can hold a tool choice of its own (the families it
//! switches on whatever its profile gives), and each of the four writers
//! of a row asks the gate before it writes one: a create, an update, an
//! adoption from a roster's spec, an import.
//!
//! - The gate is closed wherever it is not opened: every request's
//!   constructor leaves it closed, and the type's default is closed.
//! - Under the closed gate each writer refuses the write that would give a
//!   row a choice, change it or take it back: `unsupported`, naming
//!   [`IDENTITY_TOOL_CHOICE_NOT_TAKEN`], with nothing written. Each such
//!   row has its controls beside it: the same write without the choice is
//!   not refused for the gate, and the refused write itself, under the
//!   opened gate, is not refused for it either, so the gate alone is what
//!   refuses.
//! - A write that leaves the row's choice as it is asks nothing of the
//!   gate.
//! - No shipped source of this crate opens the gate: the one place that
//!   names the opening constructor is its own declaration, compiled into
//!   this crate's own tests and into a build that turns the `test-support`
//!   feature on. The guard reads this crate's shipped sources and no
//!   other crate's, and a fixture source that opens the gate makes it
//!   report.
//!
//! The import's refusal under the closed gate is asserted in the import's
//! own row (`removing_entry_controls.rs`), on the export that row makes.

use super::super::fail_stop_cause::{line_of, shipped_code, shipped_sources, whole_identifier};
use super::*;
use crate::identity::{IDENTITY_TOOL_CHOICE_NOT_TAKEN, IdentityToolChoiceGate};
use crate::runtime::{AdoptionSource, IdentityAdoption};

/// The gate, opened: for these rows' controls only.
fn opened() -> IdentityToolChoiceGate {
    IdentityToolChoiceGate::opened_for_a_test_target()
}

/// The refusal a closed gate gives a write.
fn not_taken() -> IdentityChangeRefusal {
    IdentityChangeRefusal::Unsupported {
        feature: IDENTITY_TOOL_CHOICE_NOT_TAKEN.to_string(),
    }
}

/// `spec` with `families` as its whole tool choice, through its stored
/// form; `None` for the spec with no such member.
fn choosing(
    spec: &CreatedIdentitySpec,
    families: Option<serde_json::Value>,
) -> CreatedIdentitySpec {
    let mut stored = serde_json::to_value(spec).expect("encode the spec");
    let members = stored.as_object_mut().expect("a spec is an object");
    members.remove("tool_overrides");
    if let Some(families) = families {
        members.insert(
            "tool_overrides".to_string(),
            serde_json::json!({ "families": families }),
        );
    }
    serde_json::from_value(stored).expect("the spec reads")
}

/// A host surface's create of `specs` as `operation_id`, under `gate`.
fn create_under(
    gate: IdentityToolChoiceGate,
    operation_id: &str,
    specs: Vec<CreatedIdentitySpec>,
) -> StoreOwnedIdentityCreate {
    StoreOwnedIdentityCreate::new(
        operation(operation_id),
        IdentityChangeRequesterInput::host("console"),
        specs.into_iter().map(CreatedIdentityRequest::new).collect(),
    )
    .with_tool_choice_gate(gate)
}

/// The row `name` holds now, as the store reads it.
async fn stored_record(mob: &StoreOwnedMob, name: &str) -> crate::identity::CreatedIdentityRecord {
    match mob.rows().await.remove(&id(name)) {
        Some(CreatedIdentityObservation::Created(row)) => row,
        other => panic!("the row of {name} reads: {other:?}"),
    }
}

/// A host surface's adoption of `name` from its roster's `spec` as
/// `operation_id`, under `gate`.
async fn adopted_from_roster(
    mob: &StoreOwnedMob,
    gate: IdentityToolChoiceGate,
    operation_id: &str,
    name: &str,
    spec: CreatedIdentitySpec,
) -> Result<IdentityChangeOutcome, MobError> {
    tokio::time::timeout(
        STEP,
        mob.handle.adopt_identity(
            IdentityAdoption::new(
                operation(operation_id),
                IdentityChangeRequesterInput::host("console"),
                name,
                AdoptionSource::roster(spec),
            )
            .with_tool_choice_gate(gate),
            ALLOW,
        ),
    )
    .await
    .expect("the adoption answers")
}

/// Row: the gate is closed wherever it is not opened. The closed gate is
/// the type's default, and what the constructor of a create, of an update
/// and of an adoption leaves in its request (the import's constructor is
/// shown by its row: an import made with it is refused). A closed gate
/// lets through a write that leaves a row's choice as it is and no other:
/// for a new row that is no choice at all; for a row, the choice it holds.
/// The opened gate lets every such write through. The feature a refusal
/// names is one fixed word.
#[test]
fn the_gate_is_closed_wherever_it_is_not_opened() {
    let closed = IdentityToolChoiceGate::closed();
    assert!(closed.is_closed());
    assert_eq!(IdentityToolChoiceGate::default(), closed);
    assert!(!opened().is_closed());
    assert_ne!(opened(), closed);
    assert_eq!(
        IDENTITY_TOOL_CHOICE_NOT_TAKEN,
        "tool_choices_not_taken_by_this_build"
    );

    let plain = spec("alpha", "worker");
    let create = StoreOwnedIdentityCreate::new(
        operation("create-alpha"),
        IdentityChangeRequesterInput::host("console"),
        vec![CreatedIdentityRequest::new(plain.clone())],
    );
    assert_eq!(create.tool_choice_gate, closed);
    let update = crate::runtime::StoreOwnedIdentityUpdate::new(
        operation("update-alpha"),
        IdentityChangeRequesterInput::host("console"),
        plain.clone(),
        "a digest",
    );
    assert_eq!(update.tool_choice_gate, closed);
    let adoption = IdentityAdoption::new(
        operation("adopt-alpha"),
        IdentityChangeRequesterInput::host("console"),
        "alpha",
        AdoptionSource::roster(plain.clone()),
    );
    assert_eq!(adoption.tool_choice_gate, closed);

    let none = plain.tool_overrides.clone();
    assert!(none.is_inherit());
    let memory = choosing(&plain, Some(serde_json::json!({"memory": "enable"}))).tool_overrides;
    let schedule = choosing(&plain, Some(serde_json::json!({"schedule": "enable"}))).tool_overrides;
    // (the choice the row holds, or none for a new row; the choice the
    // write leaves; whether the closed gate lets the write through)
    let writes = [
        (None, &none, true),
        (None, &memory, false),
        (Some(&none), &none, true),
        (Some(&none), &memory, false),
        (Some(&memory), &memory, true),
        (Some(&memory), &schedule, false),
        (Some(&memory), &none, false),
    ];
    for (before, after, let_through) in writes {
        assert_eq!(
            closed.admits(before, after),
            let_through,
            "closed: {before:?} to {after:?}"
        );
        assert!(
            opened().admits(before, after),
            "opened: {before:?} to {after:?}"
        );
    }
}

/// Row: a create that gives an identity a tool choice is refused while the
/// gate is closed, with nothing written: no row, no event. One identity
/// with a choice among the create's identities refuses the whole create.
/// Controls: the same identity without the choice is created under the
/// closed gate, and the refused create itself commits under the opened
/// gate, its row holding the choice.
#[tokio::test]
async fn a_create_that_gives_a_tool_choice_is_refused_while_the_gate_is_closed() {
    let mob = StoreOwnedMob::new("gate-create").await;
    let journal = mob.journal().await.len();
    let closed = IdentityToolChoiceGate::closed();
    let chosen = choosing(
        &spec("alpha", "worker"),
        Some(serde_json::json!({"memory": "enable"})),
    );

    let refused = refusal(
        mob.create(
            create_under(closed, "create-alpha", vec![chosen.clone()]),
            ALLOW,
        )
        .await,
    );
    assert_eq!(refused, not_taken());
    let refused = refusal(
        mob.create(
            create_under(
                closed,
                "create-two",
                vec![spec("beta", "worker"), chosen.clone()],
            ),
            ALLOW,
        )
        .await,
    );
    assert_eq!(refused, not_taken(), "the whole create is refused");
    assert!(mob.rows().await.is_empty(), "no row was written");
    assert_eq!(mob.journal().await.len(), journal, "no event was written");

    committed(
        mob.create(
            create_under(closed, "create-plain", vec![spec("plain", "worker")]),
            ALLOW,
        )
        .await,
    );
    committed(
        mob.create(
            create_under(opened(), "create-alpha-opened", vec![chosen.clone()]),
            ALLOW,
        )
        .await,
    );
    assert_eq!(stored_record(&mob, "alpha").await.spec, Some(chosen));
}

/// Row: an update is refused, while the gate is closed, for a tool choice
/// it gives, changes or takes back, and the row is as it was each time: a
/// family added to the choice a row holds, another family in its place,
/// the choice taken back, and a choice given to a row that holds none.
/// NOT GATED: an update that leaves the row's choice as it is commits
/// under the closed gate, for the row that holds a choice and for the row
/// that holds none. A STALE change, decided against a digest the row no
/// longer has, is refused for the gate too where it would change the
/// row's choice; one that leaves the choice as it is is answered as stale,
/// as before; neither writes. Control: an update the closed gate refused
/// (the choice taken back) commits under the opened gate.
#[tokio::test]
async fn an_update_is_refused_for_the_tool_choice_it_changes_while_the_gate_is_closed() {
    let mob = StoreOwnedMob::new("gate-update").await;
    let closed = IdentityToolChoiceGate::closed();
    let alpha = choosing(
        &spec("alpha", "worker"),
        Some(serde_json::json!({"memory": "enable"})),
    );
    let beta = spec("beta", "worker");
    committed(
        mob.create(
            create_under(opened(), "create-1", vec![alpha.clone(), beta.clone()]),
            ALLOW,
        )
        .await,
    );
    let alpha_digest = alpha.spec_digest().expect("alpha's spec digest");
    let beta_digest = beta.spec_digest().expect("beta's spec digest");

    let refused_updates = [
        (
            "add-to-alpha",
            "alpha",
            choosing(
                &alpha,
                Some(serde_json::json!({"memory": "enable", "schedule": "enable"})),
            ),
            &alpha_digest,
        ),
        (
            "other-for-alpha",
            "alpha",
            choosing(&alpha, Some(serde_json::json!({"schedule": "enable"}))),
            &alpha_digest,
        ),
        (
            "reset-alpha",
            "alpha",
            choosing(&alpha, None),
            &alpha_digest,
        ),
        (
            "give-beta",
            "beta",
            choosing(&beta, Some(serde_json::json!({"memory": "enable"}))),
            &beta_digest,
        ),
    ];
    for (operation_id, name, next, expected) in refused_updates {
        let before = stored_record(&mob, name).await;
        let refused = refusal(mob.update_under(closed, operation_id, next, expected).await);
        assert_eq!(refused, not_taken(), "{operation_id}");
        assert_eq!(
            stored_record(&mob, name).await,
            before,
            "{operation_id}: the row is as it was"
        );
    }

    let renamed_alpha = alpha.with_display_name("Alpha, renamed");
    let renamed_beta = beta.with_display_name("Beta, renamed");
    for (operation_id, name, next, expected) in [
        ("rename-alpha", "alpha", &renamed_alpha, &alpha_digest),
        ("rename-beta", "beta", &renamed_beta, &beta_digest),
    ] {
        let updated = mob
            .update_under(closed, operation_id, next.clone(), expected)
            .await
            .unwrap_or_else(|error| panic!("{operation_id} failed: {error}"));
        assert!(
            matches!(updated.change, IdentityChangeOutcome::Committed { .. }),
            "{operation_id}: {updated:?}"
        );
        assert_eq!(
            stored_record(&mob, name).await.spec.as_ref(),
            Some(next),
            "{operation_id}"
        );
    }

    // Stale changes, decided against the digest alpha's row had before
    // its rename: one that takes the choice back, one that leaves it.
    let before = stored_record(&mob, "alpha").await;
    let refused = refusal(
        mob.update_under(
            closed,
            "stale-reset-alpha",
            choosing(&renamed_alpha, None),
            &alpha_digest,
        )
        .await,
    );
    assert_eq!(
        refused,
        not_taken(),
        "a stale change that takes the choice back"
    );
    let refused = refusal(
        mob.update_under(
            closed,
            "stale-rename-alpha",
            renamed_alpha
                .clone()
                .with_display_name("Alpha, renamed again"),
            &alpha_digest,
        )
        .await,
    );
    assert!(
        matches!(refused, IdentityChangeRefusal::StaleSpec { .. }),
        "a stale change that leaves the choice as it is: {refused:?}"
    );
    assert_eq!(
        stored_record(&mob, "alpha").await,
        before,
        "the row is as it was"
    );

    let reset = choosing(&renamed_alpha, None);
    let renamed_digest = renamed_alpha
        .spec_digest()
        .expect("alpha's new spec digest");
    let refused = refusal(
        mob.update_under(
            closed,
            "reset-renamed-alpha",
            reset.clone(),
            &renamed_digest,
        )
        .await,
    );
    assert_eq!(refused, not_taken());
    let updated = mob
        .update_under(
            opened(),
            "reset-alpha-opened",
            reset.clone(),
            &renamed_digest,
        )
        .await
        .expect("the update under the opened gate answers");
    assert!(
        matches!(updated.change, IdentityChangeOutcome::Committed { .. }),
        "{updated:?}"
    );
    assert_eq!(stored_record(&mob, "alpha").await.spec, Some(reset));
}

/// Row: an adoption from a roster's spec that holds a tool choice is
/// refused while the gate is closed, with nothing written: the identity
/// stays roster-owned and no row holds it. Controls: an adoption of
/// another roster-owned identity whose spec holds no choice commits under
/// the closed gate, and the refused adoption itself commits under the
/// opened gate, its row holding the choice.
#[tokio::test]
async fn an_adoption_from_a_roster_spec_with_a_tool_choice_is_refused_while_the_gate_is_closed() {
    let mob = StoreOwnedMob::new("gate-adoption").await;
    mob.declare(&["listed", "other"]).await;
    let closed = IdentityToolChoiceGate::closed();
    let chosen = choosing(
        &spec("listed", "worker"),
        Some(serde_json::json!({"memory": "enable"})),
    );

    let refused =
        refusal(adopted_from_roster(&mob, closed, "adopt-listed", "listed", chosen.clone()).await);
    assert_eq!(refused, not_taken());
    assert!(mob.rows().await.is_empty(), "no row was written");

    committed(
        adopted_from_roster(
            &mob,
            closed,
            "adopt-other",
            "other",
            spec("other", "worker"),
        )
        .await,
    );
    committed(
        adopted_from_roster(
            &mob,
            opened(),
            "adopt-listed-opened",
            "listed",
            chosen.clone(),
        )
        .await,
    );
    assert_eq!(stored_record(&mob, "listed").await.spec, Some(chosen));
}

/// The name of the constructor that opens the gate for a test target.
const OPENER: &str = "opened_for_a_test_target";

/// The names of the constructors that open the gate for a host that judged
/// a writer: for single tools alone, and for the whole choice. Both are
/// public and stand under no attribute, so every build holds them.
const HOST_OPENERS: [&str; 2] = ["single_tools", "whole"];

/// The source file, under `src/`, that declares the openers.
const OPENER_DECLARED_IN: &str = "identity/created.rs";

/// The places in `sources` (shipped code by file under `src/`: comments
/// and literals blanked, test-only items removed) that open the gate,
/// `file:line` each, in the order of each file's lines: every place that
/// names the test target's opener, its declaration in
/// [`OPENER_DECLARED_IN`] aside, and every place that names a host's
/// opener through a path, as a use of an associated function does (a
/// declaration names it after `fn`, and is no use).
fn opener_uses(sources: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (file, code) in sources {
        let mut places = Vec::new();
        for (at, name) in code.match_indices(OPENER) {
            if !whole_identifier(code, at, name) {
                continue;
            }
            let declaration =
                file == OPENER_DECLARED_IN && code[..at].trim_end().ends_with("pub const fn");
            if !declaration {
                places.push(at);
            }
        }
        for opener in HOST_OPENERS {
            for (at, name) in code.match_indices(opener) {
                if whole_identifier(code, at, name) && code[..at].trim_end().ends_with("::") {
                    places.push(at);
                }
            }
        }
        places.sort_unstable();
        found.extend(
            places
                .into_iter()
                .map(|at| format!("{file}:{}", line_of(code, at))),
        );
    }
    found
}

/// Whether `source` declares the opener exactly once, under the attribute
/// that compiles it into this crate's own tests and into a build that
/// turns the `test-support` feature on, and into no other.
fn opener_is_declared_once_under_its_attribute(source: &str) -> bool {
    let declaration = format!("fn {OPENER}(");
    let mut declarations = source.match_indices(&declaration);
    let (Some((at, _)), None) = (declarations.next(), declarations.next()) else {
        return false;
    };
    source[..at]
        .lines()
        .rev()
        .skip(1)
        .map(str::trim)
        .take_while(|line| line.starts_with("#[") || line.starts_with("///"))
        .any(|line| line == "#[cfg(any(test, feature = \"test-support\"))]")
}

/// Row: no shipped source of this crate opens the gate. The crate's
/// shipped sources (every file under `src/` outside test files, test-only
/// items removed) name the test target's opening constructor in one place,
/// its own declaration, and that declaration stands under the attribute
/// that compiles it into this crate's own tests and into a build that
/// turns the `test-support` feature on. They use neither of the two
/// constructors a host opens the gate with (for single tools, for the
/// whole choice), which every build holds: this crate judges no writer.
///
/// Its limits: it reads this crate's sources; the crates that use this one
/// have their own guard where they hold one (Meta's is in its census of
/// production sources), and whether a product build turns the
/// `test-support` feature on is read from the manifests and from a build's
/// resolved features, not here. A host's opener is found where it is
/// named through a path; a function of another type that has one of the
/// two names is reported too where it is named so.
#[test]
fn no_shipped_source_opens_the_gate_on_tool_choices() {
    let sources = shipped_sources();
    assert!(
        sources.iter().any(|(file, _)| file == OPENER_DECLARED_IN),
        "the guard read {OPENER_DECLARED_IN}"
    );
    assert_eq!(
        opener_uses(&sources),
        Vec::<String>::new(),
        "shipped sources that open the gate on tool choices"
    );
    let declared_in = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src")
    .join(OPENER_DECLARED_IN);
    let source = std::fs::read_to_string(&declared_in).expect("read the declaring source");
    assert!(
        opener_is_declared_once_under_its_attribute(&source),
        "the opener is declared once, under its attribute"
    );
}

/// Row, the guard's control: a fixture source that opens the gate makes
/// the guard report it. A shipped function that calls the opener is
/// reported with its line, and so is one in an item compiled under the
/// `test-support` feature, which a build can turn on; a call in a
/// `#[cfg(test)]` module, a comment, a string and a longer identifier are
/// not. A shipped function that calls a host's opener (for the whole
/// choice, for single tools) is reported with its line; a local or a
/// method of that name, which no path names, is not. A second declaration
/// of the opener outside the declaring file is reported, and a
/// declaration that is not under that attribute, or is there twice, does
/// not pass.
#[test]
fn the_guard_reports_a_fixture_source_that_opens_the_gate() {
    let fixture = concat!(
        "// IdentityToolChoiceGate::opened_for_a_test_target() in a comment\n",
        "const TEXT: &str = \"opened_for_a_test_target\";\n",
        "fn not_opened_for_a_test_target_at_all() {}\n",
        "pub fn host() -> IdentityToolChoiceGate {\n",
        "    IdentityToolChoiceGate::opened_for_a_test_target()\n",
        "}\n",
        "#[cfg(any(test, feature = \"test-support\"))]\n",
        "pub fn fixture() -> IdentityToolChoiceGate {\n",
        "    IdentityToolChoiceGate::opened_for_a_test_target()\n",
        "}\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    fn row() { let _ = IdentityToolChoiceGate::opened_for_a_test_target(); }\n",
        "}\n",
        "pub fn judged() -> IdentityToolChoiceGate {\n",
        "    IdentityToolChoiceGate::whole() // IdentityToolChoiceGate::whole()\n",
        "}\n",
        "pub fn judged_for_units() -> Gate {\n",
        "    let whole = Gate::single_tools();\n",
        "    whole\n",
        "}\n",
        "fn single_tools_of(row: &Row) -> usize { row.whole() + \"Gate::whole()\".len() }\n",
    );
    let declaring = concat!(
        "impl IdentityToolChoiceGate {\n",
        "    /// The gate, open.\n",
        "    #[cfg(any(test, feature = \"test-support\"))]\n",
        "    #[must_use]\n",
        "    pub const fn opened_for_a_test_target() -> Self {\n",
        "        Self { open: true }\n",
        "    }\n",
        "    pub const fn whole() -> Self {\n",
        "        Self { open: true }\n",
        "    }\n",
        "    pub const fn single_tools() -> Self {\n",
        "        Self { open: true }\n",
        "    }\n",
        "}\n",
    );
    let sources = vec![
        ("runtime/host.rs".to_string(), shipped_code(fixture)),
        (OPENER_DECLARED_IN.to_string(), shipped_code(declaring)),
        ("runtime/second.rs".to_string(), shipped_code(declaring)),
    ];
    assert_eq!(
        opener_uses(&sources),
        vec![
            "runtime/host.rs:5".to_string(),
            "runtime/host.rs:9".to_string(),
            "runtime/host.rs:16".to_string(),
            "runtime/host.rs:19".to_string(),
            "runtime/second.rs:5".to_string(),
        ]
    );
    assert_eq!(
        opener_uses(&sources[1..2]),
        Vec::<String>::new(),
        "the declarations alone are no use"
    );

    assert!(opener_is_declared_once_under_its_attribute(declaring));
    let ungated = declaring.replace("    #[cfg(any(test, feature = \"test-support\"))]\n", "");
    assert!(!opener_is_declared_once_under_its_attribute(&ungated));
    let otherwise_gated = declaring.replace(
        "#[cfg(any(test, feature = \"test-support\"))]",
        "#[cfg(feature = \"runtime-adapter\")]",
    );
    assert!(!opener_is_declared_once_under_its_attribute(
        &otherwise_gated
    ));
    let twice = format!("{declaring}{declaring}");
    assert!(!opener_is_declared_once_under_its_attribute(&twice));
    assert!(!opener_is_declared_once_under_its_attribute(
        "fn other() {}\n"
    ));
}
