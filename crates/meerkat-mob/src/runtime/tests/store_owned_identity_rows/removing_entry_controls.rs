//! Controls on the removing entry of a store-owned identity's tool
//! overrides. An identity's row switches tool families on, whatever its
//! profile gives; nothing a row holds takes a family away from what the
//! profile gives. The stored type has no such value, so no spec, row or
//! export holds one, whichever writer builds it:
//!
//! - a stored `disable` does not decode, as a switch, in a spec, in a row
//!   or in an export;
//! - each writer of a row (a create, an update, an adoption, an import)
//!   writes a row this build reads, and the stored form of what each is
//!   handed does not decode with a `disable` in it;
//! - the guard (the row census's count of rows this build cannot read) is
//!   zero over every store these rows write, and reports a row with a
//!   `disable` that only raw SQL can put in a store file.

use super::*;
use crate::identity::{CreatedIdentitySetExport, IdentityToolSwitch};
use crate::runtime::{AdoptionSource, IdentityAdoption, IdentityImport, IdentityRowsPurge};
use meerkat_core::approval::decision::{ConsentProvenance, DecisionReference};

/// What a decoder answers for a switch that names `disable`.
const NO_SUCH_SWITCH: &str = "unknown variant `disable`";

/// `spec`'s stored form with `families` as its tool overrides.
fn stored_with(spec: &CreatedIdentitySpec, families: serde_json::Value) -> serde_json::Value {
    let mut stored = serde_json::to_value(spec).expect("encode the spec");
    stored["tool_overrides"] = serde_json::json!({ "families": families });
    stored
}

/// `spec` with `families` switched on, through its stored form.
fn switching_on(spec: &CreatedIdentitySpec, families: serde_json::Value) -> CreatedIdentitySpec {
    serde_json::from_value(stored_with(spec, families))
        .expect("a spec that switches families on reads")
}

/// The decoder's refusal of `spec`'s stored form with `families` as its
/// tool overrides.
fn decode_refusal(spec: &CreatedIdentitySpec, families: serde_json::Value) -> String {
    serde_json::from_value::<CreatedIdentitySpec>(stored_with(spec, families))
        .expect_err("the spec does not decode")
        .to_string()
}

/// The gate on tool choices, opened: these rows store a choice to show
/// what its stored form takes. The gate's own rows are in
/// `tool_choice_gate.rs`.
fn opened() -> crate::identity::IdentityToolChoiceGate {
    crate::identity::IdentityToolChoiceGate::opened_for_a_test_target()
}

/// A host surface's create of `specs` as `operation_id`, under the opened
/// gate.
fn create_of(operation_id: &str, specs: Vec<CreatedIdentitySpec>) -> StoreOwnedIdentityCreate {
    StoreOwnedIdentityCreate::new(
        operation(operation_id),
        IdentityChangeRequesterInput::host("console"),
        specs.into_iter().map(CreatedIdentityRequest::new).collect(),
    )
    .with_tool_choice_gate(opened())
}

/// The row `name` holds now, as the store reads it.
async fn stored_record(mob: &StoreOwnedMob, name: &str) -> crate::identity::CreatedIdentityRecord {
    match mob.rows().await.remove(&id(name)) {
        Some(CreatedIdentityObservation::Created(row)) => row,
        other => panic!("the row of {name} reads: {other:?}"),
    }
}

/// The mob's created identity set.
async fn export_of(mob: &StoreOwnedMob) -> CreatedIdentitySetExport {
    tokio::time::timeout(STEP, mob.handle.export_created_identities())
        .await
        .expect("the export answers")
        .expect("the export reads the rows")
}

