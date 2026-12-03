//! The four operational variables that set a host's limits on its members'
//! shell processes, on the two gateway binaries.
//!
//! The observables are the real binaries'. A variable that is set to
//! something the host cannot take refuses the launch by name, before any
//! init request is served: it is never ignored and never replaced by the
//! default. A gateway that starts logs the limits its member sessions'
//! agent factory is given, one line in its default log: the values its
//! variables state, and for a variable that is not set the default the
//! released build had.
//!
//! The SDK gateway's monitor route (`monitors/start`) serves a session from
//! outside its tools, through a job manager the gateway builds itself. It
//! takes the same limits: the last row starts monitors through the real
//! binary's route and reads the refusal the limit of its launch gives.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

/// Hang detector, not a latency bound, sized like the sibling gateway
/// subprocess suites.
const BACKSTOP: Duration = Duration::from_mins(1);
/// The `meta/init` answer gets the wider bound those suites document.
const INIT_BACKSTOP: Duration = Duration::from_secs(90);

const VARIABLES: [&str; 4] = [
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES",
    "RKAT_SHELL_MAX_QUEUED_JOBS",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
];

const MOB_CONFIG: &str = r#"
[mob]
id = "gateway-shell-limits-test"

[profiles.default]
model = "gpt-5.5"
external_addressable = true

[profiles.default.tools]
comms = true
"#;

/// The same mob with a profile that may use the shell, which is what gives
/// the gateway its monitor route.
const SHELL_MOB_CONFIG: &str = r#"
[mob]
id = "gateway-shell-limits-test"

[profiles.default]
model = "gpt-5.5"
external_addressable = true

[profiles.default.tools]
comms = true
shell = true
"#;

/// A monitor's command that holds its place for the length of a row and
/// prints nothing, spelled so that every shell the route may resolve runs
/// the same program.
const HOLDS_A_PLACE: &str = "env sleep 20";

#[derive(Clone, Copy)]
enum Binary {
    /// The SDK stdin-RPC gateway.
    Rpc,
    /// The console/HTTP gateway.
    Meta,
}

impl Binary {
    fn label(self) -> &'static str {
        match self {
            Self::Rpc => "rpc_gateway",
            Self::Meta => "meta_gateway",
        }
    }
}

struct Gateway {
    binary: Binary,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_lines: mpsc::Receiver<String>,
    stderr_lines: Arc<Mutex<Vec<String>>>,
    _workspace: TempDir,
    _state: TempDir,
}

impl Gateway {
    /// Spawn the real binary with exactly `variables` of the four set and
    /// send it `meta/init`. The default log filter is measured: `RUST_LOG`
    /// is removed.
    fn launch(binary: Binary, variables: &[(&str, &str)]) -> Self {
        Self::launch_mob(binary, variables, MOB_CONFIG)
    }

    /// [`Self::launch`], with the SDK gateway's mob given by `mob_config`.
    fn launch_mob(binary: Binary, variables: &[(&str, &str)], mob_config: &str) -> Self {
        Self::launch_with(binary, variables, mob_config, None)
    }

