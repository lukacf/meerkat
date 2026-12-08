//! Rows for `meta/agent_memory/verdicts` and `meta/agent_memory/keep`: what
//! a host's request is answered, over the bundled store.

use std::error::Error;
use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::identity_first::{
    AgentIdentity, AgentMemoryConfig, AgentMemoryError, AgentMemoryProvider,
    AgentMemoryRecallRequest, AgentMemoryRecord, AgentMemoryRuntimeInjector, DurabilityPolicy,
    IdentityRuntime, IdentityRuntimeConfig, LocalContinuityStore, LocalLeaseProvider,
    NewAgentMemory,
};
use crate::memory::capabilities::{DreamAuditVerdict, StewardStore};
use crate::memory::sqlite_store::SqliteAgentMemoryStore;
use crate::memory::verdicts::{ReadResolution, VerdictResolution};

const REALM: &str = "default";
const GARDENER: &str = "gardener";
const BAKER: &str = "baker";
/// What the steward's usage audit says of each record it judges here.
const STEWARDS_WORDS: &str = "the replies never leaned on this one";

async fn identities_over(
    provider: Arc<dyn AgentMemoryProvider>,
) -> Result<IdentityRuntime, Box<dyn Error>> {
    let identities = IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: "verdict-rows".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: None,
        default_timeout: None,
    });
    identities
        .set_agent_memory(Some(AgentMemoryRuntimeInjector::new(
            provider,
            AgentMemoryConfig::default(),
        )))
        .await;
    Ok(identities)
}

/// A host over the bundled store. No identity is registered: the two calls
/// name a scope, as a purge does.
struct Host {
    identities: IdentityRuntime,
    store: Arc<SqliteAgentMemoryStore>,
    _dir: tempfile::TempDir,
}

impl Host {
    async fn new() -> Result<Self, Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let store = Arc::new(SqliteAgentMemoryStore::open(dir.path())?);
        let provider: Arc<dyn AgentMemoryProvider> = store.clone();
        Ok(Self {
            identities: identities_over(provider).await?,
            store,
            _dir: dir,
        })
    }

    /// `count` records of `identity`, in the order they were written.
    async fn written(
        &self,
        identity: &str,
        what: &str,
        count: usize,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        let identity = AgentIdentity::parse(identity)
            .map_err(|err| std::io::Error::other(format!("the identity should parse: {err}")))?;
        let mut revisions = Vec::with_capacity(count);
        for nth in 0..count {
            revisions.push(
                self.store
                    .remember(
                        REALM,
                        &identity,
                        NewAgentMemory {
                            title: format!("{what} {nth}"),
                            body: format!("{what} {nth} is looked after in its own week."),
                            tags: vec!["plot".to_string()],
                        },
                    )
                    .await?
                    .memory_id,
            );
        }
        Ok(revisions)
    }

    /// One dream run's dead-weight verdicts on `revisions`.
    async fn judged(&self, run_id: &str, revisions: &[String]) -> Result<(), Box<dyn Error>> {
        self.store
            .save_dream_audit_verdicts(
                REALM,
                run_id,
                revisions
                    .iter()
                    .map(|revision| {
                        (
                            revision.clone(),
                            "dead_weight".to_string(),
                            STEWARDS_WORDS.to_string(),
                        )
                    })
                    .collect(),
            )
            .await?;
        Ok(())
    }

    async fn verdicts(&self, params: Value) -> JsonRpcResponse {
        handle_verdicts(&self.identities, &params, json!(1)).await
    }

    async fn keep(&self, params: Value) -> JsonRpcResponse {
        handle_keep(&self.identities, &params, json!(1)).await
    }

    /// The one verdict on `revision`, settled or not.
    fn verdict_on(&self, revision: &str) -> Result<DreamAuditVerdict, Box<dyn Error>> {
        let rows = self.store.verdict_rows_in_tests(REALM)?;
        let mut on_the_revision = rows.into_iter().filter(|row| row.record_id == revision);
        match (on_the_revision.next(), on_the_revision.next()) {
            (Some(row), None) => Ok(row),
            _ => Err(format!("one verdict stands on {revision}").into()),
        }
    }
}

