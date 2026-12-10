//! A session-owned instruction on the stock RPC surface. The model only returns a token;
//! the oracles are committed history and the requests actually received on loopback.

use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::Stdio;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::IntoResponse;
use meerkat_contracts::{
    SessionInstructionStatusResult, SessionInstructionWriteResult, WireContentBlock,
    WireContentInput, WireInstructionEntryIdentity, WireInstructionLowering,
    WireInstructionPendingReason, WireInstructionSlotState, WireInstructionSlotView,
    WireInstructionTargetOwner, WireRunResult, WireSessionHistory,
    WireSessionInstructionDisposition, WireSessionMessage,
};
use meerkat_core::{
    InstructionContentDigest, InstructionEffect, InstructionEntryKind, RunId, SessionId,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::process::Command;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, error::TryRecvError};
use tokio::time::{Duration, timeout};

use super::{RpcEventPump, RpcProcess, spawn_stderr_drain};

type TestResult<T> = Result<T, Box<dyn Error>>;
const REALM: &str = "instruction-smoke";
const MODEL: &str = "instruction-smoke-chat";
const BODY: &str = "Use the ledger tag indigo-731.";
const PROMPTS: [&str; 3] = ["ledger-first", "ledger-after-write", "ledger-follow-up"];
const SSE: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"content\":\"17\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":1,\"total_tokens\":5}}\n\n",
    "data: [DONE]\n\n",
);

#[derive(Debug, Deserialize)]
struct ChatRequest {
    model: String,
    stream: bool,
    messages: Vec<ChatMessage>,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    role: String,
    #[serde(deserialize_with = "chat_text")]
    content: String,
}

fn chat_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match WireContentInput::deserialize(d)? {
        WireContentInput::Text(text) => Ok(text),
        WireContentInput::Blocks(blocks) => blocks
            .into_iter()
            .map(|block| match block {
                WireContentBlock::Text { text } => Ok(text),
                _ => Err(serde::de::Error::custom("unexpected non-text chat content")),
            })
            .collect(),
    }
}

type Observation = Result<ChatRequest, String>;

async fn scripted_model(
    State(sent): State<UnboundedSender<Observation>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let observation = if method == Method::POST
        && uri.path() == "/v1/chat/completions"
        && !headers.contains_key(header::AUTHORIZATION)
    {
        serde_json::from_slice(&body).map_err(|error| error.to_string())
    } else {
        Err(format!(
            "unexpected model endpoint or credentials: {method} {uri}"
        ))
    };
    let status = if observation.is_ok() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    // Record before sending the answer: a completed turn needs no sleep/poll to observe its call.
    let _ = sent.send(observation);
    (status, [(header::CONTENT_TYPE, "text/event-stream")], SSE)
}

fn no_request(requests: &mut UnboundedReceiver<Observation>, stage: &str) {
    assert!(
        matches!(requests.try_recv(), Err(TryRecvError::Empty)),
        "unexpected model traffic at {stage}"
    );
}

fn check_request(
    requests: &mut UnboundedReceiver<Observation>,
    turn: usize,
    entry: Option<&str>,
) -> TestResult<()> {
    let request = requests
        .try_recv()
        .map_err(|error| format!("no model request for turn {turn}: {error}"))??;
    assert_eq!(request.model, MODEL);
    assert!(request.stream);
    let messages = &request.messages;
    let copies: usize = messages
        .iter()
        .map(|m| m.content.matches(BODY).count())
        .sum();
    assert_eq!(
        copies,
        usize::from(entry.is_some()),
        "instruction body copies on turn {turn}"
    );
    if let Some(rendered) = entry {
        assert_eq!(
            rendered.matches(BODY).count(),
            1,
            "turn {turn}: the committed System entry itself must contain the body"
        );
        assert!(
            messages
                .iter()
                .take_while(|m| m.role == "system")
                .any(|m| m.content == rendered),
            "turn {turn}: the actual leading System prefix must carry the committed entry bytes"
        );
    }
    // Notices may also use the user role. Follow the fixture's own inputs and all assistant rows.
    let mut conversation = messages
        .iter()
        .filter(|m| {
            m.role == "assistant" || (m.role == "user" && PROMPTS.contains(&m.content.as_str()))
        })
        .map(|m| (m.role.as_str(), m.content.as_str()));
    for (index, prompt) in PROMPTS[..turn].iter().enumerate() {
        if index != 0 {
            assert_eq!(conversation.next(), Some(("assistant", "17")));
        }
        assert_eq!(conversation.next(), Some(("user", *prompt)));
    }
    assert_eq!(conversation.next(), None);
    no_request(requests, "completed turn");
    Ok(())
}

