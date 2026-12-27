//! Console mutations are ordinary, actor-bound register inputs. Opening,
//! binding, proposing and ruling have separate durable receipts. A retry
//! must use those exact versions, even when a later input has since won.

use super::{JsonRpcError, Ledger, denied, invalid, register_error};
use meerkat::{
    WorkAdmissionKey, WorkDecisionScope, WorkItemId, WorkOrderDesignation, WorkProposalId,
    WorkRegisterError, WorkRegisterInput, WorkRegisterOutcome, WorkRegisterReceipt,
    WorkRegisterRefusal, WorkRegisterRequest, WorkRegisterStep, WorkResponsibilityId,
    WorkRulingException, WorkRulingId, WorkVerdict,
};
use serde::Deserialize;
use serde_json::{Value, json};

const CREATE: &str = "meta/workgraph/decisions/create";
const UPDATE: &str = "meta/workgraph/decisions/update";
const SPEND: &str = "meta/workgraph/decisions/spend";
const DELETE: &str = "meta/workgraph/decisions/delete";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Withdrawal {
    input_key: WorkAdmissionKey,
    responsibility_id: WorkResponsibilityId,
    expected_version: u64,
    ruling_id: WorkRulingId,
    reason: Option<String>,
    action_id: Option<String>,
}

// The only editable fields of a replacement are the verdict, statement,
// reason and exceptions. The register, not the client, supplies the rest.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    input_key: WorkAdmissionKey,
    work_id: Option<WorkItemId>,
    responsibility_id: Option<WorkResponsibilityId>,
    expected_version: Option<u64>,
    ruling_id: Option<WorkRulingId>,
    scope: Option<WorkDecisionScope>,
    question: Option<String>,
    verdict: WorkVerdict,
    statement: String,
    reason: Option<String>,
    #[serde(default)]
    exceptions: Vec<WorkRulingException>,
}

enum Target {
    Open(WorkItemId),
    Existing(WorkResponsibilityId, u64),
}

impl Decision {
    fn target(&self, method: &str) -> Result<Target, JsonRpcError> {
        let target = match (
            method,
            &self.work_id,
            &self.responsibility_id,
            self.expected_version,
            &self.ruling_id,
        ) {
            (CREATE, Some(work), None, None, None) => {
                if &WorkItemId::new(work.as_str()).map_err(invalid)? != work {
                    return Err(invalid("work_id must be canonical"));
                }
                Target::Open(work.clone())
            }
            (CREATE, None, Some(id), Some(version), None) => Target::Existing(id.clone(), version),
            (UPDATE, None, Some(id), Some(version), Some(_))
                if self.scope.is_none() && self.question.is_none() =>
            {
                return Ok(Target::Existing(id.clone(), version));
            }
            _ => return Err(invalid("invalid target for decision mutation")),
        };
        if self.scope.is_none() || self.question.is_none() {
            return Err(invalid("a new decision requires a question and scope"));
        }
        Ok(target)
    }

    fn rule(
        &self,
        id: WorkResponsibilityId,
        version: u64,
        proposal: WorkProposalId,
    ) -> WorkRegisterInput {
        let mut input =
            WorkRegisterInput::rule(id, version, proposal, self.verdict, &self.statement);
        if let Some(reason) = &self.reason {
            input = input.with_reason(reason);
        }
        if let Some(ruling) = &self.ruling_id {
            input = input.superseding(ruling.clone());
        }
        self.exceptions
            .iter()
            .cloned()
            .fold(input, WorkRegisterInput::with_exception)
    }

    // Validate the whole draft before a single write, using the register's
    // own text and cardinality checks. These temporary ids are never sent.
    fn validate(&self, affects: &[WorkItemId]) -> Result<(), JsonRpcError> {
        if self
            .exceptions
            .iter()
            .filter_map(|e| e.work.as_ref())
            .any(|w| !affects.contains(w))
        {
            return Err(invalid(
                "an exception must name work affected by the ruling",
            ));
        }
        self.rule(
            WorkResponsibilityId::generated(),
            0,
            WorkProposalId::generated(),
        )
        .validate()
        .map_err(invalid)?;
        if let (Some(scope), Some(question)) = (&self.scope, &self.question) {
            WorkRegisterInput::propose(
                WorkResponsibilityId::generated(),
                0,
                scope.clone(),
                question,
            )
            .affecting(affects.to_vec())
            .validate()
            .map_err(invalid)?;
        }
        Ok(())
    }
}

struct Attempt {
    first: WorkAdmissionKey,
    last: Option<WorkRegisterReceipt>,
}

