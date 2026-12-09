//! Skill resources declared with `rkat config`, through the built binary.
//!
//! Each row runs the shipped `rkat` against a scripted OpenAI-compatible
//! server on a loopback socket, wired in by the realm's own config file as
//! a self-hosted route. `rkat config patch` declares `[skills.resources]`;
//! a run after it offers the model the two read-only skill resource tools
//! and serves what is declared under each named key. A declaration that is
//! wrong without a look at the file system is refused at the write, by its
//! configuration key, and nothing is written.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::panic
)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const DEADLINE: Duration = Duration::from_mins(3);
const REALM: &str = "skill-resources";
const MODEL: &str = "loopback-model";
/// The source id of the fixture's skills repository.
const SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
const GUIDE: &str = "# Guide\n\nthe skill's own reference\n";
const CONVENTIONS: &str = "# Conventions\n\nread by two skills\n";
const RESOURCE_TOOLS: [&str; 2] = ["skill_list_resources", "skill_read_resource"];

fn rkat_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("CARGO_BIN_EXE_rkat") {
        return path.into();
    }
    let mut path = std::env::current_exe().expect("current test executable");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push("rkat");
    path
}

fn sse_chunk(value: Value) -> String {
    format!("data: {value}\n\n")
}

/// The text of a chat message, whichever way its content is spelled.
fn message_text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// The scripted model: a last user message holding
/// `CALL <tool> <json arguments>` is answered with that tool call, every
/// other request with the text "done".
fn scripted_chat_body(request: &Value) -> String {
    let last = request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .cloned()
        .unwrap_or_default();
    let asked = (last["role"].as_str() == Some("user"))
        .then(|| message_text(&last))
        .and_then(|text| {
            let at = text.find("CALL ")?;
            let (name, arguments) = text[at + "CALL ".len()..].split_once(' ')?;
            let arguments = serde_json::Deserializer::from_str(arguments)
                .into_iter::<Value>()
                .next()?
                .ok()?;
            Some((name.to_string(), arguments))
        });
    let mut body = String::new();
    match asked {
        Some((name, arguments)) => {
            body.push_str(&sse_chunk(json!({
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": name, "arguments": arguments.to_string() }
                    }] },
                    "finish_reason": null
                }]
            })));
            body.push_str(&sse_chunk(
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
            ));
        }
        None => {
            body.push_str(&sse_chunk(json!({
                "choices": [{ "delta": { "content": "done" }, "finish_reason": null }]
            })));
            body.push_str(&sse_chunk(
                json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
            ));
        }
    }
    body.push_str(&sse_chunk(json!({
        "choices": [],
        "usage": { "prompt_tokens": 10, "completion_tokens": 2 }
    })));
    body.push_str("data: [DONE]\n\n");
    body
}

/// Read one whole HTTP request; returns its JSON body.
fn read_request(socket: &mut TcpStream) -> Option<Value> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        match socket.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    };
    let headers = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
    let content_length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + content_length {
        match socket.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    serde_json::from_slice(&buffer[header_end..header_end + content_length]).ok()
}

/// The loopback provider: its port and every request body it was sent.
struct Loopback {
    port: u16,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Loopback {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let port = listener.local_addr().expect("loopback address").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else {
                    return;
                };
                let _ = socket.set_read_timeout(Some(Duration::from_secs(30)));
                let Some(request) = read_request(&mut socket) else {
                    continue;
                };
                let body = scripted_chat_body(&request);
                recorded.lock().unwrap().push(request);
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes());
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
        });
        Self { port, requests }
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// The requests sent since `count` requests had been.
    fn requests_since(&self, count: usize) -> Vec<Value> {
        self.requests.lock().unwrap()[count..].to_vec()
    }
}

/// The names of the tools a request offers, sorted.
fn offered(request: &Value) -> Vec<String> {
    let mut names: Vec<String> = request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["function"]["name"].as_str())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The text of the tool result a request carries as its last message.
fn tool_result(request: &Value) -> String {
    let last = request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .expect("a request has messages");
    assert_eq!(last["role"], "tool", "the last message is a tool result");
    message_text(last)
}

struct Roots {
    _temp: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    state: PathBuf,
    user: PathBuf,
    /// The plugin directory: the skills `alpha` and `beta` in
    /// `<plugin>/skills/<skill>/`, each with one reference of its own, and
    /// one document beside them.
    plugin: PathBuf,
}

