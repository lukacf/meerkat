#![cfg(feature = "skills")]
#![allow(clippy::expect_used)]

use meerkat_contracts::{CapabilityStatus, available_capabilities, resolve_capabilities};
use meerkat_core::skills::{
    CapabilityId, SkillEngine, SkillFilter, SkillKey, SkillName, SkillSource,
};
use meerkat_skills::{DefaultSkillEngine, EmbeddedSkillSource};

fn builtin_skill_key(slug: &str) -> SkillKey {
    SkillKey::builtin(SkillName::parse(slug).expect("valid skill name"))
}

fn capability(slug: &str) -> CapabilityId {
    CapabilityId::parse(slug).expect("valid capability")
}

async fn embedded_skill_names_with_capabilities(caps: &[&str]) -> Vec<String> {
    let engine = DefaultSkillEngine::new(
        EmbeddedSkillSource::new(),
        caps.iter().map(|slug| capability(slug)).collect(),
    );
    engine
        .list_skills(&SkillFilter::default())
        .await
        .expect("list embedded skills")
        .into_iter()
        .map(|skill| skill.key.skill_name.to_string())
        .collect()
}

#[tokio::test]
async fn skills_feature_links_comms_owned_mob_communication_for_cross_surface_resume() {
    let _ = meerkat::SESSION_VERSION;
    let source = EmbeddedSkillSource::new();
    let key = builtin_skill_key("mob-communication");
    let result = source.load(&key).await;
    assert!(
        result.is_ok(),
        "the skills facade feature must mechanically link the comms-owned \
         mob-communication declaration"
    );
    let Ok(skill) = result else {
        unreachable!("asserted embedded mob communication skill is available above");
    };

    assert_eq!(
        skill.descriptor.key.skill_name.as_str(),
        "mob-communication"
    );
    assert_eq!(skill.descriptor.name, "mob-communication");
    assert_eq!(
        skill.descriptor.description,
        "How to communicate with peers in a collaborative mob"
    );
    // Content pin against dead-copy swaps: the load-bearing operating rules
    // must be present in the feature-owned body that the facade links.
    assert!(
        skill.body.contains("send_request")
            && skill.body.contains("send_message")
            && skill.body.contains("do not reply"),
        "the canonical body's concrete tool-kind guidance must be present in \
         the registered mob-communication skill"
    );
}

#[tokio::test]
async fn base_crate_registers_cli_reference_for_help_surface() {
    let _ = meerkat::SESSION_VERSION;
    let source = EmbeddedSkillSource::new();
    let key = builtin_skill_key("meerkat-cli-reference");
    let skill = source
        .load(&key)
        .await
        .expect("meerkat-cli-reference should be registered from the base crate");

    assert_eq!(skill.descriptor.key, key);
    assert_eq!(skill.descriptor.name, "meerkat-cli-reference");
    assert!(skill.body.contains("There is no `--tools all`"));
    assert!(
        skill
            .body
            .contains("rkat blob get <BLOB-ID> --output fox.png")
    );
}

#[tokio::test]
async fn companion_skills_load_from_builtin_source_by_stable_slug() {
    let _ = std::any::TypeId::of::<meerkat::WorkGraphService>();
    let _ = std::any::TypeId::of::<meerkat::ScheduleService>();
    let source = EmbeddedSkillSource::new();

    let slugs = [
        "task-workflow",
        "shell-patterns",
        "mob-communication",
        "hook-authoring",
        "workgraph-workflow",
        "work-orders",
        "schedule-workflow",
        "skill-discovery-workflow",
        "builtin-utilities-workflow",
        #[cfg(feature = "mcp")]
        "mcp-server-setup",
        #[cfg(feature = "comms")]
        "multi-agent-comms",
        #[cfg(feature = "memory-store-session")]
        "memory-retrieval",
        #[cfg(feature = "session-store")]
        "session-management",
    ];

    for slug in slugs {
        let result = source.load(&builtin_skill_key(slug)).await;
        assert!(
            result.is_ok(),
            "{slug} should load from builtin source: {result:?}"
        );
        let Ok(doc) = result else {
            continue;
        };
        assert_eq!(doc.descriptor.key.skill_name.as_str(), slug);
    }
}

#[tokio::test]
async fn companion_skills_are_listed_only_when_capabilities_are_available() {
    let _ = std::any::TypeId::of::<meerkat::WorkGraphService>();
    let _ = std::any::TypeId::of::<meerkat::ScheduleService>();

    let without_caps = embedded_skill_names_with_capabilities(&[]).await;
    assert!(!without_caps.iter().any(|name| name == "workgraph-workflow"));
    assert!(!without_caps.iter().any(|name| name == "work-orders"));
    assert!(!without_caps.iter().any(|name| name == "schedule-workflow"));
    assert!(!without_caps.iter().any(|name| name == "mob-communication"));

    let workgraph_caps = embedded_skill_names_with_capabilities(&["work_graph"]).await;
    assert!(
        workgraph_caps
            .iter()
            .any(|name| name == "workgraph-workflow")
    );
    assert!(workgraph_caps.iter().any(|name| name == "work-orders"));
    assert!(
        !workgraph_caps
            .iter()
            .any(|name| name == "schedule-workflow")
    );

    let schedule_caps = embedded_skill_names_with_capabilities(&["schedule"]).await;
    assert!(schedule_caps.iter().any(|name| name == "schedule-workflow"));
    assert!(
        !schedule_caps
            .iter()
            .any(|name| name == "workgraph-workflow")
    );

    let comms_caps = embedded_skill_names_with_capabilities(&["comms"]).await;
    assert!(comms_caps.iter().any(|name| name == "mob-communication"));
}