    /// [`Self::launch_mob`], with the launch's `runtime_options` where the
    /// row gives any.
    fn launch_with(
        binary: Binary,
        variables: &[(&str, &str)],
        mob_config: &str,
        runtime_options: Option<Value>,
    ) -> Self {
        let workspace = tempfile::tempdir().expect("workspace tempdir");
        let state = tempfile::tempdir().expect("state tempdir");
        let (bin, args, mut params): (&str, &[&str], Value) = match binary {
            Binary::Rpc => (
                env!("CARGO_BIN_EXE_rpc_gateway"),
                &["--persistent"],
                json!({
                    "persistent_state": state.path(),
                    "mob_config": mob_config,
                }),
            ),
            Binary::Meta => (
                env!("CARGO_BIN_EXE_meta_gateway"),
                &[],
                json!({
                    "workspace_root": workspace.path(),
                    "store_path": state.path().join("store"),
                }),
            ),
        };
        if let Some(runtime_options) = runtime_options {
            params["runtime_options"] = runtime_options;
        }
        let mut command = Command::new(bin);
        command
            .args(args)
            .current_dir(workspace.path())
            .env_remove("RUST_LOG")
            // Created at bootstrap, never called: the fallback mob's agent
            // needs a secret present, so placeholders keep this CI-safe.
            .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
            .env("OPENAI_API_KEY", "sk-regression-test")
            // The default state home is shared across concurrent test
            // processes.
            .env("XDG_STATE_HOME", workspace.path().join("xdg-state"));
        for variable in VARIABLES {
            command.env_remove(variable);
        }
        for (variable, value) in variables {
            command.env(variable, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("[{}] spawn: {error}", binary.label()));

        let mut stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let stderr = child.stderr.take().expect("gateway stderr");
        let stderr_lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&stderr_lines);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                sink.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(line);
            }
        });
        let (tx, stdout_lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        // A gateway that refused its launch may already have closed the
        // pipe; that write failure is the expected shape there.
        let init = json!({
            "jsonrpc": "2.0",
            "id": "init",
            "method": "meta/init",
            "params": params,
        });
        let _ = writeln!(stdin, "{}", serde_json::to_string(&init).expect("json"));
        let _ = stdin.flush();
        Self {
            binary,
            child,
            stdin: Some(stdin),
            stdout_lines,
            stderr_lines,
            _workspace: workspace,
            _state: state,
        }
    }

    /// The gateway's answer to `meta/init`, or `None` if it gave none.
    fn init_answer(&mut self) -> Option<Value> {
        let start = Instant::now();
        while start.elapsed() < INIT_BACKSTOP {
            let remaining = INIT_BACKSTOP.saturating_sub(start.elapsed());
            let Ok(line) = self.stdout_lines.recv_timeout(remaining) else {
                return None;
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some("init")
            {
                return Some(message);
            }
        }
        None
    }

    /// Send one request and return the gateway's answer to it.
    fn request(&mut self, id: &str, method: &str, params: &Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let stdin = self.stdin.as_mut().expect("gateway stdin");
        writeln!(stdin, "{}", serde_json::to_string(&request).expect("json"))
            .and_then(|()| stdin.flush())
            .unwrap_or_else(|error| {
                panic!(
                    "[{}] write {method}: {error}\nstderr:\n{}",
                    self.binary.label(),
                    self.stderr_snapshot()
                )
            });
        let start = Instant::now();
        while start.elapsed() < BACKSTOP {
            let remaining = BACKSTOP.saturating_sub(start.elapsed());
            let Ok(line) = self.stdout_lines.recv_timeout(remaining) else {
                break;
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some(id)
            {
                return message;
            }
        }
        panic!(
            "[{}] no answer to {method} ({id}) within {BACKSTOP:?}\nstderr:\n{}",
            self.binary.label(),
            self.stderr_snapshot()
        );
    }

    /// Every remaining stdout line, once the gateway has exited.
    fn remaining_stdout(&self) -> Vec<String> {
        let mut lines = Vec::new();
        while let Ok(line) = self.stdout_lines.recv_timeout(Duration::from_millis(200)) {
            lines.push(line);
        }
        lines
    }

    fn exit_code(&mut self) -> Option<i32> {
        let start = Instant::now();
        while start.elapsed() < BACKSTOP {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                return status.code();
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "[{}] did not exit within {BACKSTOP:?}\nstderr:\n{}",
            self.binary.label(),
            self.stderr_snapshot()
        );
    }

    fn stderr_snapshot(&self) -> String {
        self.stderr_lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .join("\n")
    }

    /// Whether a stderr line holds `needle`, waiting up to the backstop for
    /// it: the pipe drains on a thread of its own.
    fn stderr_holds(&self, needle: &str) -> bool {
        let start = Instant::now();
        loop {
            if self.stderr_snapshot().contains(needle) {
                return true;
            }
            if start.elapsed() >= BACKSTOP {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The line a started gateway logs, for the four values.
fn limits_line(session: u32, queued: u32, mob: u32, realm: u32) -> String {
    format!(
        "shell limits in force for this host process: \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES={session} RKAT_SHELL_MAX_QUEUED_JOBS={queued} \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB={mob} \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM={realm}"
    )
}

const REFUSAL: &str = "RKAT_SHELL_MAX_QUEUED_JOBS is set to \"many\": that is not a whole number";

fn starts_with_the_limits_its_variables_state(binary: Binary) {
    let mut gateway = Gateway::launch(
        binary,
        &[
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "3"),
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB", "5"),
        ],
    );
    let init = gateway.init_answer().unwrap_or_else(|| {
        panic!(
            "[{}] no meta/init answer\nstderr:\n{}",
            binary.label(),
            gateway.stderr_snapshot()
        )
    });
    assert!(
        init.get("result").is_some(),
        "[{}] meta/init failed: {init}",
        binary.label()
    );
    assert!(
        gateway.stderr_holds(&limits_line(3, 100, 5, 0)),
        "[{}] the gateway is given what the two variables state and the defaults of the other \
         two, and says so in its default log\nstderr:\n{}",
        binary.label(),
        gateway.stderr_snapshot()
    );
}

fn without_the_variables_starts_with_the_released_defaults(binary: Binary) {
    let mut gateway = Gateway::launch(binary, &[]);
    let init = gateway.init_answer().unwrap_or_else(|| {
        panic!(
            "[{}] no meta/init answer\nstderr:\n{}",
            binary.label(),
            gateway.stderr_snapshot()
        )
    });
    assert!(
        init.get("result").is_some(),
        "[{}] meta/init failed: {init}",
        binary.label()
    );
    assert!(
        gateway.stderr_holds(&limits_line(10, 100, 0, 0)),
        "[{}] with no variable set: 10 operations of one session at once, as the released \
         build, the queue's bound of 100, no mob limit, no realm limit\nstderr:\n{}",
        binary.label(),
        gateway.stderr_snapshot()
    );
}

fn refuses_a_limit_variable_it_cannot_read(binary: Binary) {
    let mut gateway = Gateway::launch(binary, &[("RKAT_SHELL_MAX_QUEUED_JOBS", "many")]);
    // `meta_gateway` refuses before its runtime exists, as it refuses a
    // predecessor variable (2); `rpc_gateway` refuses as its launch (1).
    let (exit_code, on_stderr) = match binary {
        Binary::Rpc => (1, "RKAT_SHELL_MAX_QUEUED_JOBS is set to"),
        Binary::Meta => (2, REFUSAL),
    };
    assert_eq!(
        gateway.exit_code(),
        Some(exit_code),
        "[{}] stderr:\n{}",
        binary.label(),
        gateway.stderr_snapshot()
    );
    assert!(
        gateway.stderr_holds(on_stderr),
        "[{}] the refusal names the variable\nstderr:\n{}",
        binary.label(),
        gateway.stderr_snapshot()
    );
    let stdout = gateway.remaining_stdout();
    assert!(
        stdout.iter().any(|line| {
            serde_json::from_str::<Value>(line).is_ok_and(|message| {
                message["id"].is_null()
                    && message["error"]["code"] == json!(-32603)
                    && message["error"]["message"]
                        .as_str()
                        .is_some_and(|text| text.starts_with(REFUSAL))
            })
        }),
        "[{}] the launching process reads the refusal on the protocol channel, with what the \
         variable holds: {stdout:?}",
        binary.label()
    );
    assert!(
        stdout.iter().all(|line| !line.contains("\"result\"")),
        "[{}] a gateway with a limit it cannot read answers no init request: {stdout:?}",
        binary.label()
    );
    assert!(!gateway.stderr_snapshot().contains("shell limits in force"));
}

/// One gateway process at a time: the three launches of a binary run in
/// one test, since a full gateway boot beside five others times out under
/// load.
fn reads_its_shell_limit_variables_at_launch(binary: Binary) {
    refuses_a_limit_variable_it_cannot_read(binary);
    starts_with_the_limits_its_variables_state(binary);
    without_the_variables_starts_with_the_released_defaults(binary);
}

#[test]
fn rpc_gateway_reads_its_shell_limit_variables_at_launch() {
    reads_its_shell_limit_variables_at_launch(Binary::Rpc);
}

#[test]
fn meta_gateway_reads_its_shell_limit_variables_at_launch() {
    reads_its_shell_limit_variables_at_launch(Binary::Meta);
}

/// The params of a `monitors/start` for `session`.
fn monitor(session: &str, submission_key: &str) -> Value {
    json!({
        "session_id": session,
        "submission_key": submission_key,
        "command": HOLDS_A_PLACE,
        "timeout_secs": 20,
        "restart_class": "non_resumable",
        "delivery": { "kind": "record" },
    })
}

/// An SDK gateway launched with `variable` set to 1, serving a mob that may
/// use the shell, once it has answered `meta/init`. Its members' model is
/// the gateway's scripted one: the row makes members and gives none a turn.
fn gateway_with_a_limit_of_one(variable: &str) -> Gateway {
    let mut gateway = Gateway::launch_with(
        Binary::Rpc,
        &[(variable, "1")],
        SHELL_MOB_CONFIG,
        Some(json!({ "demo_llm": true })),
    );
    let init = gateway.init_answer().unwrap_or_else(|| {
        panic!(
            "[rpc_gateway] no meta/init answer\nstderr:\n{}",
            gateway.stderr_snapshot()
        )
    });
    assert!(
        init.get("result").is_some(),
        "[rpc_gateway] meta/init failed: {init}"
    );
    gateway
}

/// A member of the gateway's mob, made through the gateway's own route, and
/// the id of its session: a session the gateway's session service holds.
/// The monitor route keeps a monitor's results in its session's own store,
/// so it serves only such a session.
fn member_session(gateway: &mut Gateway, member: &str) -> String {
    let ensured = gateway.request(
        &format!("ensure-{member}"),
        "meta/ensure_member",
        &json!({ "role": "default", "agent_identity": member }),
    );
    assert!(
        ensured.get("result").is_some(),
        "[rpc_gateway] meta/ensure_member for {member}: {ensured}\nstderr:\n{}",
        gateway.stderr_snapshot()
    );
    let start = Instant::now();
    loop {
        let status = gateway.request(
            &format!("status-{member}"),
            "meta/member_status",
            &json!({ "member_id": member }),
        );
        if let Some(session) = status["result"]["current_session_id"].as_str() {
            return session.to_owned();
        }
        assert!(
            start.elapsed() < BACKSTOP,
            "[rpc_gateway] {member}'s status names no session within {BACKSTOP:?}: {status}\n\
             stderr:\n{}",
            gateway.stderr_snapshot()
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// What the gateway answered a `monitors/start` it refused, or a panic that
/// shows the monitor it started.
fn refusal(answer: &Value, expected: &str) -> String {
    let Some(message) = answer["error"]["message"].as_str() else {
        panic!("{expected}; the gateway answered: {answer}");
    };
    message.to_owned()
}

/// The gateway's monitor route takes the limits of the gateway's launch.
/// The route serves a session through a job manager the gateway builds for
/// it, with a count of its own, and the launch hands that route what the
/// host process read from its variables.
///
/// With one operation per session, a second monitor for one session is
/// refused by the session's limit, and a monitor for another session still
/// starts: the limit is each session's own. Without the hand-over the
/// second monitor starts. A monitor is judged by the session's limit only,
/// so the mob's and the realm's limit refuse none.
///
/// The sessions are two members' of the gateway's mob: the route serves a
/// session the gateway's session service holds, and refuses any other as
/// not found, which the row's last request pins.
#[test]
fn rpc_gateway_monitor_route_takes_the_limits_of_its_launch() {
    let mut gateway = gateway_with_a_limit_of_one("RKAT_SHELL_MAX_CONCURRENT_PROCESSES");
    let session = member_session(&mut gateway, "first-member");
    let first = gateway.request(
        "monitor-1",
        "monitors/start",
        &monitor(&session, "session-limit-1"),
    );
    assert!(
        first.get("result").is_some(),
        "the first monitor takes the session's one place: {first}\nstderr:\n{}",
        gateway.stderr_snapshot()
    );
    let second = gateway.request(
        "monitor-2",
        "monitors/start",
        &monitor(&session, "session-limit-2"),
    );
    let refused = refusal(
        &second,
        "the gateway was launched with one operation per session: its monitor route must \
         refuse a second monitor for the session",
    );
    assert!(
        refused.contains("shell process limit reached: 1 of 1 running in this session"),
        "the refusal is the session's limit of the launch: {refused}"
    );
    let other_session = member_session(&mut gateway, "second-member");
    let other = gateway.request(
        "monitor-3",
        "monitors/start",
        &monitor(&other_session, "session-limit-3"),
    );
    assert!(
        other.get("result").is_some(),
        "the limit is each session's own: another session's first monitor starts: {other}"
    );
    let never_created = meerkat_core::SessionId::new().to_string();
    let unknown = gateway.request(
        "monitor-4",
        "monitors/start",
        &monitor(&never_created, "session-limit-4"),
    );
    let refused = refusal(
        &unknown,
        "the route serves only a session the gateway's session service holds",
    );
    assert_eq!(
        refused,
        format!("session not found: {never_created}"),
        "a session the gateway does not hold is refused as not found"
    );
}