/// The guard: every row of `storage`'s mob is a row this build reads. It
/// answers how many rows it counted, or what it reports: how many of them
/// this build cannot read. The count is the row census's own
/// ([`crate::runtime::IdentityRecordRows::unreadable`]), read with no
/// running mob.
async fn every_row_is_read(storage: &MobStorage) -> Result<usize, String> {
    let counted = storage
        .identity_record_rows()
        .await
        .map_err(|error| format!("the storage's rows were not read: {error}"))?;
    let rows: usize = counted.values().map(|rows| rows.created_rows).sum();
    let unreadable: usize = counted.values().map(|rows| rows.unreadable).sum();
    if unreadable == 0 {
        Ok(rows)
    } else {
        Err(format!(
            "{unreadable} of {rows} row(s) are rows this build cannot read"
        ))
    }
}

/// Row: a `disable` is no value of a switch, of a spec, of a row or of an
/// export. The switch type holds one value (it has no size: it holds no
/// choice), and only `enable` names it. For each of the eight tool
/// families, a spec whose stored form names `disable` does not decode, and
/// says so. A row this build wrote with a family switched on, and the
/// export that holds it, read back as written; the same bytes with the one
/// word changed to `disable` are a row this build cannot read and an
/// export that does not decode.
#[tokio::test]
async fn a_disable_is_no_value_of_a_switch_a_spec_a_row_or_an_export() {
    assert_eq!(
        std::mem::size_of::<IdentityToolSwitch>(),
        0,
        "the switch type has one value"
    );
    for token in ["enable", "disable", "inherit", "off", "deny", "remove"] {
        assert_eq!(
            IdentityToolSwitch::parse(token),
            (token == "enable").then_some(IdentityToolSwitch::Enable),
            "{token}"
        );
    }
    let refusal = serde_json::from_value::<IdentityToolSwitch>(serde_json::json!("disable"))
        .expect_err("a stored disable is no switch")
        .to_string();
    assert!(refusal.contains(NO_SUCH_SWITCH), "{refusal}");

    let plain = spec("alpha", "worker");
    for family in [
        "builtins",
        "shell",
        "comms",
        "memory",
        "workgraph",
        "mob",
        "schedule",
        "image_generation",
    ] {
        let refusal = decode_refusal(&plain, serde_json::json!({ family: "disable" }));
        assert!(refusal.contains(NO_SUCH_SWITCH), "{family}: {refusal}");
    }

    let mob = StoreOwnedMob::new("controls-not-representable").await;
    let enabled = switching_on(&plain, serde_json::json!({"memory": "enable"}));
    committed(
        mob.create(create_of("create-alpha", vec![enabled]), ALLOW)
            .await,
    );

    // The row.
    let record = stored_record(&mob, "alpha").await;
    let stored = serde_json::to_value(&record).expect("encode the row");
    assert_eq!(
        stored["spec"]["tool_overrides"],
        serde_json::json!({"families": {"memory": "enable"}})
    );
    assert_eq!(
        crate::identity::classify_created_identity_row(
            &serde_json::to_vec(&stored).expect("encode the row")
        ),
        Some(CreatedIdentityObservation::Created(record)),
        "the row reads back as written"
    );
    let mut removing = stored;
    removing["spec"]["tool_overrides"]["families"]["memory"] = serde_json::json!("disable");
    let Some(CreatedIdentityObservation::Unreadable { detail, .. }) =
        crate::identity::classify_created_identity_row(
            &serde_json::to_vec(&removing).expect("encode the row"),
        )
    else {
        panic!("a row that holds a disable is a row this build cannot read");
    };
    assert!(detail.contains(NO_SUCH_SWITCH), "{detail}");

    // The export.
    let export = export_of(&mob).await;
    let document = serde_json::to_value(&export).expect("encode the export");
    assert_eq!(
        document["identities"][0]["record"]["spec"]["tool_overrides"],
        serde_json::json!({"families": {"memory": "enable"}})
    );
    assert_eq!(
        serde_json::from_value::<CreatedIdentitySetExport>(document.clone())
            .expect("the export reads back as written"),
        export
    );
    let mut removing = document;
    removing["identities"][0]["record"]["spec"]["tool_overrides"]["families"]["memory"] =
        serde_json::json!("disable");
    let refusal = serde_json::from_value::<CreatedIdentitySetExport>(removing)
        .expect_err("an export that holds a disable does not decode")
        .to_string();
    assert!(refusal.contains(NO_SUCH_SWITCH), "{refusal}");
}

