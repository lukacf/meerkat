//! Exercise the terminal host with a real Core OAuth callback and stdio MCPB.
//! Set CONNECT_AGENT_BIN to the absolute path of the built connect_agent example.
#![cfg(target_os = "linux")]

use meerkat::test_fixtures::mcp_oauth::{
    ECHO_REPLY, ISSUED_SECRET_CANARIES, McpOAuthFixture, SUBJECT,
};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the built connect_agent example via CONNECT_AGENT_BIN and Node 22.2+"]
async fn account_read_and_local_workbook_in_one_session() {
    let binary = std::env::var_os("CONNECT_AGENT_BIN").expect("absolute path of the built example");
    let binary = Path::new(&binary);
    assert!(binary.is_absolute() && binary.is_file());
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let python = std::env::var_os("CONNECT_FIXTURE_PYTHON").unwrap_or_else(|| "python3".into());
    let mut child = Command::new(python)
        .arg("-B")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/connect_agent/http_acceptance.py"),
        )
        .arg(binary)
        .arg(peer.mcp_url())
        .arg(SUBJECT)
        .arg(ECHO_REPLY)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    // Snapshot the fixture while the scripted provider is paused between calls.
    // This distinguishes an actual refused operation from a redacted response.
    let checkpoints = async {
        let mut snapshots = vec![];
        while let Some(label) = lines.next_line().await.unwrap() {
            snapshots.push((label, peer.request_paths()));
            stdin.write_all(b"next\n").await.unwrap();
        }
        snapshots
    };
    let (output, snapshots) = tokio::time::timeout(Duration::from_secs(180), async {
        tokio::join!(child.wait_with_output(), checkpoints)
    })
    .await
    .expect("interactive HTTP exercise timed out");
    let output = output.unwrap();
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    for marker in ISSUED_SECRET_CANARIES {
        assert!(!diagnostics.contains(marker));
    }
    assert!(output.status.success(), "{diagnostics}");
    assert_eq!(
        snapshots
            .iter()
            .map(|(label, _)| label.as_str())
            .collect::<Vec<_>>(),
        [
            "denied",
            "before-login",
            "before-selector",
            "wrong-selector",
            "approved-selector",
            "live-before-login",
            "live-before-connect",
            "live-before-read",
            "live-after-read",
            "live-complete",
        ]
    );
    assert!(snapshots[0].1.is_empty());
    assert!(snapshots[1].1.is_empty());
    assert_eq!(snapshots[2].1, snapshots[3].1);
    let mut expected = snapshots[3].1.clone();
    expected.push("/mcp".into());
    assert_eq!(expected, snapshots[4].1);
    assert_eq!(snapshots[5].1, snapshots[4].1);
    let mut after_read = snapshots[7].1.clone();
    after_read.push("/mcp".into());
    assert_eq!(after_read, snapshots[8].1);
    assert_eq!(snapshots[8].1, snapshots[9].1);
    let login = &snapshots[6].1[snapshots[5].1.len()..];
    assert!(login.iter().filter(|p| *p == "/mcp").count() <= 1);
    for path in ["/authorize", "/token", "/userinfo"] {
        assert_eq!(login.iter().filter(|item| *item == path).count(), 1);
        assert_eq!(after_read.iter().filter(|item| *item == path).count(), 2);
        assert_eq!(expected.iter().filter(|item| *item == path).count(), 1);
    }
}
