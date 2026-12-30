//! The studio report is an ordinary required read. Both the startup review
//! and browser host derive its exact scope and destination from the team.
use super::{
    Config, Path, PortableTeam, ReadRequirement, Result, Value, allow_public, json, requirements,
};
use crate::{
    daily,
    operator::Workflows,
    reload::Inputs,
    studio::{Studio, report_path},
};

pub(super) fn scope(row: ReadRequirement<'_>) -> bool {
    !row.operator_reviewed
        && row.member.as_str() == "producer:main"
        && row.access.operation.as_str() == "analytics.read"
        && row.access.resource.as_str() == "arcade-usage"
        && row.purpose.as_str() == "game-improvement"
}

fn declared(team: &PortableTeam) -> Result<Option<(ReadRequirement<'_>, String)>> {
    let mut matches = requirements(team)?.filter(|(row, _, _)| scope(*row));
    let first = matches.next().map(|(row, tool, _)| (row, tool));
    if matches.next().is_some() {
        return Err("Ambiguous studio usage report.".into());
    }
    Ok(first)
}

// Called only after the destination has confirmed the exact report below.
pub(crate) fn tool(team: &PortableTeam) -> Option<String> {
    declared(team).ok()?.map(|(_, tool)| tool)
}

fn binding(team: &PortableTeam, root: &Path) -> Result<Option<Value>> {
    let Some((row, tool)) = declared(team)? else {
        return Ok(None);
    };
    let path = report_path(root);
    let Some(path) = path.to_str() else {
        return Ok(None);
    };
    Ok(Some(json!({
        "member":row.member, "operation":row.access.operation,
        "resource":row.access.resource, "purpose":row.purpose, "tool":tool,
        "path":path, "max_age_seconds":604800,
    })))
}

pub(super) fn report(team: &PortableTeam, config: &Config, root: &Path) -> Result<Option<Value>> {
    if !allow_public(config) || team.publication_requests().is_empty() {
        return Ok(None);
    }
    if !daily::studio_eligible(&Workflows::from_team(team)?, team.publication_requests()) {
        return Ok(None);
    }
    binding(team, root)
}

// The destination was already verified by the deployment loader. Require
// the exact approved read here too, including its host-owned path. A pasted
// analytics excerpt or an unrelated report cannot enable publication.
pub(crate) fn host(
    inputs: &Inputs<'_>,
    team: &PortableTeam,
    flows: &Workflows,
) -> Result<Option<Studio>> {
    if !inputs.browser()
        || !allow_public(inputs.config)
        || !daily::studio_eligible(flows, team.publication_requests())
    {
        return Ok(None);
    }
    let (Some(root), Some(bytes)) = (&inputs.options.state_dir, inputs.destination) else {
        return Ok(None);
    };
    let Some(expected) = binding(team, root)? else {
        return Ok(None);
    };
    let destination: Value = serde_json::from_slice(bytes)?;
    Ok(matches_report(&destination, &expected).then(|| Studio::new(root)))
}

fn matches_report(destination: &Value, expected: &Value) -> bool {
    let Some(reports) = destination["startup_reports"].as_array() else {
        return false;
    };
    let mut same_path = reports.iter().filter(|row| row["path"] == expected["path"]);
    same_path.next() == Some(expected) && same_path.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn preparing_and_approving_the_studio_read_does_not_start_a_player() -> Result<()> {
        use crate::startup_review::{Action, Binding, Review};

        let mut doc: Value = serde_json::from_slice(include_bytes!(
            "../../../tests/fixtures/portable/studio.json"
        ))?;
        let original = doc["definition_toml"].as_str().unwrap();
        let improve = original[original.find("[flows.prototype]").unwrap()..]
            .replace("[flows.prototype", "[flows.improve");
        doc["definition_toml"] = json!(format!("{original}\n{improve}"));
        let read = &mut doc["requirements"]["needs"][0];
        read["operation"] = json!("analytics.read");
        read["resource"] = json!("arcade-usage");
        read["purpose"] = json!("game-improvement");
        let bytes = serde_json::to_vec(&doc)?;
        let team = PortableTeam::parse("daily-arcade", &bytes)?;
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?.join("state");
        let config = Config::default();
        let mut review = Review::open(&team, &bytes, &config, &root).await?;
        let view = review.view(&team, &config)?;
        assert_eq!(view["allow_studio"], true);
        assert_eq!(view["studio_report_path"], json!(report_path(&root)));
        let prepare = Action::Prepare {
            bindings: vec![Binding::Studio {}],
        };
        let offer = review.act(&team, &bytes, &config, &root, prepare).await?;
        assert!(!review.ready());
        assert!(!root.exists());
        let report = binding(&team, &root)?.unwrap();
        assert_eq!(tool(&team).as_deref(), report["tool"].as_str());
        assert!(matches_report(&offer["review"], &report));
        let authorize = serde_json::from_value(json!({
            "action":"authorize","review_id":offer["review_id"],
            "destination_sha256":offer["destination_sha256"],"confirm":"daily-arcade"
        }))?;
        review.act(&team, &bytes, &config, &root, authorize).await?;
        assert!(review.ready());
        assert_eq!(
            review.view(&team, &config)?["saved_sources"][0]["kind"],
            "report"
        );
        assert!(!root.join(".studio").exists());
        Ok(())
    }

    #[test]
    fn a_studio_report_is_limited_to_the_approved_producer_and_path() {
        let expected = json!({
            "member":"producer:main", "operation":"analytics.read", "resource":"arcade-usage",
            "purpose":"game-improvement","tool":"report","path":"/state/.studio/usage.json",
            "max_age_seconds":604800
        });
        let doc = json!({"startup_reports":[expected]});
        assert!(matches_report(&doc, &expected));
        for key in [
            "member",
            "operation",
            "resource",
            "purpose",
            "tool",
            "path",
            "max_age_seconds",
        ] {
            let mut changed = doc.clone();
            changed["startup_reports"][0][key] = json!("other");
            assert!(!matches_report(&changed, &expected));
        }
        let mut extra = expected.clone();
        extra["member"] = json!("tester:main");
        assert!(!matches_report(
            &json!({"startup_reports":[expected,extra]}),
            &expected
        ));
        assert!(!matches_report(&json!({"snapshots":[expected]}), &expected));
    }

    #[tokio::test]
    async fn a_browser_cannot_supply_a_studio_path_or_redirect_an_unrelated_read() -> Result<()> {
        use crate::startup_review::{Action, Binding, Review};
        let bytes = include_bytes!("../../../tests/fixtures/portable/team.json");
        let team = PortableTeam::parse("launch-brief", bytes)?;
        assert_eq!(tool(&team), None);
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("state");
        let config = Config::default();
        let mut review = Review::open(&team, bytes, &config, &root).await?;
        assert!(review.view(&team, &config)?.get("allow_studio").is_none());
        let invalid = json!({"kind":"studio","path":"/tmp/injected"});
        assert!(serde_json::from_value::<Binding>(invalid).is_err());
        let prepare = Action::Prepare {
            bindings: vec![Binding::Studio {}, Binding::Skip {}],
        };
        assert!(
            review
                .act(&team, bytes, &config, &root, prepare)
                .await
                .is_err()
        );
        assert!(!root.exists());
        Ok(())
    }
}