impl Attempt {
    fn new(key: &WorkAdmissionKey) -> Result<Self, JsonRpcError> {
        // The first step always has the same key. Changing the first action
        // (e.g. from opening work to proposing elsewhere) must conflict.
        let first =
            WorkAdmissionKey::new(format!("console/decision/v1/{key}/first")).map_err(invalid)?;
        let attempt = Self { first, last: None };
        // The longest suffix has to fit before opening any responsibility.
        attempt.following_key(WorkRegisterStep::BindDecider)?;
        Ok(attempt)
    }

    fn following_key(&self, step: WorkRegisterStep) -> Result<WorkAdmissionKey, JsonRpcError> {
        WorkAdmissionKey::new(format!("{}/{}", self.first, step.as_str())).map_err(invalid)
    }

    async fn apply(
        &mut self,
        ledger: &Ledger,
        input: WorkRegisterInput,
    ) -> Result<WorkRegisterOutcome, JsonRpcError> {
        let key = if self.last.is_none() {
            self.first.clone()
        } else {
            self.following_key(input.step())?
        };
        let result = ledger.input(WorkRegisterRequest::new(key, input)).await?;
        self.last = Some(
            result
                .receipt()
                .ok_or_else(|| invalid("decision input key conflict"))?
                .clone(),
        );
        Ok(result)
    }

    fn receipt(&self) -> Result<&WorkRegisterReceipt, JsonRpcError> {
        self.last
            .as_ref()
            .ok_or_else(|| invalid("missing register receipt"))
    }

    fn finish(
        self,
        result: Result<WorkRegisterOutcome, JsonRpcError>,
    ) -> Result<Value, JsonRpcError> {
        match (result, self.last) {
            (Ok(answer), _) => serde_json::to_value(answer).map_err(invalid),
            (Err(error), Some(receipt)) => {
                let kind = error
                    .data
                    .as_ref()
                    .and_then(|data| data.get("kind"))
                    .and_then(Value::as_str);
                // Reusing a key with a different payload is not a partial
                // commit of that payload, even if earlier steps replayed.
                if kind == Some("input_key_conflict") {
                    return Err(error);
                }
                Ok(json!({
                    "outcome": "partial", "receipt": receipt,
                    "error": error.message, "error_kind": kind,
                }))
            }
            (Err(error), None) => Err(error),
        }
    }
}

impl Ledger {
    pub(super) async fn manage(&self, method: &str, params: &Value) -> Result<Value, JsonRpcError> {
        self.require_current()?;
        if matches!(method, DELETE | SPEND) {
            let request = Withdrawal::deserialize(params).map_err(invalid)?;
            let read = self.readback(&request.responsibility_id).await?;
            let row = read.ruling_by_id(&request.ruling_id).ok_or_else(denied)?;
            self.require_grant_revision(&read.responsibility.work, &row.ruling.scope)?;
            if row.inherited_from.is_some()
                || !self
                    .can_change_ruling(&read.responsibility, &row.ruling)
                    .await
            {
                return Err(denied());
            }
            // The native register checks whether an unconditional,
            // one-use approval still stands at the transition. It also
            // recognizes an exact retry of an already recorded use.
            let input = match (method, request.reason, request.action_id) {
                (DELETE, Some(reason), None) => WorkRegisterInput::delete(
                    request.responsibility_id,
                    request.expected_version,
                    request.ruling_id,
                    reason,
                ),
                (SPEND, None, Some(action_id)) => WorkRegisterInput::spend(
                    request.responsibility_id,
                    request.expected_version,
                    request.ruling_id,
                    action_id,
                ),
                _ => {
                    return Err(invalid(
                        "delete requires a reason and spend requires an action_id",
                    ));
                }
            };
            input.validate().map_err(invalid)?;
            let mut attempt = Attempt::new(&request.input_key)?;
            let result = attempt.apply(self, input).await;
            self.require_current()?;
            return attempt.finish(result);
        }
        let request = Decision::deserialize(params).map_err(invalid)?;
        let target = request.target(method)?;
        let mut attempt = Attempt::new(&request.input_key)?;
        let result = self.decide(target, request, &mut attempt).await;
        self.require_current()?;
        attempt.finish(result)
    }

