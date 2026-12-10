// The binary target is native-only; wasm-pack only builds the lib target.
// Gate the entire file behind cfg(not(wasm32)) so `cargo check --target wasm32-unknown-unknown`
// can compile the bin target as an empty stub.

#[cfg(not(target_arch = "wasm32"))]
mod app {
    use serde_json::{Value, json};
    use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader};

    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        let state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        eprintln!("rkat-mob-mcp starting (stdio json-rpc)");

        let stdin = io::stdin();
        let mut stdout = io::stdout();
        let mut reader = BufReader::new(stdin).lines();

        while let Some(line) = reader.next_line().await? {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }

            // A line that uses a reserved JSON key is refused before it is
            // parsed, so that every form of such a key is refused the same
            // way: a request is answered under its own id.
            if let Some(refused) = meerkat::surface::RefusedJsonRpcLine::of(line) {
                if let Some(answer) = refused.answer() {
                    stdout.write_all(format!("{answer}\n").as_bytes()).await?;
                    stdout.flush().await?;
                }
                continue;
            }

            let request: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(e) => {
                    let error = json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": {"code": -32700, "message": format!("Parse error: {e}")}
                    });
                    stdout.write_all(format!("{error}\n").as_bytes()).await?;
                    stdout.flush().await?;
                    continue;
                }
            };

            if request.get("id").is_none() {
                continue;
            }

            let response = handle_request(&state, &request).await;
            stdout.write_all(format!("{response}\n").as_bytes()).await?;
            stdout.flush().await?;
        }

        Ok(())
    }

    async fn handle_request(
        state: &std::sync::Arc<meerkat_mob_mcp::MobMcpState>,
        request: &Value,
    ) -> Value {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");

        match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {"name": "rkat-mob-mcp", "version": env!("CARGO_PKG_VERSION")}
                }
            }),
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": meerkat_mob_mcp::public_tools_list_without_workgraph() }
            }),
            "tools/call" => {
                let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match meerkat_mob_mcp::handle_public_tools_call(state, name, &arguments).await {
                    Ok(result) => match meerkat_mob_mcp::wrap_public_tool_payload(result) {
                        Ok(payload) => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": payload
                        }),
                        Err(message) => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {"code": -32603, "message": message}
                        }),
                    },
                    Err(err) => {
                        let mut e = json!({"code": err.code, "message": err.message});
                        if let Some(data) = err.data {
                            e["data"] = data;
                        }
                        json!({"jsonrpc": "2.0", "id": id, "error": e})
                    }
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("Method not found: {method}")}
            }),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    // SAFETY: the first statement of main: no other thread exists yet and
    // nothing has used SQLite, as the switch requires.
    #[allow(unsafe_code)]
    let _ = unsafe { meerkat_sqlite::disable_memory_statistics_at_process_start() };
    // One documented worker-stack budget and worker-count knob for every host
    // binary (`meerkat_runtime::host_stack`); the main future runs on a
    // budgeted thread too, not the platform main thread.
    match meerkat_runtime::host_stack::run_host("rkat-mob-mcp", || async {
        match app::run().await {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(err) => meerkat::surface::report_fatal_error("rkat-mob-mcp", err.as_ref()),
        }
    }) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("rkat-mob-mcp: {err}");
            std::process::ExitCode::from(2)
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    // Binary target is not used on wasm32; only the lib target is relevant.
}
