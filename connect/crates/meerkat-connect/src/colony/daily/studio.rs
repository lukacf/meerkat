//! Bind the destination's studio approval and improvement source to the
//! occurrence's keyed Meta run. Neither a manual run nor a completed run
//! predating the approval is eligible for automatic delivery.
mod receipt;

use crate::{
    ContentDigest,
    operator::{Review, Workflows},
    playtest, release_run,
};
use meerkat_connect::portable::publication::PublicationRequest;
use meerkat_mob::RunId;
use meerkat_mobkit::UnifiedRuntime;
use serde_json::{Value, json};

pub(crate) fn studio_eligible(flows: &Workflows, publications: &[PublicationRequest]) -> bool {
    let [request] = publications else {
        return false;
    };
    request.member.as_str() == "producer:main"
        && request.resource.as_str() == "studio-daily"
        && request.purpose.as_str() == "game-release"
        && ["prototype", "improve"].iter().all(|name| {
            flows.reviewed.get(*name).is_some_and(|flow| {
                let steps = flow.steps();
                steps.len() == 2
                    && steps.iter().any(|s| {
                        s.step == "build"
                            && s.member == request.member.as_str()
                            && s.receives_outputs_from.is_empty()
                    })
                    && steps.iter().any(|s| {
                        s.step == "review"
                            && s.member == "tester:main"
                            && s.receives_outputs_from == ["build"]
                    })
            })
        })
}

#[derive(Debug, PartialEq)]
pub(super) enum Delivery {
    Ordinary,
    Skip,
    Deploy(Binding),
}

#[derive(Debug, PartialEq)]
pub(super) struct Binding {
    approval: String,
    base: Option<ContentDigest>,
}

const CHANGED: &str = "studio approval or scheduled inputs changed";
const UNVERIFIED: &str = "could not verify the scheduled studio run";

pub(super) async fn prepare(
    runtime: &UnifiedRuntime,
    review: &Review,
    id: &RunId,
    request: &mut Value,
) -> Result<Delivery, &'static str> {
    let Some(studio) = &review.studio else {
        return Ok(Delivery::Ordinary);
    };
    let binding = &review.flows.binding;
    if !matches!(request["flow_id"].as_str(), Some("prototype" | "improve")) {
        return Ok(Delivery::Ordinary);
    }
    let Some(approval) = studio.approval(binding) else {
        return Ok(Delivery::Ordinary);
    };
    if !studio_eligible(&review.flows, &review.publications) {
        return Err(CHANGED);
    }
    // Check the exact keyed run before consulting mutable analytics. Core
    // still compares the entire request and its recipients at admission.
    let prior = runtime
        .mob_handle()
        .flow_status(id.clone())
        .await
        .map_err(|_| UNVERIFIED)?;
    bind(
        id,
        request,
        approval,
        prior.as_ref().map(|run| &run.activation_params),
        || studio.selected(binding),
    )
}

fn bind(
    id: &RunId,
    request: &mut Value,
    approval: String,
    prior: Option<&Value>,
    selected: impl FnOnce() -> Option<ContentDigest>,
) -> Result<Delivery, &'static str> {
    if Workflows::reserved_inputs(&request["params"], true) {
        return Err(CHANGED);
    }
    if prior == Some(&request["params"]) {
        return Ok(Delivery::Ordinary);
    }
    let base = match request["flow_id"].as_str() {
        Some("prototype") => None,
        Some("improve") => Some(match prior {
            Some(params) => {
                ContentDigest::parse(params["studio"]["source_sha256"].as_str().ok_or(CHANGED)?)
                    .map_err(|_| CHANGED)?
            }
            None => {
                let Some(source) = selected() else {
                    return Ok(Delivery::Skip);
                };
                source
            }
        }),
        _ => return Err(CHANGED),
    };
    // Only the digest is shared. The producer must use its reviewed
    // analytics.read tool to obtain the source and usage report.
    request["params"]["studio"] = json!({"approval":approval, "source_sha256":base});
    if base.is_some() {
        // Bind the typed build notice to this activation. Preserve the
        // original occurrence nonce when replaying Core's keyed run.
        let nonce = match prior {
            None => uuid::Uuid::new_v4(),
            Some(saved) => uuid::Uuid::parse_str(saved["studio"]["nonce"].as_str().ok_or(CHANGED)?)
                .map_err(|_| CHANGED)?,
        };
        request["params"]["studio"]["run_id"] = json!(id);
        request["params"]["studio"]["nonce"] = json!(nonce);
    }
    if prior.is_some_and(|saved| *saved != request["params"]) {
        return Err(CHANGED);
    }
    Ok(Delivery::Deploy(Binding { approval, base }))
}

