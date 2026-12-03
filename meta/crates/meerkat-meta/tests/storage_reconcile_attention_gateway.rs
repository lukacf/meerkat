//! `meta_gateway storage-reconcile-attention`, through the real binary.
//!
//! A state directory of its own holds a WorkGraph store that an opted-in
//! host, holding the ledger's continuity witness in a directory outside it,
//! opened and started on while it already held two goals: the host's start
//! step recorded both bindings "unresolved" in the attention ledger. The
//! host is gone when the verb runs. The verb is then run as an operator
//! runs it, as a process: a usage error, a directory a runtime is using, a
//! dry run of one record, a reconciliation that names no witness directory,
//! the reconciliation through the witness, the same reconciliation a second
//! time, and the form for every record that awaits a reconciliation. Exit
//! codes and the printed reports are read as an operator reads them.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::path::Path;
use std::process::{Output, Stdio};

use meerkat::{
    AttentionDelegatedAuthority, AttentionProjectionPolicy, GoalAttentionTarget, GoalCreateRequest,
    WorkAttentionMode, WorkCompletionPolicy, WorkGraphService,
};
use meerkat_meta::workgraph_wiring::{WORKGRAPH_STORE_FILE, open_workgraph_service_for_host};
use serde_json::Value;

#[path = "support/gateway_bin.rs"]
mod gateway_bin;

/// What the operator reads of one record: the realm, the binding, its
/// revision and the item's revision.
struct Unresolved {
    realm: String,
    binding: String,
    binding_revision: u64,
    item_revision: u64,
}

async fn goal(service: &WorkGraphService, title: &str) -> Unresolved {
    let goal = service
        .create_goal(GoalCreateRequest {
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            realm_id: None,
            namespace: None,
            title: title.to_string(),
            description: None,
            target: GoalAttentionTarget::Session {
                session_id: meerkat_core::SessionId::new(),
            },
            mode: WorkAttentionMode::Pursue,
            completion_policy: WorkCompletionPolicy::SelfAttest,
            delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
            projection_policy: AttentionProjectionPolicy::default(),
        })
        .await
        .expect("create goal");
    Unresolved {
        realm: goal.attention.work_ref.realm_id.clone(),
        binding: goal.attention.binding_id.as_str().to_string(),
        binding_revision: goal.attention.machine_state.revision,
        item_revision: goal.item.revision,
    }
}

/// An opted-in host that keeps its witness in `witness_dir` opens the store
/// of `state_dir`, creates two goals and runs its start step, then goes
/// away.
async fn two_records_closed_by_the_opt_in(
    state_dir: &Path,
    witness_dir: &Path,
) -> (Unresolved, Unresolved) {
    let attention = meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(&format!(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n\
         workgraph_attention_continuity_witness_dir = \"{}\"\n",
        witness_dir.display()
    ))
    .expect("host config");
    let service =
        open_workgraph_service_for_host(state_dir, "ops", &attention).expect("open the store");
    let first = goal(&service, "first").await;
    let second = goal(&service, "second").await;
    service
        .run_attention_ledger_host_start()
        .await
        .expect("the host start step");
    (first, second)
}