fn answered(response: JsonRpcResponse) -> Result<Value, Box<dyn Error>> {
    match (response.result, response.error) {
        (Some(result), None) => Ok(result),
        (_, error) => Err(format!("the call is answered: {error:?}").into()),
    }
}

/// The code and the message a call was refused with.
fn refused(response: JsonRpcResponse) -> Result<(i64, String), Box<dyn Error>> {
    match (response.result, response.error) {
        (None, Some(error)) => {
            assert!(error.data.is_none(), "{:?}", error.data);
            Ok((error.code, error.message))
        }
        (result, _) => Err(format!("the call is refused: {result:?}").into()),
    }
}

fn ids(page: &Value, member: &str) -> Vec<String> {
    page["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| record[member].as_str().map(str::to_string))
        .collect()
}

/// A host reads the open verdicts of an identity in pages: the record that
/// has waited longest first, each whole with its usage and the steward's
/// own words, and nothing of another identity.
#[tokio::test]
async fn a_host_reads_the_open_verdicts_of_an_identity_in_pages() -> Result<(), Box<dyn Error>> {
    let host = Host::new().await?;
    let beds = host.written(GARDENER, "Bed", 5).await?;
    let loaves = host.written(BAKER, "Loaf", 1).await?;
    host.judged("dream-1", &beds[..2]).await?;
    host.judged("dream-1", &loaves).await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    host.judged("dream-2", &beds[1..3]).await?;

    let first = answered(
        host.verdicts(json!({"identity": GARDENER, "limit": 2}))
            .await,
    )?;
    assert_eq!(first["records"].as_array().map(Vec::len), Some(2));
    let cursor = first["next_cursor"]
        .as_str()
        .ok_or("a page that is not the last answers a cursor")?;
    let last = answered(
        host.verdicts(json!({"identity": GARDENER, "limit": 2, "cursor": cursor}))
            .await,
    )?;
    assert_eq!(last["next_cursor"], Value::Null);
    let mut listed = ids(&first, "record_id");
    listed.extend(ids(&last, "record_id"));
    let mut expected = beds[..3].to_vec();
    assert_eq!(listed.len(), 3);
    // The two the first dream judged come before the one only the second
    // dream judged.
    assert_eq!(listed[2], beds[2]);
    listed.sort();
    expected.sort();
    assert_eq!(listed, expected);

    let twice_judged = first["records"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(last["records"].as_array().into_iter().flatten())
        .find(|record| record["record_id"] == json!(beds[1]))
        .ok_or("the record two dreams judged is listed")?;
    assert_eq!(twice_judged["memory_id"], json!(beds[1]));
    assert_eq!(twice_judged["kind"], "fact");
    assert_eq!(twice_judged["title"], "Bed 1");
    assert_eq!(
        twice_judged["body"],
        "Bed 1 is looked after in its own week."
    );
    assert_eq!(twice_judged["tags"], json!(["plot"]));
    assert!(twice_judged["created_at_ms"].as_u64().is_some());
    assert!(twice_judged["updated_at_ms"].as_u64().is_some());
    assert_eq!(twice_judged["usage"]["injected_count"], 0);
    assert_eq!(twice_judged["usage"]["turn_injections"], 0);
    assert_eq!(twice_judged["usage"]["explicit_recall_count"], 0);
    assert_eq!(twice_judged["usage"]["last_injected_at_ms"], Value::Null);
    let verdicts = twice_judged["verdicts"]
        .as_array()
        .ok_or("a record lists its open verdicts")?;
    assert_eq!(
        verdicts
            .iter()
            .map(|verdict| (
                verdict["run_id"].as_str(),
                verdict["verdict"].as_str(),
                verdict["rationale"].as_str()
            ))
            .collect::<Vec<_>>(),
        vec![
            (Some("dream-1"), Some("dead_weight"), Some(STEWARDS_WORDS)),
            (Some("dream-2"), Some("dead_weight"), Some(STEWARDS_WORDS)),
        ]
    );

    // A page of the default size holds them all; another identity is listed
    // its own one record.
    let all = answered(host.verdicts(json!({"identity": GARDENER})).await)?;
    assert_eq!(all["records"].as_array().map(Vec::len), Some(3));
    assert_eq!(all["next_cursor"], Value::Null);
    let of_the_baker = answered(host.verdicts(json!({"identity": BAKER})).await)?;
    assert_eq!(ids(&of_the_baker, "record_id"), loaves);
    let of_nobody = answered(host.verdicts(json!({"identity": "orchard"})).await)?;
    assert_eq!(of_nobody, json!({"records": [], "next_cursor": null}));
    Ok(())
}

/// A host's keep settles the open verdicts of one record of the identity it
/// names, recorded as the application's or, where the request says so, as
/// that identity's. A record of another identity, an id no record has and a
/// forgotten record are answered alike, and nothing is settled.
#[tokio::test]
async fn a_host_keeps_a_record_as_the_application_or_as_the_member() -> Result<(), Box<dyn Error>> {
    let host = Host::new().await?;
    let beds = host.written(GARDENER, "Bed", 4).await?;
    host.judged("dream-1", &beds[..3]).await?;
    let before = host.store.verdict_rows_in_tests(REALM)?;

    for (identity, record_id) in [(BAKER, beds[0].as_str()), (GARDENER, "mem-no-such-record")] {
        let missing = answered(
            host.keep(json!({
                "identity": identity, "record_id": record_id, "reason": "it is mine to keep",
            }))
            .await,
        )?;
        assert_eq!(
            missing,
            json!({"record_id": record_id, "kept": false, "settled": 0})
        );
    }
    assert_eq!(host.store.verdict_rows_in_tests(REALM)?, before);

    let by_the_application = answered(
        host.keep(json!({
            "identity": GARDENER, "record_id": beds[0], "reason": "  still sown each spring ",
        }))
        .await,
    )?;
    assert_eq!(
        by_the_application,
        json!({"record_id": beds[0], "memory_id": beds[0], "kept": true, "settled": 1})
    );
    let settled = host.verdict_on(&beds[0])?;
    assert_eq!(
        ReadResolution::of_verdict(&settled),
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "still sown each spring".to_string(),
            resolved_by: MemoryAuthor::Application,
        }))
    );
    assert!(settled.resolved_at_ms.is_some());

    let by_the_member = answered(
        host.keep(json!({
            "identity": GARDENER, "record_id": beds[1], "reason": "the member said so",
            "resolver": "member",
        }))
        .await,
    )?;
    assert_eq!(by_the_member["settled"], 1);
    assert_eq!(
        ReadResolution::of_verdict(&host.verdict_on(&beds[1])?),
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "the member said so".to_string(),
            resolved_by: MemoryAuthor::Agent {
                identity: GARDENER.to_string(),
            },
        }))
    );

    // A record no verdict stands against is kept with nothing settled, and
    // the one verdict that was not answered stays open.
    let unjudged = answered(
        host.keep(json!({"identity": GARDENER, "record_id": beds[3], "reason": "it is fine"}))
            .await,
    )?;
    assert_eq!(
        unjudged,
        json!({"record_id": beds[3], "memory_id": beds[3], "kept": true, "settled": 0})
    );
    let open = answered(host.verdicts(json!({"identity": GARDENER})).await)?;
    assert_eq!(ids(&open, "record_id"), beds[2..3]);
    Ok(())
}