impl Binding {
    fn verified_html<'a>(
        &self,
        review: &Review,
        id: &RunId,
        request: &Value,
        run: &'a Value,
    ) -> Option<&'a str> {
        let [scope] = review.publications.as_slice() else {
            return None;
        };
        if run["flow_id"] != request["flow_id"] || run["activation_params"] != request["params"] {
            return None;
        }
        let (html, evidence) = release_run::proposal(review, scope, id, "build", run)?;
        if html.len() > 16 * 1024 || !playtest::approved_review(&evidence) {
            return None;
        }
        // A revision must identify the same source that Core admitted.
        // Never infer a base from whichever game leads at completion.
        let marker = "<!-- studio-base:";
        match &self.base {
            Some(base)
                if html.starts_with(&format!("<!doctype html>{marker}{base} -->"))
                    && html.matches(marker).count() == 1 =>
            {
                Some(html)
            }
            None if !html.contains(marker) => Some(html),
            _ => None,
        }
    }

    pub(super) async fn finish(
        self,
        runtime: &UnifiedRuntime,
        review: &Review,
        id: &RunId,
        request: &Value,
    ) -> Result<(), &'static str> {
        let run = release_run::record(runtime, id)
            .await
            .map_err(|_| UNVERIFIED)?;
        let html = self
            .verified_html(review, id, request, &run)
            .ok_or("missing verified studio build or affirmative independent playtest review")?;
        if let Some(base) = &self.base
            && !receipt::confirmed(runtime, review, &run, base).await
        {
            return Err("no verified producer analytics result for the selected game in this run");
        }
        if !runtime.speaks_for_composition()
            || !review
                .flows
                .matches_definition(runtime.mob_handle().definition())
        {
            return Err(CHANGED);
        }
        // The destination atomically rechecks approval and the selected
        // source, and deduplicates deliveries by native run ID.
        review
            .studio
            .as_ref()
            .ok_or(CHANGED)?
            .deploy(
                &review.flows.binding,
                id,
                html,
                self.base.as_ref(),
                &self.approval,
            )
            .map_err(|_| "the destination could not confirm studio delivery")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PortableTeam;
    use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;

    const ACCEPT: &str = "APPROVE\nPlaytest [{\"tap\":\"Start\"},{\"expect\":\"Ready\"}]";

    fn workflows(reviewer: &str) -> Workflows {
        let mut doc: Value = serde_json::from_slice(include_bytes!(
            "../../../tests/fixtures/portable/studio.json"
        ))
        .unwrap();
        let original = doc["definition_toml"].as_str().unwrap();
        let improve = original[original.find("[flows.prototype]").unwrap()..]
            .replace("[flows.prototype", "[flows.improve")
            .replace("role = \"tester\"", &format!("role = \"{reviewer}\""));
        doc["definition_toml"] = json!(format!("{original}\n{improve}"));
        let team = PortableTeam::parse("daily-arcade", &serde_json::to_vec(&doc).unwrap()).unwrap();
        Workflows::from_team(&team).unwrap()
    }

    #[test]
    fn both_workflows_must_have_an_independent_reviewer_and_one_exact_scope() {
        let (review, _, _) = release_run::tests::fixture();
        let mut scopes = review.publications;
        assert!(!studio_eligible(&review.flows, &scopes));
        let valid = workflows("tester");
        assert!(studio_eligible(&valid, &scopes));
        assert!(!studio_eligible(&workflows("producer"), &scopes));
        assert!(!studio_eligible(&valid, &[]));
        scopes.push(scopes[0].clone());
        assert!(!studio_eligible(&valid, &scopes));
        scopes.pop();
        scopes[0].resource = crate::Id::new("other").unwrap();
        assert!(!studio_eligible(&valid, &scopes));
    }

    #[test]
    fn replay_recovers_the_original_source_without_reselecting_or_upgrading_an_old_run() {
        let id = RunId::new();
        let plain = json!({"flow_id":"improve","params":{"theme":"blue"}});
        let mut request = plain.clone();
        let approval = "first".to_owned();
        assert_eq!(
            bind(&id, &mut request, approval.clone(), None, || None),
            Ok(Delivery::Skip)
        );
        assert_eq!(request, plain);
        let base = ContentDigest::of_bytes(b"first source");
        let first = bind(&id, &mut request, approval.clone(), None, || {
            Some(base.clone())
        })
        .unwrap();
        let saved = &request["params"];
        assert_eq!(
            saved,
            &json!({"theme":"blue","studio":{"approval":approval,"source_sha256":base,
                "run_id":id, "nonce":saved["studio"]["nonce"]}})
        );
        let never = || -> Option<ContentDigest> { panic!("unexpected analytics selection") };
        let mut replay = plain.clone();
        assert_eq!(
            bind(&id, &mut replay, approval.clone(), Some(saved), never),
            Ok(first)
        );
        assert_eq!(replay, request);
        assert!(
            bind(
                &RunId::new(),
                &mut plain.clone(),
                approval.clone(),
                Some(saved),
                never
            )
            .is_err()
        );
        assert!(
            bind(
                &id,
                &mut plain.clone(),
                "replacement".into(),
                Some(saved),
                never
            )
            .is_err()
        );
        assert!(bind(&id, &mut request.clone(), approval.clone(), None, never).is_err());
        let mut changed = saved.clone();
        changed["theme"] = json!("red");
        assert!(
            bind(
                &id,
                &mut plain.clone(),
                approval.clone(),
                Some(&changed),
                never
            )
            .is_err()
        );
        assert_eq!(
            bind(
                &id,
                &mut plain.clone(),
                approval,
                Some(&plain["params"]),
                never
            ),
            Ok(Delivery::Ordinary)
        );
    }

    fn output(run: &mut Value, step: &str, text: &str) {
        let (role, row) = if step == "build" {
            ("producer:main", 1)
        } else {
            ("tester:main", 2)
        };
        let member = roster_member_id_for_identity(role);
        let value = json!({(member.as_str()):text});
        run["root_step_outputs"][step] = value.clone();
        run["step_ledger"][row]["output"] = value;
    }

    #[test]
    fn completed_proposal_needs_an_unambiguous_affirmative_plan_from_the_tester() {
        let (mut review, id, mut run) = release_run::tests::fixture();
        review.flows = workflows("tester");
        let mut request = review.flows.reviewed["prototype"].request(Default::default());
        let Delivery::Deploy(binding) =
            bind(&id, &mut request, "first".into(), None, || panic!()).unwrap()
        else {
            panic!()
        };
        run["flow_definition_digest"] =
            json!(review.flows.reviewed["prototype"].definition_digest());
        run["activation_params"] = request["params"].clone();
        let verify = |run: &Value| binding.verified_html(&review, &id, &request, run).is_some();
        assert!(!verify(&run));
        output(&mut run, "review", ACCEPT);
        assert!(verify(&run));
        for path in [
            "/flow_definition_digest",
            "/activation_params/studio/approval",
            "/role_targets/tester/0",
            "/step_ledger/2/output",
            "/status",
        ] {
            let mut wrong = run.clone();
            *wrong.pointer_mut(path).unwrap() = json!("changed");
            assert!(!verify(&wrong), "{path}");
        }
        for response in [
            "APPROVE",
            "APPROVE\nPlaytest []",
            "APPROVE\nPlaytest [{\"tap\":\"Start\"},{\"tap\":\"Ready\"}]",
            &ACCEPT.replace("APPROVE", "DO NOT APPROVE"),
            &format!("Concerns\n{ACCEPT}"),
            &format!("{ACCEPT}\nREJECT"),
        ] {
            output(&mut run, "review", response);
            assert!(!verify(&run), "{response}");
        }
    }

    #[test]
    fn revision_requires_the_exact_single_source_marker_and_bounded_document() {
        let (mut review, id, mut run) = release_run::tests::fixture();
        review.flows = workflows("tester");
        let flow = &review.flows.reviewed["improve"];
        let mut request = flow.request(Default::default());
        let base = ContentDigest::of_bytes(b"first source");
        let Delivery::Deploy(binding) = bind(&id, &mut request, "first".into(), None, || {
            Some(base.clone())
        })
        .unwrap() else {
            panic!()
        };
        run["flow_id"] = json!("improve");
        run["flow_definition_digest"] = json!(flow.definition_digest());
        run["activation_params"] = request["params"].clone();
        output(&mut run, "review", ACCEPT);
        let mut accepts = |prefix: &str| {
            let text = format!(
                "<!doctype html>{prefix}<html>revision</html>\n{}",
                review.publications[0].review_line()
            );
            output(&mut run, "build", &text);
            binding
                .verified_html(&review, &id, &request, &run)
                .is_some()
        };
        let marker = format!("<!-- studio-base:{base} -->");
        assert!(accepts(&marker));
        assert!(!accepts(""));
        assert!(!accepts(&marker.repeat(2)));
        assert!(!accepts(&format!(
            "<!-- studio-base:{} -->",
            ContentDigest::of_bytes(b"other")
        )));
        assert!(!accepts(&format!("{marker}{}", "x".repeat(16 * 1024))));
    }
}
