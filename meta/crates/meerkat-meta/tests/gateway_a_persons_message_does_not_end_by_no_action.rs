//! Which turns of a member may end by the `no_action` tool, over the real
//! gateway process.
//!
//! A turn a person waits on is answered in prose: when its model calls
//! `no_action`, the call is refused, typed, and the model is asked again. A
//! turn nobody waits on may end by the declaration: the call is recorded and
//! no further model request follows. The rows:
//!
//! - (a) a Console chat to a member on an Open Console may not end by it;
//! - (b) a Console chat on a Console that requires sign-in may not;
//! - (c) a governed Console send may not (a row of the library, not of
//!   this target: the gateway has no governed-input callback over stdio);
//! - (d1) the fire of a schedule the member made for itself may;
//! - (d2) the fire of a schedule a person made in the Console may, although
//!   it is sent through the Console's own send path as that person;
//! - (e) an operator's unkeyed `meta/send` may: the stated limit, pinned.
//!
//! Each gateway row launches one `rpc_gateway --persistent` process with a
//! mob of one roster member. The model is a loopback chat-completions
//! server run by this test, which records every request: no provider is
//! called. A row reads what the member's model was asked:
//!
//! - refused: a request for the row's message ends on the tool's answer,
//!   and the answer says the declaration was not recorded and why;
//! - recorded: no request ends on a `no_action` answer, and the request for
//!   a later probe message holds the recorded answer in the conversation.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

// The harness holds more than this target uses (a launch's own result, the
// readers of the gateway's standard error).
#[allow(dead_code)]
#[path = "support/gateway_process.rs"]
mod gateway_process;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

use gateway_process::{
    CALL_TOOL, Gateway, Launch, ModelLog, SETTLE_TIMEOUT, answered, carries, host_config_text,
    last_message, requests_where, roster_spec, start_model, texts_of_role, trailing_user_texts,
};

const MOB: &str = "no-action-doors-gateway";
const MODEL: &str = "no-action-doors-test";
/// The one roster member, of the profile `worker`.
const MEMBER: &str = "worker";
const SECRET: &str = "no-action-doors-signing-key-with-enough-bytes";
const ISSUER: &str = "http://127.0.0.1/meta-gateway";
const AUDIENCE: &str = "persistent-gateway";
const USER_EMAIL: &str = "sender@example.com";

/// The declaration every row's model makes.
const DECLARE: &str = r#"no_action {"reason":"nothing_to_do"}"#;
/// The word of the refusal a turn a person waits on answers the declaration
/// with (`refusal` in the tool's answer).
const A_PERSON_WAITS: &str = "answers_operator_prompt";

fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB}"

[profiles.worker]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
builtins = true
comms = true
schedule = true
"#
    )
}

fn token(subject: &str, email: &str) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "iss": ISSUER,
            "aud": AUDIENCE,
            "sub": subject,
            "email": email,
            "exp": chrono::Utc::now().timestamp() + 3600,
        }),
        &jsonwebtoken::EncodingKey::from_secret(SECRET.as_bytes()),
    )
    .expect("sign console token")
}

/// Which Console a row's gateway serves.
#[derive(Clone, Copy)]
enum Console {
    /// No sign-in: no send names a person.
    Open,
    /// JWT sign-in: a person's send names them as its requester.
    SignIn,
}

/// One row's gateway with its model's log. The directories live as long as
/// the row.
struct Row {
    gateway: Gateway,
    log: ModelLog,
    /// The signed-in caller's token; `None` on an Open Console.
    bearer: Option<String>,
    _dirs: [tempfile::TempDir; 3],
}

fn row(label: &str, console: Console) -> Row {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let xdg_state = tempfile::tempdir().expect("XDG state dir");
    let log: ModelLog = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url, MOB, MODEL))
        .expect("write host config");
    let (auth_config, bearer) = match console {
        Console::Open => (None, None),
        Console::SignIn => (
            Some(json!({
                "provider": "jwt",
                "shared_secret": SECRET,
                "email_allowlist": [USER_EMAIL]
            })),
            Some(token("user-subject", USER_EMAIL)),
        ),
    };
    let gateway = Gateway::boot(Launch {
        label,
        state: state.path(),
        host_config: &host_config,
        xdg_state: xdg_state.path(),
        mob_config: mob_config(),
        roster: vec![roster_spec(MEMBER, "worker")],
        auth_config,
        candidate: false,
        runtime_options: None,
        host_tools: None,
    });
    Row {
        gateway,
        log,
        bearer,
        _dirs: [state, config_dir, xdg_state],
    }
}

impl Row {
    /// A Console chat message to the member, as this row's caller.
    fn console_send(&self, marker: &str, content: String) -> Value {
        self.gateway.console_rpc(
            self.bearer.as_deref(),
            "meta/console/send",
            json!({
                "identity": MEMBER,
                "content": content,
                "origin": "console",
                "idempotency_key": format!("{marker}-key"),
                "handling_mode": "queue"
            }),
        )
    }

