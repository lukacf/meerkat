//! What a host's start-time recovery pass says of one attention binding.
//!
//! When a host starts, it may run a pass over the attention bindings it
//! serves and ask, for each eligible one, whether an owed turn may start.
//! The pass lives with the host (it is not WorkGraph state), so this crate
//! holds only the seam and the wire value: a host that runs such passes
//! installs a source on its service
//! ([`WorkGraphService::with_attention_start_pass_source`](crate::WorkGraphService::with_attention_start_pass_source)),
//! and the goal status read asks it about the binding it reads.
//!
//! The value says which pass it is and where that pass stands, and a
//! decision only for a pass that completed. A pass that did not run, a pass
//! that has not completed and a host with no source are answers of their
//! own: none of them is an empty answer, and none of them is a decision.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::types::{WorkAttentionBindingId, WorkNamespace};

/// What a completed pass decided for one binding: the answer the pass's one
/// turn-start entry gave for it, as it was given. The tag `kind` says which
/// decision it is. A host records the entry's answer here and translates
/// nothing; the machine's verdicts and the store's refusals keep their own
/// values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionStartPassDecision {
    /// The pass did not ask for this binding: it was not among the bindings
    /// the pass found eligible.
    NotAsked,
    /// The pass asked, and the lifecycle machine answered that the host has
    /// not opted in to starting attention turns. Nothing was handed over
    /// and nothing was written.
    OptedOut,
    /// The start was committed and the turn was handed over. `starts` is
    /// the count of the attempt: the binding's start count after it.
    HandedOver { starts: u64 },
    /// The start was committed and the member's session refused the turn
    /// in the same call. `starts` is the count of the attempt, and
    /// `withdrawn` says whether the withdrawal of that start was accepted:
    /// when it was, the turn is owed again under the next count; when it
    /// was not, the record is still started.
    HandOverRefused { starts: u64, withdrawn: bool },
    /// The start was committed and handing the turn over failed with no
    /// word that the turn did not run: the record stays started. `starts`
    /// is the count of the attempt.
    HandOverFailed { starts: u64 },
    /// The record is weighed at the item's revision: no turn is owed.
    UpToDate,
    /// A start is outstanding: no second turn starts before its
    /// completion. `starts` is that start's count, when the row gives it.
    AlreadyStarted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        starts: Option<u64>,
    },
    /// The record's claim is lost: nothing starts.
    ClaimLost,
    /// The binding is not Active.
    NotActive,
    /// The binding has no record: it is never called owed.
    NoRecord,
    /// The ledger's evidence does not carry the binding's row.
    Untrusted,
    /// The record is unresolved: an earlier start was left behind.
    Unresolved,
    /// The record's latest start ended incomplete, with effects unknown,
    /// and no write by a named writer other than the binding's own target
    /// is marked past it: nothing starts. The item waits for such a write
    /// or for an operator.
    EndedIncomplete,
    /// A turn is owed and the machine refused this offer of a start.
    OfferRefused,
    /// A turn is owed and is not started now: members that pursue the item
    /// answered each other's named writes in a chain, and this start would
    /// be link `starts` of it, past the `limit`. Nothing was handed over
    /// and the turn stays owed.
    ExchangeLimit { starts: u64, limit: u64 },
    /// The host's continuity witness does not carry the ledger: nothing
    /// starts in this store until a declared restore.
    ContinuityNotCarried,
    /// The host's witness carries the ledger and the store was written past
    /// it by a writer that knows no ledger (an earlier build, or a store
    /// object that holds no witness): nothing starts in this store until a
    /// declared restore.
    StoreWrittenPastTheLedger,
    /// The store has no weighing ledger.
    NoLedger,
    /// The store has a weighing ledger of a version this binary does not
    /// know.
    UnknownLedgerVersion { version: i64 },
    /// The binding's row cannot be read as a record this binary knows.
    UnreadableRow,
    /// The binding's row was written by another writer since it was read.
    StaleRow,
    /// The host's continuity witness failed: it could not make the start's
    /// intent durable, or could not be told of the commit. Nothing was
    /// handed over. The witness's own word is in the host's log.
    ContinuityWitnessFailed,
    /// The store handle holds no witness for a ledger that has one
    /// enrolled: the act is the witness holder's, and was refused.
    WitnessNotHeld,
    /// The start's commit call failed, and whether the start is recorded
    /// is not known. It says nothing more: the `attention_weighing` row of
    /// the same answer says what the ledger holds now.
    CommitNotKnown,
    /// The store failed. The failure itself is in the host's log.
    StoreError,
}