/// Row: a create and an update each write a row this build reads, and
/// neither is handed a `disable`. A create commits a row that switches one
/// family on, and an update one that switches two on: the guard counts the
/// one row and reports nothing after each. Both writers take a spec, and a
/// spec is made by its decoder or from the switch type: the stored form of
/// the same two specs with a `disable` in it does not decode, so there is
/// no value to hand either writer, and the rows are as they were.
#[tokio::test]
async fn a_create_and_an_update_write_rows_this_build_reads_and_take_no_disable() {
    let mob = StoreOwnedMob::new("controls-create-update").await;
    let created = switching_on(
        &spec("alpha", "worker"),
        serde_json::json!({"memory": "enable"}),
    );
    committed(
        mob.create(create_of("create-alpha", vec![created.clone()]), ALLOW)
            .await,
    );
    assert_eq!(every_row_is_read(&mob.storage).await, Ok(1));

    let next = switching_on(
        &created,
        serde_json::json!({"memory": "enable", "schedule": "enable"}),
    );
    let expected = created.spec_digest().expect("the row's spec digest");
    let updated = mob
        .update_under(opened(), "update-alpha", next.clone(), &expected)
        .await
        .expect("the update answers");
    assert!(
        matches!(updated.change, IdentityChangeOutcome::Committed { .. }),
        "{updated:?}"
    );
    assert_eq!(stored_record(&mob, "alpha").await.spec, Some(next.clone()));
    assert_eq!(every_row_is_read(&mob.storage).await, Ok(1));

    let rows = mob.rows().await;
    for families in [
        serde_json::json!({"memory": "disable"}),
        serde_json::json!({"memory": "enable", "schedule": "disable"}),
    ] {
        let refusal = decode_refusal(&next, families);
        assert!(refusal.contains(NO_SUCH_SWITCH), "{refusal}");
    }
    assert_eq!(mob.rows().await, rows, "the rows are as they were");
}

/// Row: an adoption writes a row this build reads, with no tool choice in
/// it. An adoption of a worker makes its row's spec from the member's
/// spawn facts, which hold no tool overrides: the row's stored form has no
/// such member, and the guard counts the one row and reports nothing. (An
/// adoption of a roster-owned identity takes a spec, as a create does.)
#[tokio::test]
async fn an_adoption_writes_a_row_with_no_tool_choice() {
    let mob = StoreOwnedMob::new("controls-adoption").await;
    for (name, spawner) in [("lead", None), ("helper", Some("lead"))] {
        let mut worker = SpawnMemberSpec::new("worker", id(name));
        worker.spawned_by = spawner.map(id);
        tokio::time::timeout(STEP, mob.handle.spawn_spec(worker))
            .await
            .expect("the spawn answers")
            .expect("spawn the worker");
    }
    let generation = mob
        .handle
        .get_member(&id("helper"))
        .await
        .expect("roster read")
        .expect("helper is a member")
        .generation;
    committed(
        tokio::time::timeout(
            STEP,
            mob.handle.adopt_identity(
                IdentityAdoption::new(
                    operation("adopt-helper"),
                    IdentityChangeRequesterInput::host("console"),
                    "helper",
                    AdoptionSource::worker(generation),
                ),
                ALLOW,
            ),
        )
        .await
        .expect("the adoption answers"),
    );
    let stored = serde_json::to_value(stored_record(&mob, "helper").await).expect("encode the row");
    assert!(
        stored["spec"].is_object() && stored["spec"].get("tool_overrides").is_none(),
        "the adopted row holds a spec with no tool choice: {stored}"
    );
    assert_eq!(every_row_is_read(&mob.storage).await, Ok(1));
}

