#![allow(clippy::expect_used, clippy::panic)]

//! Exercise the actual declared invariant and generated model. Mutations are
//! confined to disposable generated models, never the canonical declaration.
use super::*;
use tempfile::tempdir;

const CLOSED: &str = "live_closed_channels_are_revoked_and_unbound";

fn budget() -> TlcRunBudget {
    TlcRunBudget {
        workers: 4,
        cap: Duration::from_mins(3),
        gc_threads: Some(4),
        heap_mb: Some(10240),
    }
}
fn declared(dir: &Path, direct_close: bool) {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    assert!(schema.invariants.iter().any(|i| i.name == CLOSED));
    let artifacts = meerkat_machine_codegen::render_machine_verification_artifacts(&schema)
        .expect("render current declared schema");
    let (companion, config) = profile(
        &artifacts.model,
        &artifacts.exclusivity_model,
        &artifacts.exclusivity_ci_cfg,
    )
    .expect("original witness");
    assert!(artifacts.model.contains(&format!("{CLOSED} ==")));
    assert_eq!(config.matches(&format!("  {CLOSED}\n")).count(), 1);
    fs::write(dir.join("model.tla"), artifacts.model).expect("declared model");
    fs::write(dir.join("exclusivity.tla"), companion).expect("original actions");
    fs::write(dir.join("exclusivity-context-deferral.cfg"), config).expect("declared config");
    if direct_close {
        let path = dir.join("exclusivity.tla");
        let spec = fs::read_to_string(&path).expect("companion");
        let start = spec.find("\nExclusivityNext ==").expect("next");
        let end = start + 1 + spec[start + 1..].find("\n\n").expect("end of next");
        // Close a bound channel before any other action revokes its ID. This
        // makes the omission of RecordLiveCloseClosed's revoke observable.
        let next = r#"
ExclusivityNext ==
    \/ (model_step_count = 0 /\ Checked_Initialize)
    \/ (model_step_count = 1 /\ Checked_RegisterSessionIdle("sessionid_1", None, {}))
    \/ (model_step_count = 2 /\ Checked_ResolveLiveOpenAdmissionAcceptedIdle("sessionid_1", "channel_a", "identity_1", None))
    \/ (model_step_count = 3 /\ Checked_RecordLiveCloseClosedIdle("sessionid_1", "channel_a", 1))
    \/ (model_step_count >= 4 /\ Checked_DeferLiveCloseSettlementIdle("sessionid_1", "channel_a"))
    \/ (model_step_count >= 4 /\ Checked_ResolveLiveCloseSettlementIdle("sessionid_1", "channel_a"))
"#;
        fs::write(path, format!("{}{next}{}", &spec[..start], &spec[end..]))
            .expect("original-action direct close schedule");
    }
}
fn mutate(dir: &Path, old: &str, new: &str) {
    let path = dir.join("model.tla");
    let text = fs::read_to_string(&path).expect("model");
    let start = text
        .find("\nRecordLiveCloseClosedIdle(")
        .expect("close operator")
        + 1;
    let end = start + text[start..].find("\n\n").expect("end");
    let body = &text[start..end];
    assert_eq!(body.matches(old).count(), 1);
    fs::write(
        path,
        format!(
            "{}{}{}",
            &text[..start],
            body.replacen(old, new, 1),
            &text[end..]
        ),
    )
    .expect("mutant");
}
fn failed_invariant(found: TlcCapture) {
    let error = found.result.expect_err("reachable mutant fails");
    assert!(matches!(
        error.downcast_ref::<super::super::TlcRunError>(),
        Some(super::super::TlcRunError::Failed { .. })
    ));
    assert!(
        found
            .output
            .contains(&format!("Invariant {CLOSED} is violated")),
        "{}",
        found.output
    );
}
#[test]
fn live_context_deferral_closed_declared_tlc_preserves_all_existing_actions() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let dir = tempdir().expect("directory");
    declared(dir.path(), false);
    let checked = capture(dir.path(), budget());
    let counters = checked.result.expect("TLC positive").expect("coverage");
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    ensure_coverage(
        &machine_exclusivity_transition_names(&schema).expect("wrappers"),
        &counters,
    )
    .expect("all39 actions remain covered");
}
#[test]
fn live_context_deferral_closed_declared_tlc_direct_close_and_omission_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for omission in [None, Some("unbind"), Some("revoke"), Some("wrong_identity")] {
        let dir = tempdir().expect("directory");
        declared(dir.path(), true);
        match omission {
            None => {
                let checked = capture(dir.path(), budget());
                let coverage = checked
                    .result
                    .expect("direct close passes")
                    .expect("counters");
                let wrappers = machine_exclusivity_transition_names(
                    &meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine(),
                )
                .expect("wrappers");
                for action in [
                    "ResolveLiveOpenAdmissionAcceptedIdle",
                    "RecordLiveCloseClosedIdle",
                ] {
                    assert!(
                        coverage
                            .counts_by_operator
                            .get(&wrappers[action])
                            .is_some_and(|c| c.evaluations > 0),
                        "missing{action}:{}",
                        checked.output
                    );
                }
            }
            Some("unbind") => {
                mutate(
                    dir.path(),
                    "live_channel_session_by_channel' = MapRemove(live_channel_session_by_channel, channel_id)",
                    "live_channel_session_by_channel' = live_channel_session_by_channel",
                );
                failed_invariant(capture(dir.path(), budget()));
            }
            Some("revoke") => {
                mutate(
                    dir.path(),
                    "live_revoked_execution_channels' = (live_revoked_execution_channels \\cup {channel_id})",
                    "live_revoked_execution_channels' = live_revoked_execution_channels",
                );
                failed_invariant(capture(dir.path(), budget()));
            }
            Some("wrong_identity") => {
                mutate(
                    dir.path(),
                    "live_channel_session_by_channel' = MapRemove(live_channel_session_by_channel, channel_id)",
                    "live_channel_session_by_channel' = MapRemove(live_channel_session_by_channel, \"channel_b\")",
                );
                failed_invariant(capture(dir.path(), budget()));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn live_context_deferral_closed_declared_tlc_missing_unbind_reopens_the_actual_custody_pair() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for check_declared in [true, false] {
        let dir = tempdir().expect("directory");
        declared(dir.path(), false);
        mutate(
            dir.path(),
            "live_channel_session_by_channel' = MapRemove(live_channel_session_by_channel, channel_id)",
            "live_channel_session_by_channel' = live_channel_session_by_channel",
        );
        if !check_declared {
            let path = dir.path().join("exclusivity-context-deferral.cfg");
            let cfg = fs::read_to_string(&path).expect("config");
            let line = format!("  {CLOSED}\n");
            assert_eq!(cfg.matches(&line).count(), 1);
            fs::write(path, cfg.replacen(&line, "", 1)).expect("omit only declared check");
        }
        let checked = capture(dir.path(), budget());
        if check_declared {
            failed_invariant(checked);
        } else {
            let error = checked
                .result
                .expect_err("original ambiguity check rejects mutant");
            assert!(matches!(
                error.downcast_ref::<super::super::TlcRunError>(),
                Some(super::super::TlcRunError::Failed { .. })
            ));
            assert!(
                checked
                    .output
                    .contains("Invariant NoAmbiguousTransition is violated"),
                "{}",
                checked.output
            );
        }
    }
}