struct Rpc {
    process: RpcProcess,
    pump: RpcEventPump,
}

impl Rpc {
    async fn open(root: &Path, address: SocketAddr) -> TestResult<Self> {
        let artifact = std::env::var_os("CARGO_BIN_EXE_rkat-rpc")
            .filter(|path| !path.is_empty())
            .ok_or("the smoke runner must set CARGO_BIN_EXE_rkat-rpc to its stock RPC binary")?;
        // Resolve relative to the runner before changing the child's working directory.
        let path = Path::new(&artifact);
        let binary = path.canonicalize().map_err(|error| {
            format!(
                "cannot resolve CARGO_BIN_EXE_rkat-rpc ({}): {error}",
                path.display()
            )
        })?;
        if !binary.is_file() {
            return Err(format!("CARGO_BIN_EXE_rkat-rpc is not a file: {}", path.display()).into());
        }
        let project = root.join("project");
        let home = root.join("home");
        let state = root.join("realms");
        let realm_dir = state.join(REALM);
        let temp = root.join("tmp");
        for dir in [&project, &home, &realm_dir, &temp] {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::write(
            realm_dir.join("config.toml"),
            format!(
                r#"
[self_hosted.servers.loopback]
transport = "openai_compatible"
api_style = "chat_completions"
base_url = "http://{address}/v1"
[self_hosted.models."{MODEL}"]
server = "loopback"
remote_model = "{MODEL}"
[realm."{REALM}".backend.loopback]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "loopback"
[realm."{REALM}".auth.loopback]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}
[realm."{REALM}".binding.loopback]
backend_profile = "loopback"
auth_profile = "loopback"
"#
            ),
        )
        .await?;
        let mut child = Command::new(binary)
            .env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("TMPDIR", &temp)
            .current_dir(&project)
            .args([
                "--realm",
                REALM,
                "--realm-backend",
                "sqlite",
                "--state-root",
            ])
            .arg(state)
            .arg("--context-root")
            .arg(&project)
            .arg("--user-config-root")
            .arg(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().ok_or("missing RPC stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("missing RPC stdout")?);
        let (stderr_buffer, stderr_task) =
            spawn_stderr_drain(child.stderr.take().ok_or("missing RPC stderr")?);
        Ok(Self {
            process: RpcProcess {
                child,
                stdin,
                stdout,
                stderr_buffer,
                stderr_task,
            },
            pump: RpcEventPump::default(),
        })
    }

    async fn call<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> TestResult<T> {
        let result = self
            .pump
            .call(&mut self.process, method, params, 90)
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    async fn history(&mut self, id: &SessionId) -> TestResult<Vec<WireSessionMessage>> {
        let page: WireSessionHistory = self
            .call(
                "session/history",
                json!({ "session_id": id, "offset": 0, "limit": 100 }),
            )
            .await?;
        assert_eq!(&page.session_id, id);
        assert_eq!(page.offset, 0);
        assert!(
            !page.has_more,
            "the small fixture requires a complete history"
        );
        assert_eq!(page.messages.len(), page.message_count);
        Ok(page.messages)
    }

    async fn finish(self) -> TestResult<()> {
        let mut process = self.process;
        drop(process.stdin);
        let status = timeout(Duration::from_secs(30), process.child.wait()).await??;
        process.stderr_task.await?;
        assert!(
            status.success(),
            "RPC exit {status}: {}",
            process.stderr_buffer.lock().await
        );
        Ok(())
    }
}

// Inspect only the newly committed suffix. There must be one ordinary user input followed by
// one completed assistant row. Its run ID is stamped by the runtime, not supplied by this test.
fn turn_rows<'a>(rows: &'a [WireSessionMessage], prompt: &str) -> (usize, &'a RunId) {
    let mut conversation = rows.iter().enumerate().filter(|(_, row)| match row {
        WireSessionMessage::User {
            transcript_role, ..
        } => transcript_role.is_conversational(),
        WireSessionMessage::BlockAssistant { .. } => true,
        _ => false,
    });
    let Some((
        index,
        WireSessionMessage::User {
            content: WireContentInput::Text(text),
            ..
        },
    )) = conversation.next()
    else {
        panic!("missing committed ordinary input for {prompt}");
    };
    assert_eq!(text, prompt);
    let Some((
        _,
        WireSessionMessage::BlockAssistant {
            run_id: Some(run), ..
        },
    )) = conversation.next()
    else {
        panic!("missing committed assistant run for {prompt}");
    };
    assert!(conversation.next().is_none());
    (index, run)
}

fn entry_count(rows: &[WireSessionMessage]) -> usize {
    rows.iter()
        .filter(|r| {
            matches!(
                r,
                WireSessionMessage::System {
                    instruction_entry: Some(_),
                    ..
                }
            )
        })
        .count()
}

fn unchanged_prefix(before: &[WireSessionMessage], after: &[WireSessionMessage]) -> TestResult<()> {
    let prefix = after
        .get(..before.len())
        .ok_or("committed history shrank")?;
    assert_eq!(
        serde_json::to_value(prefix)?,
        serde_json::to_value(before)?,
        "a prior transcript row changed"
    );
    Ok(())
}

async fn journey(
    root: &Path,
    address: SocketAddr,
    mut requests: UnboundedReceiver<Observation>,
) -> TestResult<()> {
    let mut rpc = Rpc::open(root, address).await?;
    let _: Value = rpc.call("initialize", json!({})).await?;
    let created: WireRunResult = rpc.call("session/create", json!({
        "model": MODEL, "provider": "self_hosted", "auth_binding": {"realm": REALM, "binding": "loopback"},
        "enable_builtins": false, "enable_shell": false, "prompt": PROMPTS[0]
    })).await?;
    assert_eq!((created.turns, created.tool_calls), (1, 0));
    let id = created.session_id;
    let session = json!({"session_id": id});
    let before = rpc.history(&id).await?;
    let (_, first_run) = turn_rows(&before, PROMPTS[0]);
    assert_eq!(entry_count(&before), 0);
    check_request(&mut requests, 1, None)?;

    let write: SessionInstructionWriteResult = rpc.call("session/set_instruction", json!({
        "session_id": id, "namespace": "smoke.ledger", "key": "tag", "revision": 1, "body": BODY
    })).await?;
    assert_eq!(write.session_id, id.to_string());
    assert_eq!(
        (
            write.namespace.as_str(),
            write.key.as_str(),
            write.revision.get()
        ),
        ("smoke.ledger", "tag", 1)
    );
    assert_eq!(
        write.disposition,
        WireSessionInstructionDisposition::Recorded
    );
    assert_eq!(write.target_generation, 1);
    let pending: SessionInstructionStatusResult = rpc
        .call("session/instruction_status", session.clone())
        .await?;
    assert_eq!(pending.session_id, write.session_id);
    assert_eq!(pending.owner, WireInstructionTargetOwner::Session);
    assert_eq!(
        pending.lowering,
        Some(WireInstructionLowering::LeadingPrefixOnly)
    );
    assert_eq!(
        (pending.target_generation, pending.entry_sequence),
        (write.target_generation, 0)
    );
    let [slot] = pending.slots.as_slice() else {
        panic!("expected only the written slot")
    };
    assert_eq!((&slot.namespace, &slot.key), (&write.namespace, &write.key));
    assert_eq!(
        slot.recorded,
        Some(WireInstructionSlotView {
            revision: write.revision,
            effect: InstructionEffect::Active
        })
    );
    assert_eq!(slot.effective, None);
    assert_eq!(
        slot.state,
        WireInstructionSlotState::Pending {
            reason: WireInstructionPendingReason::AwaitingRunStart
        }
    );
    let after_write = rpc.history(&id).await?;
    assert_eq!(
        after_write.len(),
        before.len(),
        "the write or a read appended history before a fresh run"
    );
    unchanged_prefix(&before, &after_write)?;
    no_request(&mut requests, "write and read before next turn");

    // A new RPC process must recover the edit without making it effective.
    rpc.finish().await?;
    let mut rpc = Rpc::open(root, address).await?;
    let _: Value = rpc.call("initialize", json!({})).await?;
    let recovered: SessionInstructionStatusResult = rpc
        .call("session/instruction_status", session.clone())
        .await?;
    assert_eq!(recovered, pending);
    let history = rpc.history(&id).await?;
    assert_eq!(history.len(), after_write.len());
    unchanged_prefix(&after_write, &history)?;
    no_request(&mut requests, "reopen and read pending edit");

    let turn: WireRunResult = rpc
        .call(
            "turn/start",
            json!({"session_id": id, "prompt": PROMPTS[1]}),
        )
        .await?;
    assert_eq!(turn.session_id, id);
    assert_eq!((turn.turns, turn.tool_calls), (1, 0));
    let applied: SessionInstructionStatusResult = rpc
        .call("session/instruction_status", session.clone())
        .await?;
    assert_eq!(applied.session_id, write.session_id);
    assert_eq!(applied.owner, pending.owner);
    assert_eq!(
        (applied.target_generation, applied.entry_sequence),
        (write.target_generation, 1)
    );
    let [effective_slot] = applied.slots.as_slice() else {
        panic!("expected one applied slot")
    };
    assert_eq!(
        (&effective_slot.namespace, &effective_slot.key),
        (&write.namespace, &write.key)
    );
    assert_eq!(effective_slot.state, WireInstructionSlotState::Effective);
    assert_eq!(effective_slot.recorded, slot.recorded);
    let effect = effective_slot
        .effective
        .as_ref()
        .ok_or("no effective entry after fresh run")?;
    assert_eq!(
        (effect.revision, effect.effect),
        (write.revision, InstructionEffect::Active)
    );
    assert_eq!(
        (effect.kind, effect.entry_sequence),
        (InstructionEntryKind::Delta, applied.entry_sequence)
    );
    let delivered = rpc.history(&id).await?;
    unchanged_prefix(&before, &delivered)?;
    let (second_input, second_run) = turn_rows(&delivered[before.len()..], PROMPTS[1]);
    assert_ne!(first_run, second_run);
    assert_eq!(effect.run_id.as_ref(), Some(second_run));
    assert_eq!(entry_count(&delivered), 1);
    let index = usize::try_from(effect.message_index)?;
    assert!(
        (before.len()..before.len() + second_input).contains(&index),
        "canonical delta belongs between turns"
    );
    let WireSessionMessage::System {
        content,
        instruction_entry: Some(WireInstructionEntryIdentity::Known(entry)),
        ..
    } = &delivered[index]
    else {
        panic!("effective.message_index is not a typed instruction entry");
    };
    assert_eq!(entry.origin_session_id(), &id);
    assert_eq!(entry.run_id(), Some(second_run));
    assert_eq!(
        (
            entry.kind(),
            entry.entry_sequence(),
            entry.target_generation()
        ),
        (effect.kind, effect.entry_sequence, write.target_generation)
    );
    let [active] = entry.active() else {
        panic!("expected one active revision in history")
    };
    assert_eq!(
        (&active.namespace, &active.key, active.revision),
        (&write.namespace, &write.key, write.revision)
    );
    assert_eq!(
        active.content_sha256,
        InstructionContentDigest::for_body(BODY)
    );
    check_request(&mut requests, 2, Some(content))?;

    let turn: WireRunResult = rpc
        .call(
            "turn/start",
            json!({"session_id": id, "prompt": PROMPTS[2]}),
        )
        .await?;
    assert_eq!(turn.session_id, id);
    assert_eq!((turn.turns, turn.tool_calls), (1, 0));
    let later = rpc.history(&id).await?;
    unchanged_prefix(&delivered, &later)?;
    let (_, third_run) = turn_rows(&later[delivered.len()..], PROMPTS[2]);
    assert!(third_run != first_run && third_run != second_run);
    assert_eq!(
        entry_count(&later),
        1,
        "replay of the standing instruction is not a second application"
    );
    assert_eq!(
        rpc.call::<SessionInstructionStatusResult>("session/instruction_status", session)
            .await?,
        applied
    );
    check_request(&mut requests, 3, Some(content))?;
    rpc.finish().await?;
    no_request(&mut requests, "RPC shutdown");
    Ok(())
}

pub(super) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    let (sent, requests) = mpsc::unbounded_channel();
    let app = axum::Router::new()
        .fallback(scripted_model)
        .with_state(sent);
    tokio::select! {
        result = journey(temp.path(), address, requests) => result,
        ended = axum::serve(listener, app) => { ended?; Err("loopback model stopped before RPC shutdown".into()) }
    }
}