    async fn require_decision_grant(
        &self,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> Result<(), JsonRpcError> {
        // Open and Propose normally need only a participant. This request
        // also pins the decision grant through their native commit fences.
        if !self.visible_work(work).await?
            || !self
                .facts
                .require_for_commit(self.actor.party(), work, scope)
        {
            return Err(denied());
        }
        self.require_grant_revision(work, scope)
    }

    async fn decide(
        &self,
        target: Target,
        mut request: Decision,
        attempt: &mut Attempt,
    ) -> Result<WorkRegisterOutcome, JsonRpcError> {
        let (id, mut version, bind, affects) = match target {
            Target::Open(work) => {
                request.validate(std::slice::from_ref(&work))?;
                self.require_decision_grant(&work, request.scope.as_ref().ok_or_else(denied)?)
                    .await?;
                // Opening requires a live claim by this exact principal.
                // An unrelated existing responsibility is never adopted.
                attempt
                    .apply(self, WorkRegisterInput::open(work.clone()))
                    .await?;
                let opened = attempt.receipt()?;
                (
                    opened.responsibility_id.clone(),
                    opened.responsibility_version,
                    true,
                    vec![work],
                )
            }
            Target::Existing(id, version) => {
                let read = self.readback(&id).await?;
                let resp = &read.responsibility;
                // After a lost reply the current snapshot may already have
                // a binding or show the superseded ruling. Recover only the
                // shape of the original first step. The native keyed input
                // still checks the actor, digest, version and read access.
                let prior = self
                    .store
                    .register_input(
                        &resp.realm_id,
                        &resp.namespace,
                        self.actor.party(),
                        &attempt.first,
                    )
                    .await
                    .map_err(|e| register_error(WorkRegisterError::from(e)))?;
                let (bind, affects) = if let Some(ruling) = request.ruling_id.as_ref() {
                    let trace = read.decision_trace_by_id(ruling).ok_or_else(denied)?;
                    let original = &trace.decision.ruling;
                    let proposal = trace.proposal.ok_or_else(denied)?;
                    if !self.can_change_ruling(resp, original).await
                        || proposal.scope != original.scope
                        || proposal.affects != original.affects
                    {
                        return Err(denied());
                    }
                    if prior.is_none() && !read.operative.iter().any(|r| r.ruling.id == *ruling) {
                        return Err(register_error(
                            WorkRegisterRefusal::RulingNotOperative.into(),
                        ));
                    }
                    self.require_decision_grant(&resp.work, &original.scope)
                        .await?;
                    request.question = Some(proposal.question.clone());
                    request.scope = Some(original.scope.clone());
                    (false, original.affects.clone())
                } else {
                    let scope = request.scope.as_ref().ok_or_else(denied)?;
                    self.require_decision_grant(&resp.work, scope).await?;
                    let bind = match &resp.decider {
                        Some(binding)
                            if binding.party == *self.actor.party()
                                && binding.scope.covers(scope) =>
                        {
                            prior.is_some_and(|r| r.step == WorkRegisterStep::BindDecider)
                        }
                        None if resp.responsible == *self.actor.party() => true,
                        _ => return Err(denied()),
                    };
                    (bind, vec![resp.work.clone()])
                };
                request.validate(&affects)?;
                (id, version, bind, affects)
            }
        };
        let scope = request.scope.take().ok_or_else(denied)?;
        let question = request.question.take().ok_or_else(denied)?;
        if bind {
            let key = self.actor.owner_key().ok_or_else(denied)?;
            let input = WorkRegisterInput::bind_decider(
                id.clone(),
                version,
                WorkOrderDesignation::local(key.clone()),
                scope.clone(),
            );
            attempt.apply(self, input).await?;
            version = attempt.receipt()?.responsibility_version;
        }
        let propose =
            WorkRegisterInput::propose(id.clone(), version, scope, question).affecting(affects);
        attempt.apply(self, propose).await?;
        let receipt = attempt.receipt()?;
        let proposal = receipt
            .proposal_id
            .clone()
            .ok_or_else(|| invalid("proposal receipt has no id"))?;
        let rule = request.rule(id, receipt.responsibility_version, proposal);
        attempt.apply(self, rule).await
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn create() -> Value {
        json!({
            "input_key": "create-123", "work_id": "release",
            "question": "Proceed?", "scope": ["ship"],
            "verdict": "approved", "statement": "Ship on Monday."
        })
    }

    #[test]
    fn create_names_one_target_and_never_an_actor_or_grant() {
        let mut params = create();
        assert!(matches!(
            Decision::deserialize(&params).unwrap().target(CREATE),
            Ok(Target::Open(_))
        ));
        for key in [
            "actor",
            "grant",
            "decider",
            "affects",
            "supersedes",
            "duration",
        ] {
            let mut injected = params.clone();
            injected[key] = json!("someone-else");
            assert!(Decision::deserialize(&injected).is_err());
        }
        params["responsibility_id"] = json!("resp_a");
        params["expected_version"] = json!(7);
        assert!(
            Decision::deserialize(&params)
                .unwrap()
                .target(CREATE)
                .is_err()
        );
        params.as_object_mut().unwrap().remove("work_id");
        assert!(matches!(
            Decision::deserialize(&params).unwrap().target(CREATE),
            Ok(Target::Existing(_, 7))
        ));
        params.as_object_mut().unwrap().remove("expected_version");
        assert!(
            Decision::deserialize(&params)
                .unwrap()
                .target(CREATE)
                .is_err()
        );
    }

    #[test]
    fn invalid_draft_is_rejected_before_an_open_or_proposal() {
        let affected = [WorkItemId::new("release").unwrap()];
        for (key, value) in [
            ("statement", json!("  ")),
            ("question", json!(" ")),
            ("reason", json!("x".repeat(4097))),
            (
                "exceptions",
                json!([{"work": "another", "text": "Out of scope"}]),
            ),
            ("exceptions", json!([{"text": ""}])),
        ] {
            let mut params = create();
            params[key] = value;
            assert!(
                Decision::deserialize(&params)
                    .unwrap()
                    .validate(&affected)
                    .is_err()
            );
        }
        let mut params = create();
        params["exceptions"] = json!([{"work":"release","text":"Omit beta builds"}]);
        Decision::deserialize(&params)
            .unwrap()
            .validate(&affected)
            .unwrap();
    }

    #[test]
    fn updates_pin_the_original_and_require_its_version() {
        let params = json!({
            "input_key":"edit-1", "responsibility_id":"resp_a", "expected_version": 3,
            "ruling_id":"ruling_1", "verdict":"rejected", "statement":"Do not ship."
        });
        let edit = Decision::deserialize(&params).unwrap();
        assert!(edit.target(CREATE).is_err());
        assert!(matches!(edit.target(UPDATE), Ok(Target::Existing(_, 3))));
        let rule = edit.rule(
            WorkResponsibilityId::new("resp_a").unwrap(),
            4,
            WorkProposalId::generated(),
        );
        assert!(matches!(rule, WorkRegisterInput::Rule {
            expected_version: 4, supersedes: Some(original), verdict: WorkVerdict::Rejected, ..
        } if original.as_str() == "ruling_1"));
        for (key, value) in [
            ("work_id", json!("release")),
            ("scope", json!(["other"])),
            ("question", json!("Change subject?")),
            ("expected_version", Value::Null),
        ] {
            let mut changed = params.clone();
            changed[key] = value;
            assert!(
                Decision::deserialize(&changed)
                    .unwrap()
                    .target(UPDATE)
                    .is_err()
            );
        }
    }

    #[test]
    fn retry_keys_are_stable_separate_and_checked_up_front() {
        let key = WorkAdmissionKey::new("draft").unwrap();
        let previous = Attempt::new(&key).unwrap();
        let retry = Attempt::new(&key).unwrap();
        assert_eq!(previous.first, retry.first);
        let propose = previous.following_key(WorkRegisterStep::Propose).unwrap();
        assert_ne!(propose, previous.first);
        assert_ne!(
            propose,
            retry.following_key(WorkRegisterStep::Rule).unwrap()
        );
        assert_eq!(
            propose,
            retry.following_key(WorkRegisterStep::Propose).unwrap()
        );
        assert!(Attempt::new(&WorkAdmissionKey::new("k".repeat(480)).unwrap()).is_err());
    }

    #[test]
    fn partial_reply_identifies_durable_progress_without_claiming_a_ruling() {
        let key = WorkAdmissionKey::new("draft").unwrap();
        let mut attempt = Attempt::new(&key).unwrap();
        assert!(Attempt::new(&key).unwrap().finish(Err(denied())).is_err());
        let receipt = json!({
            "responsibility_id":"resp_a", "responsibility_version":4,
            "step":"propose", "proposal_id":"proposal_a",
            "identity":{"key":attempt.first,"request_digest":"v1:digest"},
            "at":"2026-12-01T00:00:00Z"
        });
        attempt.last = Some(WorkRegisterReceipt::deserialize(&receipt).unwrap());
        let mut conflict = Attempt::new(&key).unwrap();
        conflict.last = attempt.last.clone();
        let reused = super::super::refused("input_key_conflict", "key already used");
        assert_eq!(conflict.finish(Err(reused.clone())), Err(reused));
        let stale = super::super::refused("stale_register_version", "stale");
        let partial = attempt.finish(Err(stale)).unwrap();
        assert_eq!(partial["outcome"], "partial");
        assert_eq!(partial["error_kind"], "stale_register_version");
        assert_eq!(partial["receipt"], receipt);
        assert!(partial["receipt"].get("ruling_id").is_none());
    }
}