/// Row: an import writes a row this build reads, and its document takes no
/// `disable`. A row that switches a family on is exported and purged, and
/// the import after a restart restores it with its spec: the guard counts
/// no row after the purge and the one row, reporting nothing, after the
/// import. The import takes an export, and an export is made by its
/// decoder or from rows: the document with the one word changed to
/// `disable` does not decode, so there is no value to hand the import.
///
/// The import that restores the row is made under the opened gate. The
/// same import under the gate as its constructor leaves it, closed, is
/// refused `unsupported` for the tool choice its record holds, and writes
/// no row: the guard still counts none.
#[tokio::test]
async fn an_import_restores_a_row_this_build_reads_and_its_document_takes_no_disable() {
    let mut mob = StoreOwnedMob::new("controls-import").await;
    let enabled = switching_on(
        &spec("alpha", "worker"),
        serde_json::json!({"memory": "enable"}),
    );
    committed(
        mob.create(create_of("create-alpha", vec![enabled.clone()]), ALLOW)
            .await,
    );
    mob.handle
        .set_identity_changes_held(true)
        .await
        .expect("the hold answers");
    let export = export_of(&mob).await;

    let mut removing = serde_json::to_value(&export).expect("encode the export");
    removing["identities"][0]["record"]["spec"]["tool_overrides"]["families"]["memory"] =
        serde_json::json!("disable");
    let refusal = serde_json::from_value::<CreatedIdentitySetExport>(removing)
        .expect_err("an export that holds a disable does not decode")
        .to_string();
    assert!(refusal.contains(NO_SUCH_SWITCH), "{refusal}");

    committed(
        tokio::time::timeout(
            STEP,
            mob.handle.purge_created_identities(IdentityRowsPurge::new(
                operation("purge-alpha"),
                IdentityChangeRequesterInput::host_operator("console"),
                export.export_digest.as_str(),
            )),
        )
        .await
        .expect("the purge answers"),
    );
    assert_eq!(
        every_row_is_read(&mob.storage).await,
        Ok(0),
        "the purge removed the row"
    );
    mob.restart_as(MobCompositionAuthority::Authoritative).await;

    let consent = ConsentProvenance::Imported {
        source: DecisionReference::new("downgrade-cycle").expect("the import's source"),
        reference: DecisionReference::new("export-1").expect("the import's reference"),
        approver_id: None,
        decided_at_ms: None,
    };
    let under_the_closed_gate = super::refusal(
        tokio::time::timeout(
            STEP,
            mob.handle.import_created_identities(
                IdentityImport::new(
                    operation("import-alpha-closed"),
                    IdentityChangeRequesterInput::host_operator("console"),
                    export.clone(),
                ),
                IdentityChangeConsentInput::Imported(&consent),
            ),
        )
        .await
        .expect("the import answers"),
    );
    assert_eq!(
        under_the_closed_gate,
        IdentityChangeRefusal::Unsupported {
            feature: crate::identity::IDENTITY_TOOL_CHOICE_NOT_TAKEN.to_string(),
        }
    );
    assert_eq!(
        every_row_is_read(&mob.storage).await,
        Ok(0),
        "the refused import wrote no row"
    );
    committed(
        tokio::time::timeout(
            STEP,
            mob.handle.import_created_identities(
                IdentityImport::new(
                    operation("import-alpha"),
                    IdentityChangeRequesterInput::host_operator("console"),
                    export,
                )
                .with_tool_choice_gate(opened()),
                IdentityChangeConsentInput::Imported(&consent),
            ),
        )
        .await
        .expect("the import answers"),
    );
    assert_eq!(stored_record(&mob, "alpha").await.spec, Some(enabled));
    assert_eq!(every_row_is_read(&mob.storage).await, Ok(1));
}