/// Why no start-time pass has run for a binding's realm and namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = crate::attention_weighing_view::open_vocabulary_schema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionStartPassNotRunReason {
    /// The host reports its passes, and none has begun for that realm and
    /// namespace.
    NoPassBegan,
    /// The host stated, when it attached, that it does not act for this
    /// mob: no pass runs in this process.
    HostDoesNotAct,
}

/// Where a host's newest start-time pass stands for one binding. The tag
/// `pass` says which answer it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "pass", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionStartPass {
    /// The host reports its passes, and no start-time pass has run for the
    /// binding's realm and namespace. `reason` says why.
    NotRun {
        reason: AttentionStartPassNotRunReason,
    },
    /// A pass began and has not completed: it is still running, or it
    /// ended before it had asked for every binding. It names no decision.
    InProgress {
        /// The pass's identity, minted once when it began.
        pass_id: String,
        started_at: DateTime<Utc>,
    },
    /// The pass asked for every eligible binding and ended.
    Complete {
        /// The pass's identity, minted once when it began.
        pass_id: String,
        started_at: DateTime<Utc>,
        ended_at: DateTime<Utc>,
        /// What this pass decided for this binding.
        decision: AttentionStartPassDecision,
    },
    /// The host installed no source of passes on this service: nothing is
    /// known of a pass. It is not "not run".
    Unanswered,
}

