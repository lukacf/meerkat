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

/// What a stock text that names comms tools tells a session whose tool list
/// does not show one of them, or whose policy refuses a call. The comms tool
/// usage text of `meerkat-tools` carries the same sentence.
const MISSING_TOOL_RULE: &str = "A tool named here that your tool list does not show is not \
     available to you: do not call it. A call your policy refuses stays refused: do not retry \
     it; say in your reply what you could not do.";

/// The comms tools each skill of this crate tells its reader to use.
const NAMED_COMMS_TOOLS: [&str; 5] = [
    "peers",
    "reply_to_peer",
    "send_message",
    "send_request",
    "send_response",
];

/// The words `mob-communication` and `mob-communication-core` put in
/// backticks that are no tool: the arguments and values of the comms tools
/// they describe.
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

/// The words `multi-agent-comms` puts in backticks that are no tool: the
/// two session options it describes and one argument of the comms tools.
const MULTI_AGENT_COMMS_ARGUMENT_WORDS: [&str; 3] = ["comms_name", "keep_alive", "peer_id"];

/// One skill of this crate held against the comms tools the crate defines:
/// every word the text puts in backticks is one of those tools or one of
/// `argument_words`, so a tool name the family does not have fails here; the
/// tools it names are the five above; and the text says what a tool that is
/// not offered, or a refused call, means for the reader.
async fn assert_held_against_the_comms_tools(slug: &str, argument_words: &[&str]) {
    meerkat_comms::link_embedded_skill_registrations();
    let body = EmbeddedSkillSource::new()
        .load(&builtin_skill_key(slug))
        .await
        .expect("the skill must be registered by meerkat-comms")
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
                argument_words.contains(&word),
                "{slug} puts {word:?} in backticks: it is no comms tool and no known argument \
                 word"
            );
        }
    }
    assert_eq!(
        named,
        std::collections::BTreeSet::from(NAMED_COMMS_TOOLS),
        "the comms tools {slug} names"
    );

    let text = body.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        text.contains(MISSING_TOOL_RULE),
        "{slug} must say what a tool that is not offered, or a refused call, means"
    );
}

/// A mob member that holds a WorkGraph tool is given this text, whatever its
/// allow and deny lists leave it of the comms tools.
#[tokio::test]
async fn mob_communication_names_comms_tools_only_and_says_what_a_missing_one_means() {
    assert_held_against_the_comms_tools("mob-communication", &MOB_COMMUNICATION_ARGUMENT_WORDS)
        .await;
}

/// Any other mob member is given this text, the same without the WorkGraph
/// passages, whatever its allow and deny lists leave it of the comms tools.
#[tokio::test]
async fn mob_communication_core_names_comms_tools_only_and_says_what_a_missing_one_means() {
    assert_held_against_the_comms_tools(
        "mob-communication-core",
        &MOB_COMMUNICATION_ARGUMENT_WORDS,
    )
    .await;
}

/// A session with comms is listed this text and handed it by key, whatever
/// its allow and deny lists leave it.
#[tokio::test]
async fn multi_agent_comms_names_comms_tools_only_and_says_what_a_missing_one_means() {
    assert_held_against_the_comms_tools("multi-agent-comms", &MULTI_AGENT_COMMS_ARGUMENT_WORDS)
        .await;
}