/// A request that is malformed is refused as invalid params and settles
/// nothing: one that names no identity, a cursor no page answered, a page
/// size out of range, a keep without its record or its reason, a resolver
/// that is neither of the two, and a reason the store refuses.
#[tokio::test]
async fn a_malformed_verdict_request_is_refused_as_invalid_params() -> Result<(), Box<dyn Error>> {
    let host = Host::new().await?;
    let beds = host.written(GARDENER, "Bed", 1).await?;
    host.judged("dream-1", &beds).await?;
    let before = host.store.verdict_rows_in_tests(REALM)?;

    for (params, told) in [
        (json!([]), "params must be a JSON object"),
        (json!({}), "identity"),
        (
            json!({"identity": GARDENER, "cursor": "not a cursor"}),
            "cursor",
        ),
        (json!({"identity": GARDENER, "cursor": 7}), "cursor"),
        (json!({"identity": GARDENER, "limit": 0}), "limit"),
        (json!({"identity": GARDENER, "limit": 33}), "limit"),
        (json!({"identity": GARDENER, "limit": "two"}), "limit"),
    ] {
        let (code, message) = refused(host.verdicts(params.clone()).await)?;
        assert_eq!(code, -32602, "{params}: {message}");
        assert!(message.contains(told), "{params}: {message}");
    }

    let keep = |with: Value| {
        let mut params = json!({
            "identity": GARDENER, "record_id": beds[0], "reason": "still sown each spring",
        });
        if let (Some(params), Some(with)) = (params.as_object_mut(), with.as_object()) {
            for (member, value) in with {
                if value.is_null() {
                    params.remove(member);
                } else {
                    params.insert(member.clone(), value.clone());
                }
            }
        }
        params
    };
    for (params, told) in [
        (json!("keep"), "params must be a JSON object"),
        (keep(json!({"identity": null})), "identity"),
        (keep(json!({"record_id": null})), "record_id"),
        (keep(json!({"record_id": "  "})), "record_id"),
        (keep(json!({"reason": null})), "reason"),
        (keep(json!({"reason": "   "})), "reason"),
        (keep(json!({"resolver": "steward"})), "resolver"),
        (keep(json!({"resolver": 1})), "resolver"),
        (
            keep(json!({"reason": "x".repeat(401)})),
            "at most 400 bytes",
        ),
        (
            keep(json!({"reason": "the shed log shows AKIAIOSFODNN7EXAMPLE"})),
            "secret pattern",
        ),
    ] {
        let (code, message) = refused(host.keep(params.clone()).await)?;
        assert_eq!(code, -32602, "{params}: {message}");
        assert!(message.contains(told), "{params}: {message}");
    }
    assert_eq!(host.store.verdict_rows_in_tests(REALM)?, before);
    Ok(())
}