fn verb(args: &[&str]) -> Output {
    gateway_bin::command("meta_gateway", env!("CARGO_BIN_EXE_meta_gateway"))
        .arg("storage-reconcile-attention")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run meta_gateway storage-reconcile-attention")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn describe(output: &Output) -> String {
    format!(
        "exit {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        stdout(output),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[tokio::test]
async fn the_operator_reconciles_records_through_the_binary() {
    let state = tempfile::tempdir().expect("state directory");
    let witness = tempfile::tempdir().expect("witness directory");
    let dir = state.path().to_str().expect("a UTF-8 path");
    let witness_dir = witness.path().to_str().expect("a UTF-8 path");
    let (first, second) = two_records_closed_by_the_opt_in(state.path(), witness.path()).await;
    let binding_revision = first.binding_revision.to_string();
    let item_revision = first.item_revision.to_string();
    let one = [
        "--state-dir",
        dir,
        "--realm",
        first.realm.as_str(),
        "--binding",
        first.binding.as_str(),
    ];
    let mut unwitnessed = one.to_vec();
    unwitnessed.extend([
        "--starts",
        "0",
        "--binding-revision",
        binding_revision.as_str(),
        "--item-revision",
        item_revision.as_str(),
        "--principal",
        "operator@host",
        "--reason",
        "adopted after the host opted in",
        "--apply",
    ]);
    let mut statement = unwitnessed.clone();
    statement.extend(["--witness-dir", witness_dir]);
    let every = [
        "--state-dir",
        dir,
        "--realm",
        first.realm.as_str(),
        "--all-awaiting",
        "--witness-dir",
        witness_dir,
    ];
    let mut every_applied = every.to_vec();
    every_applied.extend([
        "--principal",
        "operator@host",
        "--reason",
        "adopted after the host opted in",
        "--apply",
    ]);
    let store_file = state.path().join(WORKGRAPH_STORE_FILE);
    let bytes = std::fs::read(&store_file).expect("the store file");

    // A usage error: a statement without --apply.
    let mut stray = one.to_vec();
    stray.extend(["--starts", "0"]);
    let output = verb(&stray);
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));

    // A directory a runtime is using: refused, by kind, before any read.
    let lock = std::fs::File::create(state.path().join("meta-runtime.lock")).expect("lock file");
    lock.try_lock_shared().expect("a runtime's lock");
    let output = verb(&statement);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert!(
        stdout(&output).contains("REFUSED (runtime_in_use)"),
        "{}",
        describe(&output)
    );
    lock.unlock().expect("the runtime stops");

    // The dry run of one record through the witness: the record and the
    // ledger's continuity as they stand, with the command to reconcile it.
    let mut shown = one.to_vec();
    shown.extend(["--witness-dir", witness_dir]);
    let output = verb(&shown);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    let text = stdout(&output);
    assert!(text.contains("(dry-run)"), "{}", describe(&output));
    assert!(
        text.contains("before: record unresolved, starts 0"),
        "{}",
        describe(&output)
    );
    assert!(
        text.contains("before: continuity carried"),
        "{}",
        describe(&output)
    );
    assert!(
        text.contains(&format!(
            "--witness-dir {witness_dir} --starts 0 --binding-revision {binding_revision} \
             --item-revision {item_revision}"
        )),
        "{}",
        describe(&output)
    );

    // The dry run of every record that awaits a reconciliation: both, with
    // their values and why they await.
    let output = verb(&every);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    let text = stdout(&output);
    assert!(
        text.contains("2 record(s) await a reconciliation"),
        "{}",
        describe(&output)
    );
    for record in [&first, &second] {
        assert!(
            text.contains(&format!(
                "binding {}: starts 0, binding revision {}, item revision {}",
                record.binding, record.binding_revision, record.item_revision
            )),
            "{}",
            describe(&output)
        );
    }
    assert!(
        text.contains("awaits: record unresolved of epoch 1, ledger epoch 1, verdict unresolved"),
        "{}",
        describe(&output)
    );

    // A reconciliation that names no witness directory: the store's own
    // refusal, exit 1. Not a byte of the store changed by any run so far.
    let output = verb(&unwitnessed);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert!(
        stdout(&output).contains("REFUSED (witness_not_held)"),
        "{}",
        describe(&output)
    );
    assert_eq!(
        std::fs::read(&store_file).expect("the store file"),
        bytes,
        "the usage error, the refused runs and the dry runs wrote nothing to the store"
    );

    // The reconciliation of the first record through the witness, as JSON.
    let mut json = statement.clone();
    json.push("--json");
    let output = verb(&json);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    let report: Value = serde_json::from_str(&stdout(&output)).expect("the JSON report");
    assert_eq!(report["format"], "meerkat-meta.storage-reconcile-attention");
    let reconciled = &report["records"][0];
    assert_eq!(reconciled["reconciled"], true, "{report:#}");
    assert_eq!(
        reconciled["before"]["attention_weighing"]["record"],
        "unresolved"
    );
    assert_eq!(
        reconciled["after"]["attention_weighing"]["record"],
        "baselined"
    );
    assert_eq!(reconciled["after"]["attention_weighing"]["starts"], 0);
    assert_eq!(
        reconciled["after"]["attention_weighing"]["item_revision"],
        first.item_revision
    );
    assert_eq!(
        reconciled["after"]["attention_weighing"]["verdict"],
        "up_to_date"
    );
    assert_eq!(
        reconciled["after"]["attention_weighing"]["reconciliations"][0]["principal"],
        "operator@host"
    );
    assert!(reconciled["refusal"].is_null(), "{report:#}");

    // The same reconciliation again: the machine's refusal, exit 1.
    let output = verb(&statement);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    let text = stdout(&output);
    assert!(
        text.contains("REFUSED (machine_refused)"),
        "{}",
        describe(&output)
    );
    assert!(
        text.contains("before: record baselined, starts 0"),
        "{}",
        describe(&output)
    );

    // Every record that still awaits: the second one, reconciled by one
    // run; a run after it finds none.
    let output = verb(&every_applied);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    let text = stdout(&output);
    assert!(
        text.contains("1 record(s) await a reconciliation"),
        "{}",
        describe(&output)
    );
    assert!(
        text.contains(&format!("binding {}: starts 0", second.binding)),
        "{}",
        describe(&output)
    );
    assert!(
        text.contains("reconciled 1 of 1 record(s)"),
        "{}",
        describe(&output)
    );
    let output = verb(&every_applied);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    assert!(
        stdout(&output).contains("0 record(s) await a reconciliation"),
        "{}",
        describe(&output)
    );
}