    /// An operator's unkeyed send to the member over the stdio host.
    fn operator_send(&mut self, content: &str) -> Value {
        self.gateway.call(
            "meta/send",
            json!({ "identity": MEMBER, "content": content }),
        )
    }

    /// The requests the model got that end on a tool's answer to a
    /// `no_action` call.
    fn requests_ending_on_a_declaration_answer(&self) -> Vec<Value> {
        requests_where(&self.log, |request| {
            let (role, text) = last_message(request);
            role == "tool" && text.contains(r#""declared":"no_action""#)
        })
    }

    /// The turn for the message marked `marker` was refused the
    /// declaration: the model was asked again, with the typed refusal.
    fn declaration_was_refused(&mut self, marker: &str, what: &str) {
        let log = Arc::clone(&self.log);
        let asked_again = self.gateway.eventually(SETTLE_TIMEOUT, || {
            !requests_where(&log, |request| {
                carries(request, marker) && last_message(request).0 == "tool"
            })
            .is_empty()
        });
        assert!(
            asked_again,
            "{what}: the model is asked again after its declaration\n{}",
            self.gateway.stderr_tail()
        );
        let answer = requests_where(&self.log, |request| {
            carries(request, marker) && last_message(request).0 == "tool"
        })
        .first()
        .map(|request| last_message(request).1)
        .unwrap_or_default();
        eprintln!("ROW {what}: the tool's answer the model reads: {answer}");
        let body: Value = serde_json::from_str(&answer)
            .unwrap_or_else(|error| panic!("{what}: the answer is JSON ({error}): {answer}"));
        assert_eq!(body["declared"], "no_action", "{what}: {answer}");
        assert_eq!(
            body["recorded"], false,
            "{what}: the declaration is not recorded: {answer}"
        );
        assert_eq!(
            body["refusal"], A_PERSON_WAITS,
            "{what}: the refusal says a person waits on the turn: {answer}"
        );
    }

    /// The turn for the message marked `marker` ended by the declaration:
    /// the model was not asked again, and the request for a later probe
    /// message holds the recorded answer in the member's conversation.
    fn declaration_was_recorded(&mut self, marker: &str, what: &str) {
        let log = Arc::clone(&self.log);
        let declared = self.gateway.eventually(SETTLE_TIMEOUT, || {
            !requests_where(&log, |request| {
                trailing_user_texts(request)
                    .iter()
                    .any(|text| text.contains(marker) && text.contains(CALL_TOOL))
            })
            .is_empty()
        });
        assert!(
            declared,
            "{what}: the model is asked for the turn and declares\n{}",
            self.gateway.stderr_tail()
        );
        // A later message of the operator's: its request holds the
        // conversation so far, the declared turn's answer included.
        let probe = format!("PROBE-AFTER-{marker}");
        self.operator_send(&probe);
        let log = Arc::clone(&self.log);
        let probed = self.gateway.eventually(SETTLE_TIMEOUT, || {
            !requests_where(&log, |request| last_message(request).1.contains(&probe)).is_empty()
        });
        assert!(
            probed,
            "{what}: the member takes a later message\n{}",
            self.gateway.stderr_tail()
        );
        let refused = self.requests_ending_on_a_declaration_answer();
        assert!(
            refused.is_empty(),
            "{what}: no request follows the declaration: {refused:?}"
        );
        let probe_request = requests_where(&self.log, |request| {
            last_message(request).1.contains(&probe)
        })
        .into_iter()
        .next()
        .expect("the probe's request");
        let answers = texts_of_role(&probe_request, "tool");
        eprintln!("ROW {what}: the tool answers in the conversation: {answers:?}");
        assert!(
            answers.iter().any(|answer| {
                answer.contains(r#""declared":"no_action""#) && answer.contains(r#""turn":"ends""#)
            }),
            "{what}: the conversation holds the recorded declaration: {answers:?}"
        );
    }
}

/// (a) A Console chat to a member on an Open Console may not end by
/// `no_action`. The send names no person, and a person waits on it all the
/// same: it came through the Console's own door.
#[test]
fn a_console_chat_on_an_open_console_does_not_end_by_no_action() {
    const MARKER: &str = "CHAT-OPEN";
    let mut row = row("chat-open", Console::Open);
    let sent = row.console_send(MARKER, format!("{MARKER} {CALL_TOOL}{DECLARE}"));
    assert!(
        answered(&sent),
        "the Open Console takes the send: {sent}\n{}",
        row.gateway.stderr_tail()
    );
    row.declaration_was_refused(MARKER, "an Open Console chat");
    row.gateway.shutdown_and_reap();
}

/// (b) The same on a Console that requires sign-in, where the send names
/// its person as the turn's requester.
#[test]
fn a_console_chat_on_a_sign_in_console_does_not_end_by_no_action() {
    const MARKER: &str = "CHAT-SIGNED";
    let mut row = row("chat-signed", Console::SignIn);
    let sent = row.console_send(MARKER, format!("{MARKER} {CALL_TOOL}{DECLARE}"));
    assert!(
        answered(&sent),
        "the Console takes the signed-in send: {sent}\n{}",
        row.gateway.stderr_tail()
    );
    row.declaration_was_refused(MARKER, "a signed-in Console chat");
    row.gateway.shutdown_and_reap();
}

// (c) A governed Console send is not a row of this target: the gateway
// process has no governed-input callback over stdio. The library's own row
// reads the prompt such a send hands the host's binder: it is of the
// operator origin and says nothing of host work, which is what the runtime
// reads where it refuses the declaration.

/// (d1) The fire of a schedule a member made for itself may end by
/// `no_action`: nobody waits on it.
#[test]
fn a_members_own_schedule_fire_may_end_by_no_action() {
    const SETUP: &str = "SCHEDULE-SETUP";
    const FIRE: &str = "OWN-SCHEDULE-FIRE";
    let mut row = row("own-schedule", Console::Open);
    // The member's own model turn makes the schedule: one fire, soon, at
    // its own session, with a prompt that asks for the declaration.
    // TODO(cure head): confirm the tool's arguments for a `current_session`
    // target on this composition at the first run.
    let due = (chrono::Utc::now() + chrono::Duration::seconds(3)).to_rfc3339();
    let arguments = json!({
        "trigger": { "type": "once", "due_at_utc": due },
        "target": {
            "target_kind": "session",
            "type": "current_session",
            "action": { "type": "prompt", "prompt": format!("{FIRE} {CALL_TOOL}{DECLARE}") }
        }
    });
    row.operator_send(&format!(
        "{SETUP} {CALL_TOOL}meerkat_schedule_create {arguments}"
    ));
    let log = Arc::clone(&row.log);
    let scheduled = row.gateway.eventually(SETTLE_TIMEOUT, || {
        !requests_where(&log, |request| {
            carries(request, SETUP) && last_message(request).0 == "tool"
        })
        .is_empty()
    });
    let created = requests_where(&row.log, |request| {
        carries(request, SETUP) && last_message(request).0 == "tool"
    })
    .first()
    .map(|request| last_message(request).1)
    .unwrap_or_default();
    eprintln!("ROW the schedule tool's answer: {created}");
    assert!(
        scheduled && !created.contains("error"),
        "the member makes its schedule: {created}\n{}",
        row.gateway.stderr_tail()
    );
    // The fire's own message: the setup message holds its text inside the
    // tool's arguments, so the fire is the user message without the setup's
    // marker.
    let log = Arc::clone(&row.log);
    let fired = row.gateway.eventually(SETTLE_TIMEOUT, || {
        !requests_where(&log, |request| {
            trailing_user_texts(request)
                .iter()
                .any(|text| text.contains(FIRE) && !text.contains(SETUP))
        })
        .is_empty()
    });
    assert!(
        fired,
        "the schedule fires at the member: the model's requests ended on {:?}\n{}",
        requests_where(&row.log, |_| true)
            .iter()
            .map(last_message)
            .collect::<Vec<_>>(),
        row.gateway.stderr_tail()
    );
    row.declaration_was_recorded(FIRE, "a member's own schedule fire");
    row.gateway.shutdown_and_reap();
}

/// (d2) The fire of a schedule a person made in the Console may end by
/// `no_action`. The fire is sent through the Console's own send path as
/// that person, and carries the person as the turn's requester; it is a
/// scheduled send all the same, and nobody waits on it.
#[test]
fn a_console_schedules_fire_may_end_by_no_action() {
    const FIRE: &str = "CONSOLE-SCHEDULE-FIRE";
    let mut row = row("console-schedule", Console::SignIn);
    let due = (chrono::Utc::now() + chrono::Duration::seconds(3)).to_rfc3339();
    let created = row.gateway.console_rpc(
        row.bearer.as_deref(),
        "meta/schedule/create",
        json!({
            "identity": MEMBER,
            "content": format!("{FIRE} {CALL_TOOL}{DECLARE}"),
            "trigger": { "type": "once", "due_at_utc": due }
        }),
    );
    eprintln!("ROW meta/schedule/create: {created}");
    assert!(
        answered(&created),
        "the Console takes the schedule: {created}\n{}",
        row.gateway.stderr_tail()
    );
    row.declaration_was_recorded(FIRE, "a Console schedule's fire");
    row.gateway.shutdown_and_reap();
}

/// (e) An operator's unkeyed `meta/send` may end by `no_action`. The stdio
/// host's send names no person and takes the member's work door, so the
/// runtime cannot tell it from a wake: the stated limit, pinned here so a
/// change of it is seen.
#[test]
fn an_operators_unkeyed_send_may_end_by_no_action() {
    const MARKER: &str = "OPERATOR-SEND";
    let mut row = row("operator-send", Console::Open);
    row.operator_send(&format!("{MARKER} {CALL_TOOL}{DECLARE}"));
    row.declaration_was_recorded(MARKER, "an operator's unkeyed send");
    row.gateway.shutdown_and_reap();
}