/// Recall and nothing else: a provider that keeps no usage-audit verdicts.
struct KeepsNoVerdicts;

#[async_trait::async_trait]
impl AgentMemoryProvider for KeepsNoVerdicts {
    async fn recall(
        &self,
        _request: AgentMemoryRecallRequest,
    ) -> Result<Vec<AgentMemoryRecord>, AgentMemoryError> {
        Ok(Vec::new())
    }
}

/// Over a provider that keeps no verdicts the two calls answer that the
/// method is not there, and the provider says it supports neither; the
/// bundled store says it does.
#[tokio::test]
async fn a_provider_that_keeps_no_verdicts_serves_neither_call() -> Result<(), Box<dyn Error>> {
    assert!(!KeepsNoVerdicts.supports_verdict_review());
    let identities = identities_over(Arc::new(KeepsNoVerdicts)).await?;

    let (code, _) =
        refused(handle_verdicts(&identities, &json!({"identity": GARDENER}), json!(1)).await)?;
    assert_eq!(code, -32601);
    let (code, _) = refused(
        handle_keep(
            &identities,
            &json!({"identity": GARDENER, "record_id": "mem-1", "reason": "it is so"}),
            json!(1),
        )
        .await,
    )?;
    assert_eq!(code, -32601);

    let host = Host::new().await?;
    assert!(host.store.supports_verdict_review());
    Ok(())
}

