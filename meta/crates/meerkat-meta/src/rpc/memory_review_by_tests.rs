//! Review-by times through the host's memory methods: what `remember` and
//! `update` set, move and clear by `review_by_ms`, what a manifest and a
//! recall show of a time, and what a request that names none is answered.

use super::candidate_launch_refusal;
use super::tests::{agent_memory_call, agent_memory_rig};
use crate::{IdentityFirstContext, UnifiedRuntime};
use serde_json::{Value, json};
use std::time::Duration;

const IDENTITY: &str = "identity:desk";
const REALM: &str = "team";

/// A time that has passed, and one that has not.
const PAST: u64 = 1_000;
const FUTURE: u64 = 4_102_444_800_000;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// The params of a call for [`IDENTITY`] in [`REALM`] with `extra` among
/// them.
fn params(extra: Value) -> Value {
    let mut params = json!({"identity": IDENTITY, "realm": REALM});
    if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        params.extend(extra.clone());
    }
    params
}

/// The string `member` of a call's result.
fn result_text(
    response: &Value,
    member: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    Ok(response["result"][member]
        .as_str()
        .ok_or_else(|| format!("the answer names `{member}`: {response:#?}"))?
        .to_string())
}

/// The rows of a full manifest, as `(record_id, review_by_ms member)`, in
/// the manifest's order.
async fn manifest_rows(
    runtime: &UnifiedRuntime,
    identity_ctx: &IdentityFirstContext,
) -> Result<Vec<(String, Value)>, Box<dyn std::error::Error + Send + Sync>> {
    let manifest = agent_memory_call(
        runtime,
        identity_ctx,
        "meta/agent_memory/manifest",
        params(json!({"tier": "full"})),
    )
    .await?;
    let rows = manifest["result"]["records"]
        .as_array()
        .ok_or_else(|| format!("the manifest answers rows: {manifest:#?}"))?;
    rows.iter()
        .map(|row| {
            let record_id = row["record_id"]
                .as_str()
                .ok_or_else(|| format!("a row names its record: {row}"))?;
            Ok((
                record_id.to_string(),
                row.get("review_by_ms").cloned().unwrap_or(Value::Null),
            ))
        })
        .collect()
}

/// The record ids a recall of the newest records answers, in its order.
async fn recalled(
    runtime: &UnifiedRuntime,
    identity_ctx: &IdentityFirstContext,
) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
    let recall = agent_memory_call(
        runtime,
        identity_ctx,
        "meta/agent_memory/recall",
        params(json!({"selection": "always"})),
    )
    .await?;
    let records = recall["result"]["records"]
        .as_array()
        .ok_or_else(|| format!("the recall answers records: {recall:#?}"))?;
    Ok(records
        .iter()
        .filter_map(|record| record["record_id"].as_str().map(str::to_string))
        .collect())
}

/// The record ids a full manifest lists, in its order.
async fn listed(
    runtime: &UnifiedRuntime,
    identity_ctx: &IdentityFirstContext,
) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
    Ok(manifest_rows(runtime, identity_ctx)
        .await?
        .into_iter()
        .map(|(record_id, _)| record_id)
        .collect())
}

/// The one record a recall by `record_id` answers.
async fn recalled_record(
    runtime: &UnifiedRuntime,
    identity_ctx: &IdentityFirstContext,
    record_id: &str,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let recall = agent_memory_call(
        runtime,
        identity_ctx,
        "meta/agent_memory/recall",
        params(json!({"record_id": record_id})),
    )
    .await?;
    match recall["result"]["records"].as_array().map(Vec::as_slice) {
        Some([record]) => Ok(record.clone()),
        _ => Err(format!("the recall answers the one record: {recall:#?}").into()),
    }
}

/// One `meta/agent_memory/update` of `record_id` that rewrites its title and
/// `body` and carries `extra` among its params.
async fn updated(
    runtime: &UnifiedRuntime,
    identity_ctx: &IdentityFirstContext,
    record_id: &str,
    body: &str,
    extra: Value,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let mut request = json!({
        "record_id": record_id,
        "title": "Harbour rota",
        "body": body,
    });
    if let (Some(request), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
        request.extend(extra.clone());
    }
    agent_memory_call(
        runtime,
        identity_ctx,
        "meta/agent_memory/update",
        params(request),
    )
    .await
}