/// Fresh roots whose realm config routes the model to the loopback server,
/// and a plugin directory beside them.
fn roots(port: u16) -> Roots {
    let temp = tempfile::TempDir::new().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let project = home.join("project");
    let state = home.join("state");
    let user = home.join("user");
    let plugin = home.join("plugin");
    let realm = state.join(REALM);
    for dir in [&project, &state, &user, &project.join(".rkat"), &realm] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for skill in ["alpha", "beta"] {
        let dir = plugin.join("skills").join(skill);
        std::fs::create_dir_all(dir.join("references")).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {skill}\ndescription: {skill}\n---\nBody of {skill}.\n"),
        )
        .unwrap();
        std::fs::write(dir.join("references").join("guide.md"), GUIDE).unwrap();
    }
    std::fs::create_dir_all(plugin.join("docs")).unwrap();
    std::fs::write(plugin.join("docs").join("conventions.md"), CONVENTIONS).unwrap();
    std::fs::write(
        realm.join("config.toml"),
        format!(
            r#"[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loopback]
base_url = "http://127.0.0.1:{port}/v1"

[self_hosted.models."{MODEL}"]
server = "loopback"
remote_model = "{MODEL}"

[realm."{REALM}"]
default_binding = "loopback"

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
    .unwrap();
    Roots {
        _temp: temp,
        home,
        project,
        state,
        user,
        plugin,
    }
}

impl Roots {
    fn key(skill: &str) -> Value {
        json!({ "source_uuid": SOURCE, "skill_name": skill })
    }

    /// `alpha` named for its own resources, and the plugin's document
    /// declared for `alpha` and `beta`.
    fn resources(&self) -> Value {
        json!({
            "skills": [Self::key("alpha")],
            "shared_documents": [{
                "plugin_root": self.plugin,
                "document": "docs/conventions.md",
                "skills": [Self::key("alpha"), Self::key("beta")],
            }],
        })
    }

    /// A patch that configures the plugin's repository and declares
    /// `resources`.
    fn patch(&self, resources: Value) -> Value {
        json!({
            "skills": {
                "repositories": [{
                    "name": "team",
                    "source_uuid": SOURCE,
                    "type": "filesystem",
                    "path": self.plugin.join("skills"),
                }],
                "resources": resources,
            },
        })
    }
}

struct Finished {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

fn drain(mut stream: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    receiver
}

fn collect(receiver: mpsc::Receiver<Vec<u8>>) -> String {
    String::from_utf8_lossy(
        &receiver
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_default(),
    )
    .into_owned()
}

/// Run `rkat <root flags> <args>` in the loopback realm with no provider
/// key in its environment and stdin closed; panics at the deadline.
fn rkat(roots: &Roots, args: &[&str]) -> Finished {
    let mut command = Command::new(rkat_binary());
    for name in [
        "RKAT_ANTHROPIC_API_KEY",
        "ANTHROPIC_API_KEY",
        "RKAT_OPENAI_API_KEY",
        "OPENAI_API_KEY",
        "RKAT_GEMINI_API_KEY",
        "GEMINI_API_KEY",
        "XAI_API_KEY",
        "RKAT_TEST_CLIENT",
        "RUST_LOG",
        "RUST_BACKTRACE",
    ] {
        command.env_remove(name);
    }
    command
        .current_dir(&roots.project)
        .env("HOME", &roots.home)
        .env("XDG_CONFIG_HOME", roots.home.join("config"))
        .arg("--realm")
        .arg(REALM)
        .arg("--context-root")
        .arg(&roots.project)
        .arg("--state-root")
        .arg(&roots.state)
        .arg("--user-config-root")
        .arg(&roots.user)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn rkat");
    let stdout = drain(child.stdout.take().expect("piped stdout"));
    let stderr = drain(child.stderr.take().expect("piped stderr"));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll rkat") {
            break status;
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "rkat {args:?} did not finish within {DEADLINE:?}; stdout:\n{}\nstderr:\n{}",
                collect(stdout),
                collect(stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Finished {
        status: status.code(),
        stdout: collect(stdout),
        stderr: collect(stderr),
    }
}

fn assert_ok(finished: &Finished, what: &str) {
    assert_eq!(
        finished.status,
        Some(0),
        "{what} succeeds; stdout:\n{}\nstderr:\n{}",
        finished.stdout,
        finished.stderr
    );
}

/// `rkat run` with `prompt` and its default tool preset: the provider
/// requests of that run.
fn run(roots: &Roots, loopback: &Loopback, prompt: &str) -> Vec<Value> {
    run_with(roots, loopback, &[], prompt)
}

/// `rkat run` with `options` and `prompt`: the provider requests of that
/// run.
fn run_with(roots: &Roots, loopback: &Loopback, options: &[&str], prompt: &str) -> Vec<Value> {
    let before = loopback.request_count();
    let mut args = vec!["run", "-m", MODEL, "--provider", "self-hosted"];
    args.extend_from_slice(options);
    args.push(prompt);
    let finished = rkat(roots, &args);
    assert_ok(&finished, "rkat run");
    let requests = loopback.requests_since(before);
    assert_eq!(
        requests.len(),
        2,
        "one tool round trip, then the answer; stdout:\n{}\nstderr:\n{}",
        finished.stdout,
        finished.stderr
    );
    requests
}

/// The realm's own config as `rkat config get` prints it.
fn config(roots: &Roots) -> Value {
    let finished = rkat(roots, &["config", "get", "--format", "json"]);
    assert_ok(&finished, "rkat config get");
    serde_json::from_str(&finished.stdout).unwrap_or_else(|error| {
        panic!(
            "rkat config get prints the config as JSON ({error}):\n{}",
            finished.stdout
        )
    })
}

fn list_prompt(skill: &str) -> String {
    format!("CALL skill_list_resources {}", Roots::key(skill))
}

fn read_prompt(skill: &str, path: &str) -> String {
    format!(
        "CALL skill_read_resource {}",
        json!({ "source_uuid": SOURCE, "skill_name": skill, "path": path })
    )
}

/// `rkat config patch` declares skill resources, and a run after it offers
/// the model the two skill resource tools and serves what is declared
/// under each named key. A run before it offers neither. `rkat run` has the
/// builtin tools on in its default preset; a run with the preset `none`
/// has neither tool, declared or not.
#[test]
fn config_patch_declares_skill_resources_for_the_runs_after_it() {
    let loopback = Loopback::start();
    let roots = roots(loopback.port);

    let undeclared = offered(&run(&roots, &loopback, &list_prompt("alpha"))[0]);
    assert!(
        undeclared.iter().any(|tool| tool == "datetime"),
        "the default preset has the builtin tools: {undeclared:?}"
    );
    assert!(
        !undeclared
            .iter()
            .any(|tool| RESOURCE_TOOLS.contains(&tool.as_str())),
        "{undeclared:?}"
    );

    let patch = roots.patch(roots.resources()).to_string();
    assert_ok(
        &rkat(&roots, &["config", "patch", "--json", &patch]),
        "rkat config patch",
    );
    assert_eq!(
        config(&roots)["skills"]["resources"],
        roots.resources(),
        "the realm's config states the section as written"
    );

    let listed = run(&roots, &loopback, &list_prompt("alpha"));
    let mut expected = undeclared.clone();
    expected.extend(RESOURCE_TOOLS.map(String::from));
    expected.sort();
    assert_eq!(
        offered(&listed[0]),
        expected,
        "the declaration adds the two tools and nothing else"
    );
    let listing: Value = serde_json::from_str(&tool_result(&listed[1])).expect("a JSON listing");
    assert_eq!(
        listing["artifacts"]
            .as_array()
            .expect("artifacts")
            .iter()
            .map(|artifact| artifact["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["references/guide.md", "shared/docs/conventions.md"]
    );
    for (skill, path, content) in [
        ("alpha", "references/guide.md", GUIDE),
        ("alpha", "shared/docs/conventions.md", CONVENTIONS),
        ("beta", "shared/docs/conventions.md", CONVENTIONS),
    ] {
        let read = run(&roots, &loopback, &read_prompt(skill, path));
        let answer: Value = serde_json::from_str(&tool_result(&read[1]))
            .unwrap_or_else(|error| panic!("{skill} reads {path} ({error})"));
        assert_eq!(
            answer["artifact"]["content"], content,
            "{skill} reads {path}"
        );
    }
    // What the declaration does not name stays refused.
    let refused = run(
        &roots,
        &loopback,
        &read_prompt("beta", "references/guide.md"),
    );
    assert!(
        !tool_result(&refused[1]).contains("the skill's own reference"),
        "an undeclared resource is not read"
    );

    // A run without the builtin tools has neither tool, though the realm
    // declares.
    let bare = offered(
        &run_with(
            &roots,
            &loopback,
            &["--tools", "none"],
            &list_prompt("alpha"),
        )[0],
    );
    assert!(
        !bare.iter().any(|tool| tool == "datetime"),
        "the preset none has no builtin tools: {bare:?}"
    );
    assert!(
        !bare
            .iter()
            .any(|tool| RESOURCE_TOOLS.contains(&tool.as_str())),
        "{bare:?}"
    );
}

/// A declaration that is wrong without a look at the file system is
/// refused by `rkat config patch` and by `rkat config set`, which print
/// its configuration key and the reason; the realm's document keeps its
/// bytes and the configuration its generation.
#[test]
fn config_writes_refuse_a_wrong_skill_resource_declaration_by_its_key() {
    let loopback = Loopback::start();
    let roots = roots(loopback.port);
    let document = roots.state.join(REALM).join("config.toml");
    let before = std::fs::read_to_string(&document).unwrap();
    let envelope = |roots: &Roots| {
        let finished = rkat(
            roots,
            &["config", "get", "--format", "json", "--with-generation"],
        );
        assert_ok(&finished, "rkat config get --with-generation");
        serde_json::from_str::<Value>(&finished.stdout).expect("the config envelope as JSON")
    };
    let envelope_before = envelope(&roots);
    assert!(envelope_before["generation"].is_u64(), "{envelope_before}");
    let shared = |plugin_root: Value, document: &str, skills: &[&str]| {
        json!({
            "plugin_root": plugin_root,
            "document": document,
            "skills": skills.iter().map(|skill| Roots::key(skill)).collect::<Vec<_>>(),
        })
    };
    let root = json!(roots.plugin);
    let cases = [
        (
            "a plugin root that is not absolute",
            json!({
                "shared_documents": [
                    shared(root.clone(), "docs/conventions.md", &["alpha"]),
                    shared(json!("plugin"), "docs/glossary.md", &["alpha"]),
                ],
            }),
            "skills.resources.shared_documents[1]",
            "plugin_root_not_absolute",
        ),
        (
            "a document path that leaves the plugin root",
            json!({
                "shared_documents": [shared(root.clone(), "../conventions.md", &["alpha"])],
            }),
            "skills.resources.shared_documents[0]",
            "document_path_refused",
        ),
        (
            "a shared document that names no skill",
            json!({
                "shared_documents": [shared(root.clone(), "docs/conventions.md", &[])],
            }),
            "skills.resources.shared_documents[0]",
            "no_skill",
        ),
        (
            "one listed name for two files of a skill",
            json!({
                "shared_documents": [
                    shared(root.clone(), "docs/conventions.md", &["alpha"]),
                    shared(
                        json!(roots.plugin.join("skills")),
                        "docs/conventions.md",
                        &["alpha"],
                    ),
                ],
            }),
            "skills.resources.shared_documents[1]",
            "listing_name_taken",
        ),
    ];
    let stored = config(&roots);
    for (case, resources, key, reason) in cases {
        let patch = roots.patch(resources);
        let mut replaced = stored.clone();
        replaced["skills"] = patch["skills"].clone();
        for (what, args) in [
            (
                "config patch",
                vec!["config", "patch", "--json", &patch.to_string()]
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            ),
            (
                "config set",
                vec!["config", "set", "--json", &replaced.to_string()]
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            ),
        ] {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let finished = rkat(&roots, &args);
            assert_ne!(
                finished.status,
                Some(0),
                "{case} through {what} is refused; stdout:\n{}",
                finished.stdout
            );
            assert!(
                finished.stderr.contains(key) && finished.stderr.contains(reason),
                "{case} through {what} names the key and the reason; stderr:\n{}",
                finished.stderr
            );
            assert_eq!(
                std::fs::read_to_string(&document).unwrap(),
                before,
                "{case} through {what} writes nothing"
            );
        }
    }
    assert_eq!(
        envelope(&roots),
        envelope_before,
        "a refused write moves no generation"
    );
    assert_eq!(loopback.request_count(), 0, "no write asks the model");
}