/// A candidate launch refuses the keep, which writes the memory the
/// authoritative launch serves, and answers the read.
#[test]
fn a_candidate_launch_refuses_the_keep_and_answers_the_read() {
    assert!(crate::rpc::candidate_launch_refuses(
        KEEP_METHOD,
        &json!({}),
        None
    ));
    assert!(!crate::rpc::candidate_launch_refuses(
        VERDICTS_METHOD,
        &json!({}),
        None
    ));
}

/// Holds for review what an agent writes, as the write of a session that
/// read untrusted content is held.
struct HoldsWhatAnAgentWrites;

impl crate::memory::taint::LlmWriteGate for HoldsWhatAnAgentWrites {
    fn quarantine_reason(
        &self,
        author: &crate::memory::records::MemoryAuthor,
        _kind: crate::memory::staged::StagedBatchKind,
        _evidence: &[crate::memory::records::EvidenceRef],
    ) -> Option<String> {
        matches!(author, crate::memory::records::MemoryAuthor::Agent { .. })
            .then(|| "session tainted by an untrusted page".to_string())
    }
}

/// A host's keep that is recorded as the member's follows the member's
/// rule: where the store holds what that member writes for review, the keep
/// is not applied, the verdict stays open and the answer says so and why.
/// The application's keep, the default, is applied.
#[tokio::test]
async fn a_hosts_keep_as_the_member_is_not_applied_where_the_members_writes_are_held()
-> Result<(), Box<dyn Error>> {
    use crate::memory::capabilities::TaintableStore as _;

    let host = Host::new().await?;
    let beds = host.written(GARDENER, "Bed", 1).await?;
    host.judged("dream-1", &beds).await?;
    host.store
        .set_llm_write_gate(Arc::new(HoldsWhatAnAgentWrites));

    let answer = answered(
        host.keep(json!({
            "identity": GARDENER,
            "record_id": beds[0],
            "reason": "still sown each spring",
            "resolver": "member",
        }))
        .await,
    )?;
    assert_eq!(answer["kept"], json!(false), "{answer}");
    assert_eq!(answer["settled"], json!(0), "{answer}");
    assert_eq!(
        answer["not_applied"],
        json!({
            "kind": "writes_held",
            "reason": "session tainted by an untrusted page",
        }),
        "{answer}"
    );
    assert_eq!(answer["record_id"], json!(beds[0]), "{answer}");
    assert_eq!(
        answer["memory_id"],
        json!(beds[0]),
        "the version the keep was not applied to: {answer}"
    );
    assert_eq!(
        host.verdict_on(&beds[0])?.resolved_at_ms,
        None,
        "the verdict stays open"
    );
    // An id that names no record is answered as it is where nothing is
    // held: no record, and no word about what is held.
    let answer = answered(
        host.keep(json!({
            "identity": GARDENER,
            "record_id": "mem-no-record-has-this-id",
            "reason": "still sown each spring",
            "resolver": "member",
        }))
        .await,
    )?;
    assert_eq!(
        answer,
        json!({ "record_id": "mem-no-record-has-this-id", "kept": false, "settled": 0 })
    );

    let answer = answered(
        host.keep(json!({
            "identity": GARDENER,
            "record_id": beds[0],
            "reason": "still sown each spring",
        }))
        .await,
    )?;
    assert_eq!(answer["kept"], json!(true), "{answer}");
    assert_eq!(answer["settled"], json!(1), "{answer}");
    assert!(answer.get("not_applied").is_none(), "{answer}");
    assert_eq!(
        ReadResolution::of_verdict(&host.verdict_on(&beds[0])?),
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "still sown each spring".to_string(),
            resolved_by: crate::memory::records::MemoryAuthor::Application,
        }))
    );
    Ok(())
}