/// A request that names no `review_by_ms` is answered as it always was: a
/// remember, an update, a manifest row and a recalled record carry no
/// member of a time.
#[tokio::test]
async fn a_request_that_names_no_time_is_answered_without_one() -> TestResult {
    let temp_dir = tempfile::tempdir()?;
    let (runtime, identity_ctx, _provider) =
        agent_memory_rig(&temp_dir, "rpc-agent-memory-review-by-none", IDENTITY).await?;

    let remembered = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/remember",
        params(json!({"title": "Harbour office", "body": "The harbour office opens at nine."})),
    )
    .await?;
    let record_id = result_text(&remembered, "record_id")?;
    let updated = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/update",
        params(json!({
            "record_id": record_id,
            "title": "Harbour office",
            "body": "The harbour office opens at ten.",
        })),
    )
    .await?;
    assert!(updated["error"].is_null(), "{updated:#?}");
    let manifest = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/manifest",
        params(json!({"tier": "full"})),
    )
    .await?;
    let recalled = recalled_record(&runtime, &identity_ctx, &record_id).await?;

    for (name, answer) in [
        ("remember", &remembered["result"]),
        ("update", &updated["result"]),
        ("manifest row", &manifest["result"]["records"][0]),
        ("recalled record", &recalled),
    ] {
        let members = answer
            .as_object()
            .ok_or_else(|| format!("{name} answers an object: {answer}"))?;
        assert!(
            !members.keys().any(|member| member.starts_with("review_by")),
            "{name} carries no member of a time: {answer}"
        );
    }
    Ok(())
}

/// A remember sets the time it names. An update moves it, keeps it where it
/// names none, and clears it with `null`. The answer of each carries the
/// time the record holds then, and a manifest row and a recalled record
/// carry it where the record holds one.
#[tokio::test]
async fn remember_and_update_set_move_keep_and_clear_a_time() -> TestResult {
    let temp_dir = tempfile::tempdir()?;
    let (runtime, identity_ctx, _provider) =
        agent_memory_rig(&temp_dir, "rpc-agent-memory-review-by-set", IDENTITY).await?;

    let remembered = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/remember",
        params(json!({
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
            "review_by_ms": FUTURE,
        })),
    )
    .await?;
    assert_eq!(
        remembered["result"]["review_by_ms"],
        json!(FUTURE),
        "{remembered:#?}"
    );
    let record_id = result_text(&remembered, "record_id")?;
    assert_eq!(
        manifest_rows(&runtime, &identity_ctx).await?,
        vec![(record_id.clone(), json!(FUTURE))]
    );
    assert_eq!(
        recalled_record(&runtime, &identity_ctx, &record_id).await?["review_by_ms"],
        json!(FUTURE)
    );

    // Moved.
    let moved = updated(
        &runtime,
        &identity_ctx,
        &record_id,
        "The harbour rota changes in June.",
        json!({"review_by_ms": PAST}),
    )
    .await?;
    assert_eq!(moved["result"]["review_by_ms"], json!(PAST), "{moved:#?}");
    assert_eq!(result_text(&moved, "record_id")?, record_id);
    assert_eq!(
        manifest_rows(&runtime, &identity_ctx).await?,
        vec![(record_id.clone(), json!(PAST))],
        "the time is the record's, under its new revision"
    );
    assert_eq!(
        recalled_record(&runtime, &identity_ctx, &record_id).await?["review_by_ms"],
        json!(PAST)
    );

    // Kept: an update that names no time leaves it, and answers none.
    let kept = updated(
        &runtime,
        &identity_ctx,
        &record_id,
        "The harbour rota changes in July.",
        json!({}),
    )
    .await?;
    assert!(kept["error"].is_null(), "{kept:#?}");
    assert!(kept["result"].get("review_by_ms").is_none(), "{kept:#?}");
    assert_eq!(
        manifest_rows(&runtime, &identity_ctx).await?,
        vec![(record_id.clone(), json!(PAST))]
    );

    // Cleared.
    let cleared = updated(
        &runtime,
        &identity_ctx,
        &record_id,
        "The harbour rota changes in August.",
        json!({"review_by_ms": null}),
    )
    .await?;
    assert_eq!(
        cleared["result"].get("review_by_ms"),
        Some(&Value::Null),
        "the answer says the record holds no time now: {cleared:#?}"
    );
    assert_eq!(
        manifest_rows(&runtime, &identity_ctx).await?,
        vec![(record_id.clone(), Value::Null)]
    );
    assert!(
        recalled_record(&runtime, &identity_ctx, &record_id)
            .await?
            .get("review_by_ms")
            .is_none(),
        "a record that holds no time is recalled without the member"
    );
    Ok(())
}

