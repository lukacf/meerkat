//! Rows for a deployment's guidance to the steward: the prompts a dream
//! sends and the run detail it keeps.

use super::tests::{
    REALM, build_fixture, empty_consolidate, empty_gather, identity_scope, json_reply, seed_active,
};
use super::*;
use crate::memory::capabilities::MemoryPanelStore;

/// The sha256 of the prompt bundle the last release embedded, in hex.
const RELEASED_BUNDLE_SHA256: &str =
    "faea4905fa625743f3018498506449bae3ab5de28fb84783a7804ecadcb2abe5";

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// A dream of a steward that was given no guidance sends the prompts the
/// last release sent: each phase of the embedded bundle, byte for byte,
/// with its placeholders filled, and nothing before, between or after. The
/// dream here runs the three phases that read records: gather, consolidate
/// and one exit interview.
#[tokio::test]
async fn a_dream_without_guidance_sends_the_released_prompts() {
    assert_eq!(
        sha256_hex(EMBEDDED_PROMPT_V0),
        RELEASED_BUNDLE_SHA256,
        "the embedded prompt bundle is not the released one"
    );
    let interview = json_reply(serde_json::json!([
        {"record_id": "mem-r1", "verdict": "keep", "rationale": "history"}
    ]));
    let fixture = build_fixture(vec![empty_gather(), empty_consolidate(), interview], vec![]);
    seed_active(
        &fixture.store,
        "mem-w1",
        &identity_scope("identity:worker"),
        "Deploys go out on Tuesdays",
        "the release train leaves on Tuesday",
    )
    .await;
    seed_active(
        &fixture.store,
        "mem-r1",
        &identity_scope("identity:retiree"),
        "Rollback steps",
        "revert, then redeploy the last tag",
    )
    .await;
    fixture
        .engine
        .note_identity_retired("identity:retiree", Some("sess-r"), "retire")
        .await;

    // What the dream is about to read, rendered by the engine's own parts.
    let partition = DreamPartition::new(DreamSlice::Realm);
    let orient = fixture.engine.orient(&partition).await.expect("orient");
    let signals = fixture
        .engine
        .gather_signals(&partition)
        .await
        .expect("signals");
    let signals = fixture.engine.render_signals(&signals);
    let mob_context = fixture.engine.render_mob_context_for(&partition);

    let outcome = fixture.engine.dream_now().await;
    assert!(matches!(outcome, DreamOutcome::Completed(_)), "{outcome:?}");

    let profile = StewardProfile::embedded_default();
    let gather = profile
        .phase_template("gather")
        .expect("gather phase")
        .replace("{{overview}}", &orient.text)
        .replace("{{signals}}", &signals)
        .replace("{{request_budget}}", &MAX_GATHER_REQUESTS.to_string());
    let consolidate = eval::render_consolidate_prompt(
        &profile,
        &mob_context,
        &orient.text,
        &signals,
        "(no usage audit this dream)",
        "(nothing gathered)",
    )
    .expect("consolidate phase");
    let harvest = profile
        .phase_template("harvest")
        .expect("harvest phase")
        .replace("{{mob_context}}", &mob_context)
        .replace(
            "{{identity}}",
            "identity 'identity:retiree' (retired: retire)",
        )
        .replace(
            "{{records}}",
            "- mem-r1 [fact] 'Rollback steps': revert, then redeploy the last tag\n",
        );
    assert_eq!(fixture.llm.prompts(), vec![gather, consolidate, harvest]);
}

/// The run detail a dream without guidance keeps, and files with its
/// completed event, holds the three members the last release wrote and no
/// other.
#[tokio::test]
async fn a_dream_without_guidance_writes_the_released_run_detail() {
    let fixture = build_fixture(vec![empty_gather(), empty_consolidate()], vec![]);
    fixture.engine.note_session_completed();
    let outcome = fixture.engine.dream_now().await;
    let DreamOutcome::Completed(run) = outcome else {
        panic!("the dream must complete: {outcome:?}");
    };

    let sheets = MemoryPanelStore::dream_runs(&*fixture.store, REALM, 4)
        .await
        .expect("dream runs");
    assert_eq!(sheets.len(), 1, "{sheets:?}");
    let kept: serde_json::Value =
        serde_json::from_str(&sheets[0].detail).expect("a completed run's detail is JSON");
    assert_eq!(kept, run.detail());
    let mut members: Vec<&str> = kept
        .as_object()
        .expect("the detail is an object")
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(members, vec!["phases", "skips", "verdicts"]);

    let events = fixture
        .events
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let filed: Vec<&serde_json::Value> = events
        .iter()
        .filter_map(|event| match event {
            MemoryTimelineEvent::DreamCompleted { detail, .. } => Some(detail),
            _ => None,
        })
        .collect();
    assert_eq!(filed, vec![&kept]);
}
