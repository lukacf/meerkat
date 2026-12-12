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

    for slug in ["multi-agent-comms", "mob-communication"] {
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

/// What a stock text that names comms tools tells a session whose tool list
/// does not show one of them, or whose policy refuses a call. The comms tool
/// usage text of `meerkat-tools` carries the same sentence.
const MISSING_TOOL_RULE: &str = "A tool named here that your tool list does not show is not \
     available to you: do not call it. A call your policy refuses stays refused: do not retry \
     it; say in your reply what you could not do.";

/// The words `mob-communication` puts in backticks that are no tool: the
/// arguments and values of the comms tools it describes.
const MOB_COMMUNICATION_ARGUMENT_WORDS: [&str; 9] = [
    "peer_id",
    "reply_to",
    "in_reply_to",
    "accepted",
    "completed",
    "failed",
    "handling_mode: \"queue\"",
    "\"steer\"",
    "sender_taint",
];

/// The text held against the comms tools this crate defines: every word it
/// puts in backticks is one of those tools or one of the argument words
/// above, so a tool name the family does not have fails here. And the text
/// says what a tool that is not offered, or a refused call, means for the
/// reader: a member is given this text whatever its allow and deny lists
/// leave it.
#[tokio::test]
async fn mob_communication_names_comms_tools_only_and_says_what_a_missing_one_means() {
    meerkat_comms::link_embedded_skill_registrations();
    let body = EmbeddedSkillSource::new()
        .load(&builtin_skill_key("mob-communication"))
        .await
        .expect("mob-communication must be registered by meerkat-comms")
        .body;

    let comms_tools: std::collections::BTreeSet<String> = meerkat_comms::comms_tool_defs()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    let mut named = std::collections::BTreeSet::new();
    for word in body.split('`').skip(1).step_by(2) {
        if comms_tools.contains(word) {
            named.insert(word);
        } else {
            assert!(
                MOB_COMMUNICATION_ARGUMENT_WORDS.contains(&word),
                "mob-communication puts {word:?} in backticks: it is no comms tool and no \
                 known argument word"
            );
        }
    }
    assert_eq!(
        named,
        std::collections::BTreeSet::from([
            "peers",
            "reply_to_peer",
            "send_message",
            "send_request",
            "send_response",
        ]),
        "the comms tools mob-communication names"
    );

    let text = body.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        text.contains(MISSING_TOOL_RULE),
        "mob-communication must say what a tool that is not offered, or a refused call, means"
    );
}
