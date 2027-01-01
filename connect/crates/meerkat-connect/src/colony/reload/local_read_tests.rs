use super::*;
use crate::{Options, TeamSelection, daily, local_catalog};
use clap::Parser;

const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
const BASE: &[u8] = include_bytes!("../../../examples/portable_team/launch-brief.history.json");
const DECISION: &[u8] =
    include_bytes!("../../../examples/portable_team/launch-brief.decision.json");
const PROJECT: &str = "launch-brief";

fn extension(resource: &str) -> Vec<u8> {
    let mut source: Value = serde_json::from_slice(DECISION).unwrap();
    source["snapshots"][0]["resource"] = json!(resource);
    source["snapshots"][0]["tool"] = json!(resource);
    serde_json::to_vec(&json!({
        "local_read_v1":{"member":"researcher:main","operation":"documents.read",
                         "resource":resource,"purpose":"decision-context"},
        "source":source
    }))
    .unwrap()
}

#[test]
fn local_read_survives_preflight_and_only_missing_bindings_can_be_added_live() -> Result<()> {
    let additions = [extension("archive")];
    let (team, catalog) = local_catalog(PROJECT, TEAM, Some(BASE), &additions)?;
    let config = meerkat_core::Config::default();
    let (reads, _) = http::Accounts::attach(&catalog, None, &config)?;
    let prepared = team.prepare_meta(Some(reads))?;
    assert_eq!(prepared.optional_reads.len(), 1);
    assert_eq!(prepared.optional_reads[0].name.as_str(), "archive");
    assert_eq!(prepared.unconfigured_reads.len(), 1);
    let review = operator::Review {
        available: prepared.optional_reads,
        missing: prepared.unconfigured_reads,
        ..Default::default()
    };

    let selection = TeamSelection {
        revision: 1,
        generation: uuid::Uuid::new_v4(),
        active: ContentDigest::of_bytes(TEAM),
        previous: None,
    };
    let options = Options::try_parse_from([
        "meerkat-colony",
        "--project",
        PROJECT,
        "--team",
        "team.json",
        "--approved-sha256",
        selection.active.as_str(),
        "--check",
    ])?;
    let inputs = Inputs {
        selection: &selection,
        unattended: false,
        #[cfg(any(unix, windows))]
        background: None,
        options: &options,
        team: TEAM,
        destination: Some(BASE),
        additions: &additions,
        config: &config,
    };
    let (_, sources) = inputs.reviewed_plan()?;
    let mut names = inputs.reserved_names(sources)?;
    assert_eq!(names.allocate("archive", 1).0, "archive_2");

    let report = inputs.preview_report(&review, DECISION)?;
    assert_eq!(report["additional_reads"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["additional_reads"][0]["resource"],
        "project-documents"
    );
    assert!(inputs.preview_report(&review, &extension("other")).is_err());

    // Even a change in the wrapper's whitespace invalidates the schedule.
    let (binding, earlier) = daily::bindings(&inputs);
    let (base, empty) = daily::bindings(&Inputs {
        additions: &[],
        ..inputs
    });
    assert!(empty.is_empty());
    assert_eq!(earlier, [base]);
    let mut changed = additions.clone();
    changed[0].push(b' ');
    assert_ne!(
        binding,
        daily::bindings(&Inputs {
            additions: &changed,
            ..inputs
        })
        .0
    );
    Ok(())
}