/// A recall and a manifest place a record whose time has passed after the
/// others, and still answer it.
#[tokio::test]
async fn a_record_past_its_time_is_answered_after_the_others() -> TestResult {
    let temp_dir = tempfile::tempdir()?;
    let (runtime, identity_ctx, _provider) =
        agent_memory_rig(&temp_dir, "rpc-agent-memory-review-by-order", IDENTITY).await?;

    let older = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/remember",
        params(json!({"title": "Harbour crane", "body": "The harbour crane is serviced in May."})),
    )
    .await?;
    let older = result_text(&older, "record_id")?;
    // The two records are written a few milliseconds apart, so that the
    // second is the newer one whatever the clock's step.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let newer = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/remember",
        params(json!({"title": "Harbour office", "body": "The harbour office opens at nine."})),
    )
    .await?;
    let newer = result_text(&newer, "record_id")?;

    let newest_first = vec![newer.clone(), older.clone()];
    assert_eq!(recalled(&runtime, &identity_ctx).await?, newest_first);
    assert_eq!(listed(&runtime, &identity_ctx).await?, newest_first);

    // The newer record is rewritten with a time that has passed: it is the
    // newest still, and comes last.
    let dated = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/update",
        params(json!({
            "record_id": newer,
            "title": "Harbour office",
            "body": "The harbour office opens at nine.",
            "review_by_ms": PAST,
        })),
    )
    .await?;
    assert_eq!(dated["result"]["review_by_ms"], json!(PAST), "{dated:#?}");
    let past_last = vec![older, newer];
    assert_eq!(recalled(&runtime, &identity_ctx).await?, past_last);
    assert_eq!(listed(&runtime, &identity_ctx).await?, past_last);
    Ok(())
}

/// A `review_by_ms` that is neither a time nor `null` is refused as invalid
/// params before anything is written.
#[tokio::test]
async fn a_review_by_ms_that_is_no_time_is_refused_and_writes_nothing() -> TestResult {
    let temp_dir = tempfile::tempdir()?;
    let (runtime, identity_ctx, _provider) =
        agent_memory_rig(&temp_dir, "rpc-agent-memory-review-by-refused", IDENTITY).await?;

    for no_time in [json!("2031-05-06"), json!(-5), json!(1.5), json!(true)] {
        let refused = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/remember",
            params(json!({
                "title": "Harbour rota",
                "body": "The harbour rota changes in May.",
                "review_by_ms": no_time,
            })),
        )
        .await?;
        assert_eq!(
            refused["error"]["code"],
            json!(-32602),
            "{no_time}: {refused:#?}"
        );
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("review_by_ms")),
            "{no_time}: {refused:#?}"
        );
    }
    assert_eq!(
        manifest_rows(&runtime, &identity_ctx).await?,
        Vec::new(),
        "nothing was written"
    );
    Ok(())
}