/// A host's start-time passes, as the goal status read asks them.
///
/// The WorkGraph store knows nothing of a host's passes. A host that runs
/// them installs a source with
/// [`WorkGraphService::with_attention_start_pass_source`](crate::WorkGraphService::with_attention_start_pass_source);
/// without one the read answers [`AttentionStartPass::Unanswered`].
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait AttentionStartPassSource: Send + Sync {
    /// Where the host's newest start-time pass over `realm_id` and
    /// `namespace` stands, and, once it completed, what it decided for
    /// `binding_id`. A source answers `NotRun`, `InProgress` or `Complete`;
    /// `Unanswered` is the service's answer for a host with no source.
    async fn start_pass(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> AttentionStartPass;
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::sync::{Arc, Mutex};

    use chrono::{DateTime, TimeZone, Utc};
    use serde_json::json;

    use super::{
        AttentionStartPass, AttentionStartPassDecision, AttentionStartPassNotRunReason,
        AttentionStartPassSource,
    };
    use crate::{
        GoalAttentionStatus, GoalAttentionTarget, GoalCreateRequest, GoalStatusRequest,
        MemoryWorkGraphStore, WorkAttentionBinding, WorkAttentionBindingId, WorkGraphError,
        WorkGraphService, WorkNamespace,
    };

    /// Where the fake host's one pass stands.
    #[derive(Clone, Copy)]
    enum Stand {
        NotRun(AttentionStartPassNotRunReason),
        InProgress,
        Complete,
    }

    /// A host's passes as a row sets them: one pass, the bindings it asked
    /// for (each answered "opted out"), and every question it was asked.
    struct Passes {
        stand: Mutex<Stand>,
        asked_for: Mutex<Vec<WorkAttentionBindingId>>,
        questions: Mutex<Vec<(String, String, String)>>,
    }

    const PASS_ID: &str = "pass-0001";

    fn began() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 29, 0, 40, 55).unwrap()
    }

    fn ended() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 29, 0, 40, 56).unwrap()
    }

    impl Passes {
        fn new(stand: Stand) -> Arc<Self> {
            Arc::new(Self {
                stand: Mutex::new(stand),
                asked_for: Mutex::new(Vec::new()),
                questions: Mutex::new(Vec::new()),
            })
        }

        fn set(&self, stand: Stand) {
            *self.stand.lock().unwrap() = stand;
        }

        fn ask_for(&self, binding: &WorkAttentionBinding) {
            self.asked_for
                .lock()
                .unwrap()
                .push(binding.binding_id.clone());
        }

        fn questions(&self) -> Vec<(String, String, String)> {
            self.questions.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl AttentionStartPassSource for Passes {
        async fn start_pass(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            binding_id: &WorkAttentionBindingId,
        ) -> AttentionStartPass {
            self.questions.lock().unwrap().push((
                realm_id.to_string(),
                namespace.as_str().to_string(),
                binding_id.as_str().to_string(),
            ));
            let stand = *self.stand.lock().unwrap();
            match stand {
                Stand::NotRun(reason) => AttentionStartPass::NotRun { reason },
                Stand::InProgress => AttentionStartPass::InProgress {
                    pass_id: PASS_ID.to_string(),
                    started_at: began(),
                },
                Stand::Complete => AttentionStartPass::Complete {
                    pass_id: PASS_ID.to_string(),
                    started_at: began(),
                    ended_at: ended(),
                    decision: if self.asked_for.lock().unwrap().contains(binding_id) {
                        AttentionStartPassDecision::OptedOut
                    } else {
                        AttentionStartPassDecision::NotAsked
                    },
                },
            }
        }
    }

    fn service() -> WorkGraphService {
        WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        )
    }

    async fn goal(service: &WorkGraphService, title: &str) -> WorkAttentionBinding {
        let request: GoalCreateRequest = serde_json::from_value(json!({
            "title": title,
            "target": GoalAttentionTarget::Session {
                session_id: meerkat_core::SessionId::new(),
            },
        }))
        .expect("goal request");
        service
            .create_goal(request)
            .await
            .expect("create goal")
            .attention
    }

    async fn status(
        service: &WorkGraphService,
        binding: &WorkAttentionBinding,
    ) -> GoalAttentionStatus {
        service
            .goal_attention_status(GoalStatusRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("goal status")
    }

    /// NO SOURCE. A host that reports no passes is answered "unanswered":
    /// not a pass that did not run, not an empty answer and not a decision.
    #[tokio::test]
    async fn the_goal_status_says_unanswered_for_a_host_that_reports_no_passes() {
        let service = service();
        let binding = goal(&service, "no source").await;
        let answer = status(&service, &binding).await;
        assert_eq!(
            answer.attention_start_pass,
            Some(AttentionStartPass::Unanswered)
        );
        assert_eq!(
            serde_json::to_value(&answer).expect("wire")["attention_start_pass"],
            json!({ "pass": "unanswered" })
        );
        assert!(service.attention_start_pass_source().is_none());
    }

    /// NOT RUN AND IN PROGRESS. A pass that has not begun and one that has
    /// not completed are answers of their own, and neither names a
    /// decision: there is no member to read "opted out" from.
    #[tokio::test]
    async fn the_goal_status_names_no_decision_before_a_pass_completed() {
        let passes = Passes::new(Stand::NotRun(AttentionStartPassNotRunReason::NoPassBegan));
        let service = service().with_attention_start_pass_source(passes.clone());
        let binding = goal(&service, "before the pass").await;
        passes.ask_for(&binding);

        let wire = serde_json::to_value(status(&service, &binding).await).expect("wire");
        assert_eq!(
            wire["attention_start_pass"],
            json!({ "pass": "not_run", "reason": "no_pass_began" })
        );
        passes.set(Stand::NotRun(
            AttentionStartPassNotRunReason::HostDoesNotAct,
        ));
        let wire = serde_json::to_value(status(&service, &binding).await).expect("wire");
        assert_eq!(
            wire["attention_start_pass"],
            json!({ "pass": "not_run", "reason": "host_does_not_act" })
        );

        passes.set(Stand::InProgress);
        let answer = status(&service, &binding).await;
        assert_eq!(
            answer.attention_start_pass,
            Some(AttentionStartPass::InProgress {
                pass_id: PASS_ID.to_string(),
                started_at: began(),
            })
        );
        let wire = serde_json::to_value(&answer).expect("wire");
        assert_eq!(
            wire["attention_start_pass"],
            json!({
                "pass": "in_progress",
                "pass_id": PASS_ID,
                "started_at": began(),
            })
        );
        assert!(wire["attention_start_pass"].get("decision").is_none());
    }

    /// A COMPLETED PASS. The read names the pass by
    /// its identity and gives that pass's decision for the binding that was
    /// read: "opted out" for the binding the pass asked for, and "not
    /// asked" for a binding of the same scope it did not ask for, under the
    /// same pass identity. The source is asked with the binding's own
    /// realm, namespace and id.
    #[tokio::test]
    async fn the_goal_status_gives_the_completed_pass_and_its_decision_for_the_binding_read() {
        let passes = Passes::new(Stand::Complete);
        let service = service().with_attention_start_pass_source(passes.clone());
        let asked = goal(&service, "asked for").await;
        let other = goal(&service, "not asked for").await;
        passes.ask_for(&asked);

        let answer = status(&service, &asked).await;
        assert_eq!(
            answer.attention_start_pass,
            Some(AttentionStartPass::Complete {
                pass_id: PASS_ID.to_string(),
                started_at: began(),
                ended_at: ended(),
                decision: AttentionStartPassDecision::OptedOut,
            })
        );
        assert_eq!(
            serde_json::to_value(&answer).expect("wire")["attention_start_pass"],
            json!({
                "pass": "complete",
                "pass_id": PASS_ID,
                "started_at": began(),
                "ended_at": ended(),
                "decision": { "kind": "opted_out" },
            })
        );
        assert_eq!(
            serde_json::to_value(status(&service, &other).await).expect("wire")["attention_start_pass"],
            json!({
                "pass": "complete",
                "pass_id": PASS_ID,
                "started_at": began(),
                "ended_at": ended(),
                "decision": { "kind": "not_asked" },
            })
        );
        assert_eq!(
            passes.questions(),
            vec![
                (
                    "realm".to_string(),
                    "default".to_string(),
                    asked.binding_id.as_str().to_string()
                ),
                (
                    "realm".to_string(),
                    "default".to_string(),
                    other.binding_id.as_str().to_string()
                ),
            ]
        );
    }

    /// THE DECISION'S VALUES. Every decision a pass can record has a wire
    /// form of its own, and reads back as the value it was written from: a
    /// host records the turn-start entry's answer and translates nothing.
    #[test]
    fn every_pass_decision_has_its_own_wire_form() {
        let forms = [
            (
                AttentionStartPassDecision::NotAsked,
                json!({ "kind": "not_asked" }),
            ),
            (
                AttentionStartPassDecision::OptedOut,
                json!({ "kind": "opted_out" }),
            ),
            (
                AttentionStartPassDecision::HandedOver { starts: 2 },
                json!({ "kind": "handed_over", "starts": 2 }),
            ),
            (
                AttentionStartPassDecision::HandOverRefused {
                    starts: 2,
                    withdrawn: true,
                },
                json!({ "kind": "hand_over_refused", "starts": 2, "withdrawn": true }),
            ),
            (
                AttentionStartPassDecision::HandOverRefused {
                    starts: 2,
                    withdrawn: false,
                },
                json!({ "kind": "hand_over_refused", "starts": 2, "withdrawn": false }),
            ),
            (
                AttentionStartPassDecision::HandOverFailed { starts: 2 },
                json!({ "kind": "hand_over_failed", "starts": 2 }),
            ),
            (
                AttentionStartPassDecision::UpToDate,
                json!({ "kind": "up_to_date" }),
            ),
            (
                AttentionStartPassDecision::AlreadyStarted { starts: Some(1) },
                json!({ "kind": "already_started", "starts": 1 }),
            ),
            (
                AttentionStartPassDecision::AlreadyStarted { starts: None },
                json!({ "kind": "already_started" }),
            ),
            (
                AttentionStartPassDecision::ClaimLost,
                json!({ "kind": "claim_lost" }),
            ),
            (
                AttentionStartPassDecision::NotActive,
                json!({ "kind": "not_active" }),
            ),
            (
                AttentionStartPassDecision::NoRecord,
                json!({ "kind": "no_record" }),
            ),
            (
                AttentionStartPassDecision::Untrusted,
                json!({ "kind": "untrusted" }),
            ),
            (
                AttentionStartPassDecision::Unresolved,
                json!({ "kind": "unresolved" }),
            ),
            (
                AttentionStartPassDecision::EndedIncomplete,
                json!({ "kind": "ended_incomplete" }),
            ),
            (
                AttentionStartPassDecision::OfferRefused,
                json!({ "kind": "offer_refused" }),
            ),
            (
                AttentionStartPassDecision::ContinuityNotCarried,
                json!({ "kind": "continuity_not_carried" }),
            ),
            (
                AttentionStartPassDecision::StoreWrittenPastTheLedger,
                json!({ "kind": "store_written_past_the_ledger" }),
            ),
            (
                AttentionStartPassDecision::NoLedger,
                json!({ "kind": "no_ledger" }),
            ),
            (
                AttentionStartPassDecision::UnknownLedgerVersion { version: 2 },
                json!({ "kind": "unknown_ledger_version", "version": 2 }),
            ),
            (
                AttentionStartPassDecision::UnreadableRow,
                json!({ "kind": "unreadable_row" }),
            ),
            (
                AttentionStartPassDecision::StaleRow,
                json!({ "kind": "stale_row" }),
            ),
            (
                AttentionStartPassDecision::ContinuityWitnessFailed,
                json!({ "kind": "continuity_witness_failed" }),
            ),
            (
                AttentionStartPassDecision::WitnessNotHeld,
                json!({ "kind": "witness_not_held" }),
            ),
            (
                AttentionStartPassDecision::CommitNotKnown,
                json!({ "kind": "commit_not_known" }),
            ),
            (
                AttentionStartPassDecision::StoreError,
                json!({ "kind": "store_error" }),
            ),
            (
                AttentionStartPassDecision::ExchangeLimit {
                    starts: 3,
                    limit: 3,
                },
                json!({ "kind": "exchange_limit", "starts": 3, "limit": 3 }),
            ),
        ];
        let mut kinds = std::collections::BTreeSet::new();
        for (decision, form) in forms {
            assert_eq!(serde_json::to_value(&decision).expect("wire"), form);
            assert_eq!(
                serde_json::from_value::<AttentionStartPassDecision>(form.clone())
                    .expect("read back"),
                decision
            );
            kinds.insert(form["kind"].as_str().expect("kind").to_string());
        }
        assert_eq!(kinds.len(), 25, "one wire kind per decision");
        assert!(
            serde_json::from_value::<AttentionStartPassDecision>(json!({ "kind": "idle" }))
                .is_err(),
            "a kind nobody typed is refused"
        );
    }

    /// A COMMIT THAT IS NOT KNOWN IS A DECISION OF ITS OWN. A pass whose
    /// start met a failed commit call does not know whether the start is
    /// recorded. That is neither a start nor a refusal, and it is not the
    /// store's plain failure: the kind `commit_not_known` reads as itself,
    /// writes back as itself and is not `store_error`.
    #[test]
    fn a_commit_that_is_not_known_is_a_pass_decision_of_its_own() {
        let form = json!({ "kind": "commit_not_known" });
        let decision = serde_json::from_value::<AttentionStartPassDecision>(form.clone())
            .expect("the kind is one this binary knows");
        assert_eq!(serde_json::to_value(&decision).expect("wire"), form);
        assert_ne!(decision, AttentionStartPassDecision::StoreError);
        let complete = AttentionStartPass::Complete {
            pass_id: "pass-1".to_string(),
            started_at: began(),
            ended_at: ended(),
            decision,
        };
        assert_eq!(
            serde_json::to_value(&complete).expect("wire")["decision"],
            form
        );
    }

    /// AUTHORIZATION. The source is asked only for a binding the goal
    /// status read answered: a caller whose grant is another realm's is
    /// refused as before, and the host's passes are not asked for it.
    #[tokio::test]
    async fn the_pass_source_is_not_asked_for_a_binding_the_read_refuses() {
        let passes = Passes::new(Stand::Complete);
        let store = Arc::new(MemoryWorkGraphStore::new());
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default())
                .with_attention_start_pass_source(passes.clone());
        let binding = goal(&service, "ours").await;
        let elsewhere = WorkGraphService::with_scope(store, "elsewhere", WorkNamespace::default())
            .with_attention_start_pass_source(passes.clone());
        for realm_id in [None, Some("realm".to_string())] {
            let refused = elsewhere
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id,
                    namespace: None,
                })
                .await
                .expect_err("another realm's grant reads no binding of ours");
            assert!(
                matches!(
                    refused,
                    WorkGraphError::AttentionNotFound { .. } | WorkGraphError::InvalidInput(_)
                ),
                "{refused:?}"
            );
        }
        assert!(
            passes.questions().is_empty(),
            "the host's passes were asked for a refused read"
        );
        assert!(Arc::ptr_eq(
            &(service
                .attention_start_pass_source()
                .expect("the installed source")),
            &(passes.clone() as Arc<dyn AttentionStartPassSource>)
        ));
    }
}
