//! Private workflow builds. Chat proposals require the delivery scope of a
//! specific tracked send, which a Console transcript cannot establish.
use super::{Effect, Host, Plan, REVIEW_TTL, Result, STALE};
use crate::{ContentDigest, Id, operator::Review, playtest, release, release_run};
use meerkat_mob::RunId;
use meerkat_mobkit::UnifiedRuntime;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Instant;
use uuid::Uuid;

pub(super) const UNCONFIRMED: &str = "Meta could not confirm the build decision. Check the private file before requesting another review.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    run_id: RunId,
    step: String,
    member: Id,
    resource: Id,
    purpose: Id,
}

/// The browser supplies a reference and the operator's observations. Only
/// the destination can supply the bytes or construct the workflow request.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Revision {
    flow: String,
    run_id: RunId,
    step: String,
    member: Id,
    resource: Id,
    purpose: Id,
    content_sha256: ContentDigest,
    feedback: String,
}

impl Revision {
    fn candidate(&self, review: &Review) -> Result<release::Candidate> {
        if self.feedback.trim().is_empty() || self.feedback.len() > 4096 {
            return Err("Enter feedback of at most 4096 bytes.");
        }
        Selection {
            run_id: self.run_id.clone(),
            step: self.step.clone(),
            member: self.member.clone(),
            resource: self.resource.clone(),
            purpose: self.purpose.clone(),
        }
        .candidate(review)
    }

    pub(super) async fn plan<'a>(&self, host: &Host<'a>) -> Result<Plan<'a>> {
        const UNAVAILABLE: &str =
            "Check delivery first. The host needs the completed run and its exact private file.";
        let build = Box::pin(playtest::prepare(
            host.runtime,
            host.inputs,
            host.review,
            self.candidate(host.review)?,
        ))
        .await
        .map_err(|_| UNAVAILABLE)?;
        let (source, record) = Box::pin(build.revision_source(
            host.runtime,
            host.inputs,
            &self.flow,
            &self.content_sha256,
        ))
        .await
        .ok_or(UNAVAILABLE)?;
        self.run(host.review, source, record)
    }

    fn run<'a>(
        &self,
        review: &'a Review,
        source: &str,
        record: &ContentDigest,
    ) -> Result<Plan<'a>> {
        let workflow = review.flows.reviewed.get(&self.flow).ok_or(STALE)?;
        let revision = json!({
            "source_html":source, "content_sha256":self.content_sha256,
            "run_id":self.run_id, "step":self.step, "member":self.member,
            "resource":self.resource, "purpose":self.purpose, "feedback":self.feedback
        });
        let request = workflow.request(
            [("private_revision".to_owned(), revision)]
                .into_iter()
                .collect(),
        );
        let details = json!({
            "operation":"revise_build", "flow":self.flow, "record_sha256": record,
            "effective_params_json":request["params"].to_string(),
            "definition_digest":workflow.definition_digest(),
            "all_steps_receive_parameters":true, "steps":workflow.steps(),
        });
        Ok(Plan {
            summary: "Run this workflow once with the private HTML and your feedback. Every step receives both. Model and tool use can incur costs. Saving a new build requires separate approval.",
            details,
            account: None,
            effect: Effect::RunOnce(workflow, request),
        })
    }
}

impl Selection {
    fn candidate(self, review: &Review) -> Result<release::Candidate> {
        let mut matches = review
            .publications
            .iter()
            .enumerate()
            .filter(|(_, request)| {
                request.member == self.member
                    && request.resource == self.resource
                    && request.purpose == self.purpose
            });
        let (index, _) = matches.next().ok_or(STALE)?;
        if matches.next().is_some()
            || !review.flows.reviewed.values().any(|flow| {
                flow.steps()
                    .iter()
                    .any(|source| source.member == self.member.as_str() && source.step == self.step)
            })
        {
            return Err(STALE);
        }
        Ok(release::Candidate {
            index,
            selection: release::Selection::Run {
                id: self.run_id,
                step: self.step,
            },
        })
    }

    pub(super) async fn delivery(self, host: &Host<'_>) -> Result<Value> {
        let candidate = self.candidate(host.review)?;
        let message = Box::pin(playtest::delivery(
            host.runtime,
            host.inputs,
            host.review,
            candidate,
        ))
        .await
        .map_err(|_| "Could not verify the completed workflow and private destination.")?;
        Ok(json!({"message":message}))
    }

