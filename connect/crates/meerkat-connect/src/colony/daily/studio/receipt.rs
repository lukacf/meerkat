//! Evidence from one committed producer turn. A workflow ID and a member's
//! session run ID are different. Join them through Core's typed flow-step
//! notice with the exact scheduled activation, then follow that session run
//! through the tool call, its result and the build credited to the producer.
//! A rotated session, a compacted turn or ambiguous records fail closed.
use crate::{ContentDigest, operator::Review, release_run, startup_review};
use meerkat_core::types::{
    ContentBlock, ContentInput, Message, SessionId, SystemNoticeBlock, SystemNoticeKind, ToolResult,
};
use meerkat_mob::{FlowId, StepId};
use meerkat_mobkit::{UnifiedRuntime, member_comms_id::roster_member_id_for_identity};
use serde_json::Value;
use std::time::Duration;

const WINDOW: usize = 256;

pub(super) async fn confirmed(
    runtime: &UnifiedRuntime,
    review: &Review,
    run: &Value,
    base: &ContentDigest,
) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), read(runtime, review, run, base)).await,
        Ok(Some(true))
    )
}

async fn read(
    runtime: &UnifiedRuntime,
    review: &Review,
    run: &Value,
    base: &ContentDigest,
) -> Option<bool> {
    let team = review.finder_team.as_deref()?;
    let tool = startup_review::studio::tool(team)?;
    let flow = review.flows.reviewed.get("improve")?;
    let build = flow.steps().iter().find(|s| s.step == "build")?;
    let output = release_run::text(run, build)?;
    let member = roster_member_id_for_identity(&build.member);
    let mob = runtime.mob_handle();
    let session = mob.resolve_bridge_session_id(&member).await?;

    // Portable validation allows precisely this one substitution for the
    // dependency-free producer step. Compare the whole typed notice detail,
    // never a substring, an agent quotation or a user-supplied message.
    let definition = team.definition.flows.get(&FlowId::from("improve"))?;
    let step = definition.steps.get(&StepId::from("build"))?;
    let ContentInput::Text(template) = &step.message else {
        return None;
    };
    let prefix = template.strip_suffix("{{ params }}")?;
    let prompt = format!("{prefix}{}", run["activation_params"]);

    // Check one coherent tail page. The first read only locates the window.
    let owner = runtime.mob_runtime();
    let key = session.to_string();
    let count = owner
        .read_session_history(&key, 0, Some(0))
        .await
        .ok()?
        .message_count;
    let offset = count.saturating_sub(WINDOW);
    let page = owner
        .read_session_history(&key, offset, Some(WINDOW))
        .await
        .ok()?;
    if page.session_id != session
        || page.offset != offset
        || page.has_more
        || page.message_count != offset + page.messages.len()
        || mob.resolve_bridge_session_id(&member).await.as_ref() != Some(&session)
    {
        return None;
    }
    Some(matches_turn(
        &page.messages,
        &session,
        &prompt,
        &tool,
        base,
        output,
    ))
}

fn matches_turn(
    messages: &[Message],
    session: &SessionId,
    prompt: &str,
    tool: &str,
    base: &ContentDigest,
    output: &str,
) -> bool {
    let mut starts = messages.iter().enumerate().filter_map(|(index, message)| {
        let Message::SystemNotice(notice) = message else {
            return None;
        };
        let [
            SystemNoticeBlock::RuntimeNotice {
                category,
                detail: Some(detail),
                payload: None,
                content,
            },
        ] = notice.blocks.as_slice()
        else {
            return None;
        };
        let origin = notice.runtime_origin.as_ref()?;
        (notice.kind == SystemNoticeKind::Generic
            && notice.body.as_deref() == Some("Flow step build")
            && category == "flow_step"
            && detail == prompt
            && content.is_empty()
            && &origin.session_id == session)
            .then_some((index, &origin.run_id))
    });
    let Some((index, run)) = starts.next() else {
        return false;
    };
    if starts.next().is_some() {
        return false;
    }
    let mut received = false;
    for (i, message) in messages.iter().enumerate().skip(index + 1) {
        let Message::BlockAssistant(reply) = message else {
            continue;
        };
        if reply.identity.run_id.as_ref() != Some(run) || reply.assistant_message_id.is_none() {
            return false;
        }
        if !reply.has_tool_calls() {
            return received && reply.to_string() == output;
        }
        let Some(Message::ToolResults { results, .. }) = messages.get(i + 1) else {
            continue;
        };
        for call in reply.tool_calls().filter(|c| c.name == tool) {
            if call.id.is_empty() || reply.tool_calls().filter(|c| c.id == call.id).count() != 1 {
                return false;
            }
            let mut matched = results
                .iter()
                .filter(|result| result.tool_use_id == call.id);
            if let Some(result) = matched.next()
                && matched.next().is_none()
                && report(result, base)
            {
                received = true;
            }
        }
    }
    false
}