#[cfg(not(feature = "comms"))]
#[test]
fn skills_only_linkage_keeps_comms_capability_not_compiled() {
    let config = meerkat_core::Config::default();
    let (registration, status) = resolve_capabilities(&config)
        .into_iter()
        .find(|(registration, _)| registration.id == meerkat_contracts::CapabilityId::Comms)
        .expect("the linked comms owner must declare its capability metadata");

    assert_eq!(registration.requires_feature, Some("comms"));
    assert!(matches!(
        status,
        CapabilityStatus::NotCompiled { ref feature } if feature.as_ref() == "comms"
    ));
    assert!(
        !available_capabilities(&config).contains(&meerkat_contracts::CapabilityId::Comms),
        "skills-only linkage must not advertise comms as publicly available"
    );
}

#[cfg(feature = "comms")]
#[test]
fn comms_feature_enables_comms_capability_registration() {
    let config = meerkat_core::Config::default();
    let (_, status) = resolve_capabilities(&config)
        .into_iter()
        .find(|(registration, _)| registration.id == meerkat_contracts::CapabilityId::Comms)
        .expect("comms feature must link the owner capability registration");

    assert!(matches!(status, CapabilityStatus::Available));
    assert!(available_capabilities(&config).contains(&meerkat_contracts::CapabilityId::Comms));
}

#[test]
fn companion_skills_are_not_help_preloads() {
    let preload = meerkat::help::platform_preload_skill_names();
    assert!(!preload.iter().any(|name| name == "workgraph-workflow"));
    assert!(!preload.iter().any(|name| name == "schedule-workflow"));
}

#[test]
fn skills_crate_registers_skills_capability_for_composed_runtime() {
    let _ = meerkat::SESSION_VERSION;
    let mut config = meerkat_core::Config::default();

    assert!(
        available_capabilities(&config).contains(&meerkat_contracts::CapabilityId::Skills),
        "skills-enabled composed runtime should register the skills capability"
    );

    config.skills.enabled = false;
    let skills_status = resolve_capabilities(&config)
        .into_iter()
        .find_map(|(registration, status)| {
            (registration.id == meerkat_contracts::CapabilityId::Skills).then_some(status)
        })
        .expect("skills capability registration should exist");

    assert!(matches!(
        skills_status,
        CapabilityStatus::DisabledByPolicy { .. }
    ));
}

/// The built-in tool families a skill text can name beside WorkGraph's own.
const OTHER_TOOL_FAMILIES: [&str; 10] = [
    "shell",
    "tasks",
    "utility",
    "comms",
    "skills",
    "web_search",
    "brain_swap",
    "image_generation",
    "memory",
    "schedule",
];

/// The WorkGraph workflow is given to a member that holds a WorkGraph tool,
/// whatever else it holds, so a tool of another family may be named there
/// only under a condition. The text is held against every other family's own
/// name list: a name of one of them, or a pattern over them such as
/// `task_*`, must stand in a rule that begins with the condition.
#[tokio::test]
async fn the_workgraph_workflow_names_another_familys_tools_only_under_a_condition() {
    let _ = std::any::TypeId::of::<meerkat::WorkGraphService>();
    let body = EmbeddedSkillSource::new()
        .load(&builtin_skill_key("workgraph-workflow"))
        .await
        .expect("workgraph-workflow should load from the builtin source")
        .body;

    let other_tools: Vec<&str> = OTHER_TOOL_FAMILIES
        .iter()
        .flat_map(|family| {
            meerkat::tool_family_names(family).expect("every listed name is a built-in tool family")
        })
        .collect();
    let names_another_family = |word: &str| match word.strip_suffix('*') {
        Some(prefix) => {
            !prefix.is_empty() && other_tools.iter().any(|tool| tool.starts_with(prefix))
        }
        None => other_tools.contains(&word),
    };

    let mut found = Vec::new();
    // One rule of the text: a list item, or what stands before the first.
    for rule in body.split("\n- ") {
        let named: Vec<&str> = rule
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|&word| names_another_family(word))
            .collect();
        if named.is_empty() {
            continue;
        }
        let rule_text = rule.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            rule_text.starts_with("If your tools include"),
            "workgraph-workflow names {named:?}, tools of another family, in a rule that \
             states no condition: {rule_text}"
        );
        found.extend(named);
    }
    assert_eq!(
        found,
        ["task_*"],
        "the other families' tools workgraph-workflow names"
    );
}

/// The stock texts that tell a session to use comms tools (the two comms
/// skills and the comms tool usage text) say one and the same thing about a
/// tool its list does not show and a call its policy refuses. Each owning
/// crate holds its own text to the sentence; this row holds the texts to
/// each other.
#[cfg(feature = "comms")]
#[tokio::test]
async fn the_texts_that_name_comms_tools_share_one_rule_for_a_missing_tool() {
    const RULE: &str = "A tool named here that your tool list does not show is not available \
         to you: do not call it. A call your policy refuses stays refused: do not retry it; \
         say in your reply what you could not do.";
    let _ = meerkat::SESSION_VERSION;

    for slug in ["mob-communication", "multi-agent-comms"] {
        let text = EmbeddedSkillSource::new()
            .load(&builtin_skill_key(slug))
            .await
            .expect("a comms skill should load from the builtin source")
            .body
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(text.matches(RULE).count(), 1, "{slug} states the rule once");
    }
    assert_eq!(
        meerkat::CommsToolSurface::usage_instructions()
            .matches(RULE)
            .count(),
        1,
        "the comms tool usage text states the rule once"
    );
}