    pub(super) async fn hold(self, host: &Host<'_>) -> Result<(Box<Holding>, Value)> {
        let candidate = self.candidate(host.review)?;
        let (held, prompt) = Box::pin(release::hold(
            host.runtime, host.inputs, host.review, candidate, None,
        )).await.map_err(|_| {
            "Cannot hold this build. Check that the workflow completed with a matching proposal and a direct response from another member."
        })?;
        let Ok((review_id, mut details)) = prompt.browser() else {
            Box::pin(held.withdraw(host.runtime))
                .await
                .map_err(|_| UNCONFIRMED)?;
            return Err(STALE);
        };
        details["deployment"] = json!(host.review.flows.binding);
        let prompt = json!({
            "review_id":review_id, "details":details,
            "summary":"Save this workflow build to a private local file? Read every response and the complete HTML. The contents are untrusted and can run code if opened."
        });
        Ok((
            Box::new(Holding {
                review_id,
                offered: Instant::now(),
                live_revision: host.review.live_revision,
                held,
            }),
            prompt,
        ))
    }
}

pub(super) struct Holding {
    review_id: Uuid,
    offered: Instant,
    live_revision: usize,
    held: release::Held,
}

impl Holding {
    pub(super) fn expired(&self) -> bool {
        self.offered.elapsed() >= REVIEW_TTL
    }

    pub(super) async fn withdraw(self, runtime: &UnifiedRuntime) -> crate::Result<()> {
        self.held.withdraw(runtime).await
    }

    pub(super) async fn decide(self, host: &Host<'_>, id: Uuid, approve: bool) -> Result<Value> {
        if self.review_id != id
            || self.expired()
            || self.live_revision != host.review.live_revision
            || host.check().is_err()
        {
            Box::pin(self.withdraw(host.runtime))
                .await
                .map_err(|_| UNCONFIRMED)?;
            return Err(STALE);
        }
        // Settle the exact original Meta gate once. Never create another
        // hold from the selector on approval or infer a file from an audit.
        let message = Box::pin(self.held.settle(host.runtime, host.inputs, approve))
            .await
            .map_err(|_| UNCONFIRMED)?;
        Ok(json!({"message":message}))
    }
}

// Offer only selectors and digests. Re-read the original run on both
// actions. A failed lookup must leave access and calendar controls usable.
pub(super) fn recent(
    host: &Host<'_>,
    runs: Option<Vec<meerkat_mob::MobRun>>,
) -> (Vec<Value>, bool) {
    if host.review.publications.is_empty() {
        return (vec![], true);
    }
    let Some(mut runs) = runs else {
        return (vec![], false);
    };
    runs.retain(|run| run.completed_at.is_some());
    runs.sort_unstable_by(|a, b| {
        b.completed_at
            .cmp(&a.completed_at)
            .then_with(|| b.run_id.cmp(&a.run_id))
    });
    let mut complete = runs.len() <= 128;
    let mut rows = Vec::new();
    for run in runs.into_iter().take(128) {
        let Some(completed) = run.completed_at.as_ref() else {
            continue;
        };
        let Ok(record) = release_run::projection(&run) else {
            complete = false;
            continue;
        };
        let Some(flow) = host.review.flows.reviewed.get(run.flow_id.as_str()) else {
            continue;
        };
        for source in flow.steps() {
            for request in &host.review.publications {
                if request.member.as_str() != source.member {
                    continue;
                }
                let Some((html, _)) =
                    release_run::proposal(host.review, request, &run.run_id, &source.step, &record)
                else {
                    continue;
                };
                if rows.len() == 24 {
                    return (rows, false);
                }
                rows.push(json!({
                    "member":request.member, "resource":request.resource, "purpose":request.purpose,
                    "run_id":run.run_id, "flow":run.flow_id.as_str(), "step":source.step,
                    "completed_at":completed.to_rfc3339(),
                    "content_sha256":ContentDigest::of_bytes(html.as_bytes()),
                }));
            }
        }
    }
    (rows, complete)
}

#[cfg(test)]
mod tests {
    use super::super::Request;
    use super::*;
    use crate::{PortableTeam, operator::Workflows};