fn report(result: &ToolResult, base: &ContentDigest) -> bool {
    let [ContentBlock::Text { text }] = result.content.as_slice() else {
        return false;
    };
    if result.is_error
        || !result.settlement_failures.is_empty()
        || serde_json::from_str::<crate::unique_json::UniqueJson>(text).is_err()
    {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let selected = &value["data"]["selected"];
    value["operation"] == "analytics.read"
        && value["resource"] == "arcade-usage"
        && value["purpose"] == "game-improvement"
        && value["as_of_unix"].is_u64()
        && selected["content_sha256"] == base.as_str()
        && selected["source_html"]
            .as_str()
            .is_some_and(|html| ContentDigest::of_bytes(html.as_bytes()) == *base)
        && selected["game"].is_string()
        && value["data"]["games"].as_array().is_some_and(|games| {
            games.iter().any(|game| {
                game["game"] == selected["game"]
                    && game["content_sha256"] == base.as_str()
                    && game["visits"].as_u64().is_some_and(|visits| visits > 0)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::{
        lifecycle::{InputId, RunId},
        types::{AssistantBlock, BlockAssistantMessage, RuntimeAppendOrigin, SystemNoticeMessage},
    };
    use serde_json::json;

    const TOOL: &str = "report_arcade";
    const BUILD: &str = "completed proposal";
    const PROMPT: &str = "Build\n\nActivation parameters:\n{\"studio\":{\"nonce\":\"one\"}}";

    fn example(session: &SessionId, base: &ContentDigest) -> Vec<Message> {
        let run = RunId::new();
        let mut notice = SystemNoticeMessage::with_blocks(
            SystemNoticeKind::Generic,
            Some("Flow step build".into()),
            vec![SystemNoticeBlock::RuntimeNotice {
                category: "flow_step".into(),
                detail: Some(PROMPT.into()),
                payload: None,
                content: vec![],
            }],
        );
        notice.runtime_origin = Some(RuntimeAppendOrigin {
            run_id: run.clone(),
            session_id: session.clone(),
            input_id: InputId::new(),
            append_ordinal: 0,
        });
        let assistant = |block| {
            let mut reply = BlockAssistantMessage::snapshot(vec![block]);
            reply.identity.run_id = Some(run.clone());
            reply.assistant_message_id =
                Some(serde_json::from_value(json!(uuid::Uuid::new_v4())).unwrap());
            Message::BlockAssistant(reply)
        };
        let data = json!({
            "operation":"analytics.read", "resource":"arcade-usage", "purpose":"game-improvement",
            "as_of_unix":42,
            "data":{
                "selected":{"game":"one","content_sha256":base,"source_html":"first source"},
                "games":[{"game":"one","content_sha256":base,"visits":7,"replays":2}]
            }
        });
        vec![
            Message::SystemNotice(notice),
            assistant(AssistantBlock::ToolUse {
                id: "read-one".into(),
                name: TOOL.into(),
                args: serde_json::value::to_raw_value(&json!({})).unwrap(),
                meta: None,
            }),
            Message::tool_results(vec![ToolResult::new(
                "read-one".into(),
                data.to_string(),
                false,
            )]),
            assistant(AssistantBlock::Text {
                text: BUILD.into(),
                meta: None,
            }),
        ]
    }

    #[test]
    fn only_the_committed_native_turn_with_its_own_call_and_build_is_evidence() {
        let session = SessionId::new();
        let base = ContentDigest::of_bytes(b"first source");
        let messages = example(&session, &base);
        let accepts = |rows: &[Message]| matches_turn(rows, &session, PROMPT, TOOL, &base, BUILD);
        assert!(accepts(&messages));
        assert!(!accepts(&messages[1..]));
        assert!(!accepts(&messages[..3]));
        assert!(!accepts(&[messages.clone(), messages.clone()].concat()));
        assert!(!matches_turn(
            &messages,
            &SessionId::new(),
            PROMPT,
            TOOL,
            &base,
            BUILD
        ));
        assert!(!matches_turn(
            &messages,
            &session,
            "another occurrence",
            TOOL,
            &base,
            BUILD
        ));
        assert!(!matches_turn(
            &messages,
            &session,
            PROMPT,
            "different_tool",
            &base,
            BUILD
        ));
        assert!(!matches_turn(
            &messages,
            &session,
            PROMPT,
            TOOL,
            &base,
            "another build"
        ));
        let mut edited = messages.clone();
        let Message::SystemNotice(notice) = &mut edited[0] else {
            panic!()
        };
        notice.runtime_origin = None;
        assert!(!accepts(&edited));
        for i in [1, 3] {
            let mut foreign = messages.clone();
            let Message::BlockAssistant(reply) = &mut foreign[i] else {
                panic!()
            };
            reply.identity.run_id = Some(RunId::new());
            assert!(!accepts(&foreign));
            let mut rewritten = messages.clone();
            let Message::BlockAssistant(reply) = &mut rewritten[i] else {
                panic!()
            };
            reply.assistant_message_id = None;
            assert!(!accepts(&rewritten));
        }
    }

    #[test]
    fn denied_ambiguous_or_substituted_results_never_prove_a_read() {
        let session = SessionId::new();
        let base = ContentDigest::of_bytes(b"first source");
        let mut rows = example(&session, &base);
        let Message::ToolResults { results, .. } = &rows[2] else {
            panic!()
        };
        let original = results[0].clone();
        let mut reject = |results: Vec<ToolResult>| {
            rows[2] = Message::tool_results(results);
            assert!(!matches_turn(&rows, &session, PROMPT, TOOL, &base, BUILD));
        };
        reject(vec![]);
        reject(vec![original.clone(), original.clone()]);
        reject(vec![ToolResult {
            is_error: true,
            ..original.clone()
        }]);
        reject(vec![ToolResult {
            tool_use_id: "other".into(),
            ..original.clone()
        }]);
        for path in [
            "/operation",
            "/resource",
            "/purpose",
            "/as_of_unix",
            "/data/selected/source_html",
            "/data/selected/content_sha256",
            "/data/games/0/game",
            "/data/games/0/visits",
        ] {
            let mut value: Value = serde_json::from_str(&original.text_content()).unwrap();
            *value.pointer_mut(path).unwrap() = json!("wrong");
            reject(vec![ToolResult::new(
                "read-one".into(),
                value.to_string(),
                false,
            )]);
        }
    }
}
