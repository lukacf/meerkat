//! MCP Test Server for Meerkat testing
//!
//! Provides simple tools for testing MCP integration:
//! - echo: Returns input as output
//! - add: Adds two numbers
//! - slow: Sleeps for N seconds (for timeout testing)
//! - fail: Always returns an error
//! - env_digest: with `--env-digest NAME`, the FNV-1a digest of the server's
//!   own `NAME` environment value (`absent` without one), so a test can
//!   check what a launch received without the value crossing the protocol
//! - cwd_report: with `--cwd-report FILE`, the server's working directory,
//!   its process id and the contents of `FILE` read relative to that
//!   directory (`null` when it cannot be read), as one JSON text, so a test
//!   can check where a launch runs and which relative file it sees
//! - view: with `--ui-view`, a tool declaring the MCP Apps view
//!   [`UI_VIEW_URI`], which the server then lists and serves as its one
//!   resource (`resources/list`, `resources/read`), so a test can read a
//!   resource over a launched connection. Without the flag the server
//!   advertises tools only, as before.
//!
//! With `--tool-prefix PREFIX` every tool is listed and called as
//! `PREFIX<name>`, so two servers of one test serve distinct names. With
//! `--started-file FILE` the server appends one line to `FILE` when it
//! starts, so a test can count the processes a launch started.
//! With `--inherit-stdout-on-eof DIR` a copy of this fixture holds stdout
//! after the server exits. It signals `DIR/holding` and waits for `DIR/release`.

use schemars::JsonSchema;
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

/// The one MCP Apps view `--ui-view` declares and serves.
const UI_VIEW_URI: &str = "ui://fixture/view.html";

/// The MCP Apps view resource type.
const UI_VIEW_MIME_TYPE: &str = "text/html;profile=mcp-app";