    #[test]
    fn revision_selection_never_accepts_browser_source_or_workflow_parameters() {
        let (review, id, record) = release_run::tests::fixture();
        let publication = &review.publications[0];
        let (source, _) =
            release_run::proposal(&review, publication, &id, "build", &record).unwrap();
        let command = json!({
            "action":"revise_build", "flow":"prototype", "run_id":id, "step":"build",
            "member":publication.member, "resource":publication.resource, "purpose":publication.purpose,
            "content_sha256":ContentDigest::of_bytes(source.as_bytes()),
            "feedback":"Make the opening legible."
        });
        for key in [
            "source_html",
            "path",
            "params_json",
            "role_targets",
            "review_id",
        ] {
            let mut invalid = command.clone();
            invalid[key] = json!("untrusted");
            assert!(serde_json::from_value::<Request>(invalid).is_err());
        }
        let parse = |input| {
            let Request::ReviseBuild(revision) = serde_json::from_value::<Request>(input).unwrap()
            else {
                panic!("expected a revision");
            };
            revision
        };
        for feedback in ["   ".to_string(), "é".repeat(2049)] {
            let mut invalid = command.clone();
            invalid["feedback"] = json!(feedback);
            assert!(parse(invalid).candidate(&review).is_err());
        }
        let mut revision = parse(command.clone());
        assert_eq!(revision.candidate(&review).unwrap().index, 0);
        let digest = ContentDigest::of_bytes(b"record");
        let plan = revision.run(&review, source, &digest).unwrap();
        assert_eq!(plan.details["record_sha256"], digest.as_str());
        let mut pending = super::super::Commands::default();
        let original = revision.run(&review, source, &digest).unwrap();
        pending.offer(Request::ReviseBuild(parse(command.clone())), original);
        let changed = revision
            .run(&review, source, &ContentDigest::of_bytes(b"other"))
            .unwrap();
        assert!(pending.pending.take().unwrap().validate(changed).is_err());
        let Effect::RunOnce(flow, request) = plan.effect else {
            panic!("a revision must be a one-time run");
        };
        assert_eq!(request["flow_id"], "prototype");
        assert_eq!(plan.details["definition_digest"], flow.definition_digest());
        assert_eq!(plan.details["steps"], json!(flow.steps()));
        assert_eq!(
            plan.details["effective_params_json"],
            request["params"].to_string()
        );
        let mut expected = command;
        expected.as_object_mut().unwrap().remove("action");
        expected.as_object_mut().unwrap().remove("flow");
        expected["source_html"] = json!(source);
        assert_eq!(request["params"], json!({"private_revision":expected}));
        revision.flow = "unknown".into();
        assert!(revision.run(&review, source, &digest).is_err());
        let pasted = request["params"].to_string();
        assert!(super::super::run_once_plan(&review, "prototype", &pasted).is_err());
        assert!(
            super::super::daily_request(&review, "09:02", "UTC", "prototype", &pasted).is_err()
        );
    }

    #[test]
    fn only_an_exact_workflow_selector_can_request_a_private_build() {
        let team = PortableTeam::parse(
            "daily-arcade",
            include_bytes!("../../../tests/fixtures/portable/studio.json"),
        )
        .unwrap();
        let mut review = Review {
            flows: Workflows::from_team(&team).unwrap(),
            publications: team.publication_requests().to_vec(),
            ..Default::default()
        };
        let request = review.publications[0].clone();
        let run_id = RunId::new();
        for action in ["delivery", "publish"] {
            let selector = json!({
                "action":action, "run_id":run_id, "step":"build", "member":request.member,
                "resource":request.resource, "purpose":request.purpose
            });
            let candidate = |input: Value, review: &Review| {
                let selection = match serde_json::from_value::<Request>(input).unwrap() {
                    Request::Publish(s) | Request::Delivery(s) => s,
                    _ => panic!("expected private workflow selector"),
                };
                selection.candidate(review)
            };
            let verified = candidate(selector.clone(), &review).unwrap();
            assert_eq!(verified.index, 0);
            assert!(
                matches!(verified.selection, release::Selection::Run { id, step }
                if id == run_id && step == "build")
            );
            for field in ["member", "purpose", "resource", "step"] {
                let mut unrelated = selector.clone();
                unrelated[field] = json!("other");
                assert!(candidate(unrelated, &review).is_err());
            }
            for field in [
                "ticket",
                "path",
                "html",
                "local_file",
                "approve",
                "pending_id",
                "content_sha256",
            ] {
                let mut forged = selector.clone();
                forged[field] = json!("override");
                assert!(
                    serde_json::from_value::<Request>(forged).is_err(),
                    "{field}"
                );
            }
            let mut chat = selector.clone();
            chat.as_object_mut().unwrap().remove("run_id");
            chat["ticket"] = json!(run_id);
            assert!(serde_json::from_value::<Request>(chat).is_err());
            review.publications.push(request.clone());
            assert!(candidate(selector, &review).is_err());
            review.publications.pop();
        }
    }
}