/// Where the realm's storage of the times is of a later version than this
/// build knows, as a step back from a later release leaves it, the host's
/// writes go on. A remember and an update that name a time write their
/// record and answer, typed, that the time was not stored, with both
/// versions in the reason. A manifest row and a recalled record carry no
/// time.
#[tokio::test]
async fn a_later_storage_of_the_times_is_answered_typed_and_reads_go_on() -> TestResult {
    let temp_dir = tempfile::tempdir()?;
    let (runtime, identity_ctx, _provider) =
        agent_memory_rig(&temp_dir, "rpc-agent-memory-review-by-later", IDENTITY).await?;

    let remembered = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/remember",
        params(json!({
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
            "review_by_ms": FUTURE,
        })),
    )
    .await?;
    assert_eq!(
        remembered["result"]["review_by_ms"],
        json!(FUTURE),
        "{remembered:#?}"
    );
    let record_id = result_text(&remembered, "record_id")?;

    // The later release's step on the realm file: a column this build does
    // not know, and the ledger row at that release's version.
    let realm_file = temp_dir
        .path()
        .join("agent-memory")
        .join(format!("{REALM}.sqlite3"));
    let later_release = rusqlite::Connection::open(&realm_file)?;
    later_release.execute_batch(
        "ALTER TABLE memory_review_by ADD COLUMN reviewed_by TEXT; \
         UPDATE meerkat_schema SET version = 2 WHERE domain = 'meta-memory-review-by';",
    )?;
    drop(later_release);

    let moved = updated(
        &runtime,
        &identity_ctx,
        &record_id,
        "The harbour rota changes in June.",
        json!({"review_by_ms": PAST}),
    )
    .await?;
    let cleared = updated(
        &runtime,
        &identity_ctx,
        &record_id,
        "The harbour rota changes in July.",
        json!({"review_by_ms": null}),
    )
    .await?;
    let second = agent_memory_call(
        &runtime,
        &identity_ctx,
        "meta/agent_memory/remember",
        params(json!({
            "title": "Harbour office",
            "body": "The harbour office opens at nine.",
            "review_by_ms": FUTURE,
        })),
    )
    .await?;
    for (name, answer) in [
        ("an update that moves the time", &moved),
        ("an update that clears the time", &cleared),
        ("a remember that sets a time", &second),
    ] {
        assert!(
            answer["error"].is_null(),
            "{name} writes its record: {answer:#?}"
        );
        let result = &answer["result"];
        assert!(
            result.get("review_by_ms").is_none(),
            "{name} answers no time: {answer:#?}"
        );
        assert_eq!(
            result["review_by_not_stored_kind"],
            json!("storage_of_a_later_version"),
            "{name}: {answer:#?}"
        );
        let reason = result["review_by_not_stored"]
            .as_str()
            .ok_or_else(|| format!("{name} says why: {answer:#?}"))?;
        assert!(
            reason.contains("version 2") && reason.contains("version 1"),
            "{name}: {reason}"
        );
    }

    // Reads go on, without a time.
    let rows = manifest_rows(&runtime, &identity_ctx).await?;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|(_, time)| time.is_null()), "{rows:?}");
    assert!(
        recalled_record(&runtime, &identity_ctx, &record_id)
            .await?
            .get("review_by_ms")
            .is_none(),
        "a recalled record carries no time"
    );
    Ok(())
}

/// A candidate launch refuses `remember` and `update` before anything is
/// read or written, and a `review_by_ms` among their params changes nothing
/// of that: the refusal is the one a request without a time gets. So no
/// time is set, moved or cleared on a candidate launch through the host's
/// methods, and the storage of the times is never made there. It is the
/// refusal the dispatch answers with, read here at the function it calls.
#[test]
fn a_candidate_launch_refuses_a_write_that_names_a_time_as_one_that_names_none() {
    for method in ["meta/agent_memory/remember", "meta/agent_memory/update"] {
        let refusal = |request: Value| {
            candidate_launch_refusal(false, None, method, &request, json!(7))
                .and_then(|refusal| refusal.error)
                .map(|error| (error.code, error.data, error.message))
        };
        let without_a_time = refusal(params(json!({
            "memory_id": "mem-1",
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
        })));
        assert_eq!(
            without_a_time
                .as_ref()
                .map(|(code, data, _)| (*code, data.clone())),
            Some((
                crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE,
                Some(json!({ "kind": "candidate_launch" }))
            )),
            "{method}"
        );
        for time in [json!(FUTURE), json!(PAST), Value::Null] {
            assert_eq!(
                refusal(params(json!({
                    "memory_id": "mem-1",
                    "title": "Harbour rota",
                    "body": "The harbour rota changes in May.",
                    "review_by_ms": time,
                }))),
                without_a_time,
                "{method} with review_by_ms {time}"
            );
        }
        assert!(
            candidate_launch_refusal(
                true,
                None,
                method,
                &params(json!({"review_by_ms": FUTURE})),
                json!(7)
            )
            .is_none(),
            "an authoritative launch serves {method}"
        );
    }
}