/// Write `row` as `name`'s row of `mob_id` into the store file at `path`,
/// by SQL, as no writer of this build does: whatever bytes it holds.
fn put_raw_row(path: &std::path::Path, mob_id: &MobId, name: &str, row: &serde_json::Value) {
    let connection = rusqlite::Connection::open(path).expect("open the store file");
    connection
        .busy_timeout(Duration::from_secs(30))
        .expect("wait for the store's own writer");
    connection
        .execute(
            "INSERT OR REPLACE INTO mob_identity_intents (mob_id, agent_identity, record_json)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![
                mob_id.to_string(),
                name,
                serde_json::to_vec(row).expect("encode the row")
            ],
        )
        .expect("write the raw row");
}

/// Row: the guard passes a raw row with an `enable` and reports its twin
/// with a `disable`. Over a store file whose mob created one row, a second
/// row is written by SQL, sealed as this build seals a row that switches
/// the memory family on: the guard counts two rows and reports nothing.
/// The same row is then written again with the one word changed to
/// `disable`: the guard reports one row of the two as a row this build
/// cannot read, the reader of the store file counts the same, the mob's own
/// scan reads the row unreadable, and the classifier says why. The guard's
/// zero over the other rows' stores is so a statement about `disable`: the
/// only difference between the store it passes and the store it reports is
/// that word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_guard_passes_a_raw_row_with_an_enable_and_reports_its_twin_with_a_disable() {
    let dir = tempfile::tempdir().expect("a store directory");
    let path = dir.path().join("mob.db");
    let mob = StoreOwnedMob::build(
        store_owned_definition("controls-twin"),
        MobStorage::persistent(&path).expect("open the store"),
        |builder| builder,
    )
    .await;
    committed(
        mob.create(
            create_of(
                "create-alpha",
                vec![switching_on(
                    &spec("alpha", "worker"),
                    serde_json::json!({"memory": "enable"}),
                )],
            ),
            ALLOW,
        )
        .await,
    );
    assert_eq!(every_row_is_read(&mob.storage).await, Ok(1));

    let sealed = crate::identity::CreatedIdentityRecord::with_spec(
        mob.mob_id(),
        switching_on(
            &spec("twin", "worker"),
            serde_json::json!({"memory": "enable"}),
        ),
        1,
        CreatedIdentityPresence::Present,
        crate::identity::CreatedIdentityProvenance::new("create-twin", 1),
    )
    .expect("a sealed row");
    let enabled = serde_json::to_value(&sealed).expect("encode the row");
    put_raw_row(&path, &mob.mob_id(), "twin", &enabled);
    assert_eq!(
        every_row_is_read(&mob.storage).await,
        Ok(2),
        "a raw row that switches a family on is a row this build reads"
    );

    let mut removing = enabled;
    removing["spec"]["tool_overrides"]["families"]["memory"] = serde_json::json!("disable");
    put_raw_row(&path, &mob.mob_id(), "twin", &removing);
    assert_eq!(
        every_row_is_read(&mob.storage).await,
        Err("1 of 2 row(s) are rows this build cannot read".to_string()),
        "the guard reports the twin"
    );
    let by_path = MobStorage::read_identity_record_rows(&path)
        .await
        .expect("read the store file");
    assert_eq!(
        by_path
            .get(&mob.mob_id())
            .map(|rows| (rows.created_rows, rows.unreadable)),
        Some((2, 1)),
        "{by_path:?}"
    );
    assert!(
        matches!(
            mob.rows().await.get(&id("twin")),
            Some(CreatedIdentityObservation::Unreadable { .. })
        ),
        "the mob's own scan reads the twin unreadable"
    );
    let Some(CreatedIdentityObservation::Unreadable { detail, .. }) =
        crate::identity::classify_created_identity_row(
            &serde_json::to_vec(&removing).expect("encode the row"),
        )
    else {
        panic!("the twin is a row this build cannot read");
    };
    assert!(detail.contains(NO_SUCH_SWITCH), "{detail}");
    assert!(
        matches!(
            mob.rows().await.get(&id("alpha")),
            Some(CreatedIdentityObservation::Created(_))
        ),
        "the mob's own row reads as before"
    );
}
