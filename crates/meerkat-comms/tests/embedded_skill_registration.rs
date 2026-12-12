#![allow(clippy::expect_used)]

use meerkat_core::skills::{SkillKey, SkillName, SkillSource};
use meerkat_skills::EmbeddedSkillSource;

fn builtin_skill_key(slug: &str) -> SkillKey {
    SkillKey::builtin(SkillName::parse(slug).expect("valid builtin skill name"))
}

#[tokio::test]
async fn comms_crate_owns_and_registers_both_embedded_comms_skills() {
    // Force the component crate itself into the test binary; successful loads
    // below then prove ownership rather than a facade-side duplicate.
    meerkat_comms::link_embedded_skill_registrations();
    let source = EmbeddedSkillSource::new();

    for slug in [
        "multi-agent-comms",
        "mob-communication",
        "mob-communication-core",
    ] {
        let skill = source
            .load(&builtin_skill_key(slug))
            .await
            .expect("comms-owned embedded skill must load");
        assert_eq!(skill.descriptor.key.skill_name.as_str(), slug);
    }

    let mob_skill = source
        .load(&builtin_skill_key("mob-communication"))
        .await
        .expect("mob-communication must be registered by meerkat-comms");
    assert!(
        mob_skill.body.contains("send_request")
            && mob_skill.body.contains("send_message")
            && mob_skill.body.contains("do not reply"),
        "the comms-owned body must retain concrete tool-kind guidance"
    );
}

/// The three WorkGraph passages of `mob-communication`, in file order. The
/// text given to a member without WorkGraph tools (`mob-communication-core`)
/// is the full text with exactly these taken out.
const WORKGRAPH_PASSAGES: [&str; 3] = [
    " and\nWorkGraph for shared durable work when WorkGraph tools are available",
    "- Use WorkGraph for durable claims, dependencies, evidence, and terminal\n  \
     outcomes that other mob members must share.\n",
    "- Treat peer delivery as wakeup acceleration. Persist shared work in WorkGraph\n  \
     before sending a peer wake; delivery and handoff receipts do not authorize a\n  \
     WorkGraph claim or prove the work completed.\n",
];

/// One owner of the text: an edit of either file without the other is red.
#[tokio::test]
async fn mob_communication_core_is_the_full_text_without_the_workgraph_passages() {
    meerkat_comms::link_embedded_skill_registrations();
    let source = EmbeddedSkillSource::new();
    let full = source
        .load(&builtin_skill_key("mob-communication"))
        .await
        .expect("mob-communication must be registered")
        .body;
    let core = source
        .load(&builtin_skill_key("mob-communication-core"))
        .await
        .expect("mob-communication-core must be registered")
        .body;

    let mut derived = full.clone();
    for passage in WORKGRAPH_PASSAGES {
        assert_eq!(
            full.matches(passage).count(),
            1,
            "each WorkGraph passage must occur exactly once in the full text: {passage:?}"
        );
        derived = derived.replacen(passage, "", 1);
    }
    assert!(
        !derived.contains("WorkGraph"),
        "the full text names WorkGraph outside the three passages; the core text \
         must not keep it"
    );
    assert_eq!(
        core, derived,
        "mob-communication-core must equal mob-communication with exactly the \
         three WorkGraph passages taken out"
    );
}

#[cfg(feature = "capability")]
#[test]
fn direct_default_dependency_keeps_comms_capability_available() {
    let (_, status) = meerkat_capabilities::resolve_capabilities(&meerkat_core::Config::default())
        .into_iter()
        .find(|(registration, _)| registration.id == meerkat_capabilities::CapabilityId::Comms)
        .expect("direct default meerkat-comms dependency must register Comms");

    assert!(matches!(
        status,
        meerkat_capabilities::CapabilityStatus::Available
    ));
}
