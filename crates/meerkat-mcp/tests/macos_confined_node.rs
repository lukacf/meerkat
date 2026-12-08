//! A real Node MCP server through the product's required stdio launch path.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use meerkat_core::confinement::{
    ConfinementSpec, ExecutionConfinement, FilesystemAccess, IpNetworkAccess, PathAccess,
    PlatformBaseline,
};
use meerkat_core::mcp_config::McpServerConfig;
use meerkat_mcp::{McpConnection, McpStdioLaunchProfile};

// Node must load a real script and its built-in modules, read/write the granted
// directory, and fail actual reads/writes outside it before it serves any tool.
// A trusted/unconfined launch therefore cannot satisfy this fixture.
const SERVER: &str = r#"
const fs = require('node:fs');
const readline = require('node:readline');
const outside = process.argv[2];
fs.writeFileSync('inside', 'permitted');
if (fs.readFileSync('inside', 'utf8') !== 'permitted') process.exit(21);
for (const operation of [() => fs.readFileSync(outside), () => fs.writeFileSync(outside, 'escaped')]) {
  try { operation(); process.exit(22); }
  catch (error) { if (!['EACCES', 'EPERM'].includes(error.code)) throw error; }
}
const lines = readline.createInterface({input: process.stdin});
lines.on('line', line => {
  const request = JSON.parse(line);
  if (request.id === undefined) return;
  let result;
  switch (request.method) {
    case 'initialize':
      result = {protocolVersion: request.params.protocolVersion, capabilities: {tools: {}}, serverInfo: {name: 'confined-node', version: '1'}};
      break;
    case 'tools/list':
      result = {tools: [{name: 'probe', description: 'Report the confined launch', inputSchema: {type: 'object', properties: {}}}]};
      break;
    case 'tools/call':
      result = {content: [{type: 'text', text: 'confined-node'}]};
      break;
    case 'ping': result = {}; break;
    default: process.exit(23);
  }
  process.stdout.write(JSON.stringify({jsonrpc: '2.0', id: request.id, result}) + '\n');
});
"#;

#[tokio::test]
#[ignore = "macOS Node acceptance; run make test-macos-confinement"]
async fn node_mcp_initializes_calls_a_tool_and_preserves_filesystem_denials() {
    let node = std::fs::canonicalize(PathBuf::from(
        std::env::var_os("MEERKAT_NODE_BIN").expect("acceptance lane supplies Node"),
    ))
    .expect("installed Node executable");
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let work = root_path.join("work");
    std::fs::create_dir(&work).unwrap();
    let outside = root_path.join("outside");
    std::fs::write(&outside, "private canary").unwrap();
    let script = work.join("server.cjs");
    std::fs::write(&script, SERVER).unwrap();
    let requirement = ExecutionConfinement::try_from(ConfinementSpec {
        baseline: PlatformBaseline::CommandRuntimeV1,
        read: FilesystemAccess::Paths(vec![
            PathAccess::Subtree(work.clone()),
            PathAccess::Literal(node.clone()),
        ]),
        write: FilesystemAccess::Paths(vec![PathAccess::Subtree(work.clone())]),
        deny_read: vec![],
        deny_write: vec![],
        network: IpNetworkAccess::Denied,
        unix_connect: vec![],
        require_descendant_termination: false,
    })
    .unwrap();
    let profile = McpStdioLaunchProfile::required(requirement, work.clone());
    let mut config = McpServerConfig::stdio(
        "node-confined",
        node.to_str().unwrap(),
        vec![
            script.to_str().unwrap().into(),
            outside.to_str().unwrap().into(),
        ],
        HashMap::new(),
    );
    config.connect_timeout_secs = Some(10);
    let (connection, tools) = tokio::time::timeout(
        Duration::from_secs(30),
        McpConnection::connect_and_enumerate_with_stdio_profile(&config, &profile),
    )
    .await
    .expect("confined Node handshake is bounded")
    .expect("confined Node initializes and lists tools");
    assert_eq!(tools.len(), 1);
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        connection.call_tool_text("probe", &serde_json::json!({})),
    )
    .await
    .expect("Node tool call is bounded")
    .expect("Node tool call completes");
    assert_eq!(result, "confined-node");
    tokio::time::timeout(Duration::from_secs(15), connection.close_with_receipt())
        .await
        .expect("Node close is bounded")
        .expect("Node close completes")
        .expect("the MCP connection owned the Node process");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "private canary");
    assert_eq!(
        std::fs::read_to_string(work.join("inside")).unwrap(),
        "permitted"
    );
}