fn schema_for<T: JsonSchema>() -> Value {
    let schema = schemars::schema_for!(T);
    let mut value = serde_json::to_value(&schema).unwrap_or(Value::Null);

    // Some generators omit empty `properties`/`required` for `{}`.
    // Our tool schema contract expects explicit presence of both keys.
    if let Value::Object(ref mut obj) = value
        && obj.get("type").and_then(Value::as_str) == Some("object")
    {
        obj.entry("properties".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        obj.entry("required".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
    }

    value
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct EchoArgs {
    /// Message to echo
    message: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct AddArgs {
    /// First number
    a: f64,
    /// Second number
    b: f64,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct SlowArgs {
    /// Seconds to sleep
    seconds: f64,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct EnvDigestArgs {}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct CwdReportArgs {}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct ViewArgs {}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct FailArgs {
    /// Error message
    message: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("--hold-stdout") {
        let dir = std::path::PathBuf::from(std::env::args_os().nth(2).ok_or("missing directory")?);
        // Only the exiting leader owns the write end of this private pipe.
        std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())?;
        let holding = dir.join("holding");
        let release = dir.join("release");
        std::fs::write(&holding, b"ready")?;
        let started = std::time::Instant::now();
        while dir.try_exists()? && !release.try_exists()? {
            if started.elapsed() >= Duration::from_secs(30) {
                return Err("stdout holder timed out".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_file(holding)?;
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--form-elicitation") {
        if let Some(path) = std::env::args().nth(2) {
            std::fs::write(path, b"started")?;
        }
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(mcp_test_server::serve_forms_stdio());
    }
    let env_digest = std::env::args()
        .skip_while(|arg| arg != "--env-digest")
        .nth(1);
    let cwd_report = std::env::args()
        .skip_while(|arg| arg != "--cwd-report")
        .nth(1);
    let tool_prefix = std::env::args()
        .skip_while(|arg| arg != "--tool-prefix")
        .nth(1)
        .unwrap_or_default();
    if let Some(started_file) = std::env::args()
        .skip_while(|arg| arg != "--started-file")
        .nth(1)
    {
        let mut started = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(started_file)?;
        writeln!(started, "started {}", std::process::id())?;
    }
    let ui_view = std::env::args().any(|arg| arg == "--ui-view");
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let reader = BufReader::new(stdin.lock());

    for line in reader.lines() {
        let line = line?;

        if line.is_empty() {
            continue;
        }

        let request: Value = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let error = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: {e}")
                    }
                });
                writeln!(stdout, "{error}")?;
                stdout.flush()?;
                continue;
            }
        };

        // Check if this is a notification (no id field)
        let is_notification = request.get("id").is_none();

        if is_notification {
            // Notifications don't get responses
            // Handle known notifications silently
            let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");
            match method {
                "notifications/initialized" | "notifications/cancelled" => {
                    // Client is ready or request cancelled, nothing to do
                }
                _ => {
                    // Unknown notification, ignore
                    tracing::debug!("Unknown notification: {method}");
                }
            }
            continue;
        }

        // This is a request, send a response
        let response = with_tool_prefix(&request, &tool_prefix, |request| {
            handle_request(
                request,
                env_digest.as_deref(),
                cwd_report.as_deref(),
                ui_view,
            )
        });
        writeln!(stdout, "{response}")?;
        stdout.flush()?;
    }

    if let Some(dir) = std::env::args_os()
        .skip_while(|arg| arg != "--inherit-stdout-on-eof")
        .nth(1)
    {
        use std::process::Stdio;
        #[allow(clippy::disallowed_methods)] // Test-only copy of this fixture.
        let mut holder = std::process::Command::new(std::env::current_exe()?);
        // Keep the writer alive through the Unix server group's escalation.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut holder, 0);
        #[allow(clippy::zombie_processes)] // This descendant must outlive its parent.
        let _child = holder
            .arg("--hold-stdout")
            .arg(dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .spawn()?;
        // Leave the private pipe open until the OS closes it on leader exit.
        std::process::exit(0);
    }

    Ok(())
}

/// Serve `request` with every tool named `prefix<name>`: a call's name loses
/// the prefix before `handle` reads it, and a listing's names gain it.
fn with_tool_prefix(request: &Value, prefix: &str, handle: impl Fn(&Value) -> Value) -> Value {
    if prefix.is_empty() {
        return handle(request);
    }
    let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let mut request = request.clone();
    if method == "tools/call"
        && let Some(name) = request
            .pointer("/params/name")
            .and_then(Value::as_str)
            .and_then(|name| name.strip_prefix(prefix))
            .map(str::to_owned)
        && let Some(params) = request.get_mut("params").and_then(Value::as_object_mut)
    {
        params.insert("name".to_string(), Value::String(name));
    }
    let mut response = handle(&request);
    if method == "tools/list"
        && let Some(tools) = response
            .pointer_mut("/result/tools")
            .and_then(Value::as_array_mut)
    {
        for tool in tools {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                let prefixed = format!("{prefix}{name}");
                tool["name"] = Value::String(prefixed);
            }
        }
    }
    response
}

/// FNV-1a (64-bit) of `value`, as 16 lowercase hex digits.
fn fnv1a(value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn handle_request(
    request: &Value,
    env_digest: Option<&str>,
    cwd_report: Option<&str>,
    ui_view: bool,
) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");

    match method {
        "initialize" => {
            let capabilities = if ui_view {
                json!({ "tools": {}, "resources": {} })
            } else {
                json!({ "tools": {} })
            };
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": capabilities,
                    "serverInfo": {
                        "name": "mcp-test-server",
                        "version": "0.1.0"
                    }
                }
            })
        }
        "ping" => {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            })
        }
        "tools/list" => {
            let mut listed = json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "echo",
                            "description": "Returns the input message as output",
                            "inputSchema": schema_for::<EchoArgs>()
                        },
                        {
                            "name": "add",
                            "description": "Adds two numbers",
                            "inputSchema": schema_for::<AddArgs>()
                        },
                        {
                            "name": "slow",
                            "description": "Sleeps for N seconds",
                            "inputSchema": schema_for::<SlowArgs>()
                        },
                        {
                            "name": "fail",
                            "description": "Always returns an error",
                            "inputSchema": schema_for::<FailArgs>()
                        }
                    ]
                }
            });
            if env_digest.is_some()
                && let Some(tools) = listed["result"]["tools"].as_array_mut()
            {
                tools.push(json!({
                    "name": "env_digest",
                    "description": "Digest of this server's configured environment value",
                    "inputSchema": schema_for::<EnvDigestArgs>()
                }));
            }
            if cwd_report.is_some()
                && let Some(tools) = listed["result"]["tools"].as_array_mut()
            {
                tools.push(json!({
                    "name": "cwd_report",
                    "description": "This server's working directory and the file it reads there",
                    "inputSchema": schema_for::<CwdReportArgs>()
                }));
            }
            if ui_view && let Some(tools) = listed["result"]["tools"].as_array_mut() {
                tools.push(json!({
                    "name": "view",
                    "description": "Opens this server's one MCP Apps view",
                    "inputSchema": schema_for::<ViewArgs>(),
                    "_meta": { "ui": { "resourceUri": UI_VIEW_URI } }
                }));
            }
            listed
        }
        "resources/list" if ui_view => {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "resources": [{
                        "uri": UI_VIEW_URI,
                        "name": "view",
                        "mimeType": UI_VIEW_MIME_TYPE
                    }]
                }
            })
        }
        "resources/read" if ui_view => {
            let uri = request
                .get("params")
                .and_then(|params| params.get("uri"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if uri == UI_VIEW_URI {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "contents": [{
                            "uri": UI_VIEW_URI,
                            "mimeType": UI_VIEW_MIME_TYPE,
                            "text": "<!doctype html><title>Fixture view</title><p>Fixture view</p>"
                        }]
                    }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": format!("Unknown resource: {uri}")
                    }
                })
            }
        }
        "tools/call" => {
            let params = request.get("params").cloned().unwrap_or(json!({}));
            let tool_name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));

            let result = match tool_name {
                "echo" => {
                    let message = arguments
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("");
                    json!({
                        "content": [{
                            "type": "text",
                            "text": message
                        }]
                    })
                }
                "add" => {
                    let a = arguments
                        .get("a")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0);
                    let b = arguments
                        .get("b")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0);
                    json!({
                        "content": [{
                            "type": "text",
                            "text": format!("{}", a + b)
                        }]
                    })
                }
                "slow" => {
                    let seconds = arguments
                        .get("seconds")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(1.0);
                    std::thread::sleep(Duration::from_secs_f64(seconds));
                    json!({
                        "content": [{
                            "type": "text",
                            "text": format!("Slept for {} seconds", seconds)
                        }]
                    })
                }
                "env_digest" if env_digest.is_some() => {
                    let digest = env_digest
                        .and_then(|name| std::env::var(name).ok())
                        .map_or_else(|| "absent".to_owned(), |value| fnv1a(&value));
                    json!({
                        "content": [{
                            "type": "text",
                            "text": digest
                        }]
                    })
                }
                "cwd_report" if cwd_report.is_some() => {
                    let cwd = std::env::current_dir()
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_default();
                    // Read relative to the working directory, as a server
                    // reading a relative configuration file does.
                    let file = cwd_report.and_then(|name| std::fs::read_to_string(name).ok());
                    json!({
                        "content": [{
                            "type": "text",
                            "text": json!({
                                "cwd": cwd,
                                "pid": std::process::id(),
                                "file": file,
                            })
                            .to_string()
                        }]
                    })
                }
                "view" if ui_view => {
                    json!({
                        "content": [{
                            "type": "text",
                            "text": "view opened"
                        }]
                    })
                }
                "fail" => {
                    let message = arguments
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("Tool failed");
                    json!({
                        "content": [{
                            "type": "text",
                            "text": message
                        }],
                        "isError": true
                    })
                }
                _ => {
                    return json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32601,
                            "message": format!("Unknown tool: {tool_name}")
                        }
                    });
                }
            };

            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result
            })
        }
        _ => {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            })
        }
    }
}
