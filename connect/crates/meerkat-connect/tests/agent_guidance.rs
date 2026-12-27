//! Standalone agent startup and local offers in a private terminal.
#![cfg(all(feature = "agent-cli", any(target_os = "linux", target_os = "macos")))]

use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    pty::openpty,
};
use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    os::unix::fs::PermissionsExt,
    process::ExitStatus,
    time::Duration,
};
use tokio::{process::Command, time::timeout};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

async fn session(model: &str, offer: bool) -> Result<(ExitStatus, String)> {
    let home = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let root = home.path().canonicalize()?;
    std::fs::write(root.join("model.toml"), "")?;
    let pty = openpty(None, None)?;
    let mut terminal = File::from(pty.master);
    fcntl(&terminal, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_meerkat-connect"));
    command
        .current_dir(&root)
        .env_clear()
        .env("HOME", &root)
        .env("TMPDIR", &root)
        .args(["agent", "--config", "model.toml", "--model", model])
        .stdin(pty.slave.try_clone()?)
        .stdout(pty.slave.try_clone()?)
        .stderr(pty.slave)
        .kill_on_drop(true);
    if offer {
        // Only terminal commands are sent. The placeholders allow local
        // setup without a model request or launching a Node process.
        command
            .env("RKAT_OPENAI_API_KEY", "inert-offline-placeholder")
            .env("HTTPS_PROXY", "http://127.0.0.1:0")
            .arg("--node")
            .arg(std::env::current_exe()?);
        writeln!(terminal, "/workbook\n{}", root.display())?;
    } else {
        writeln!(terminal, "/quit")?;
    }
    let mut child = command.spawn()?;
    drop(command);
    let mut output = Vec::new();
    let status = timeout(Duration::from_secs(30), async {
        let mut waiting = offer;
        loop {
            match terminal.read_to_end(&mut output) {
                Ok(_) => break,
                // Linux PTYs report EIO when the last slave closes.
                Err(error) if error.raw_os_error() == Some(nix::libc::EIO) => break,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
            // Never send a confirmation as a task if preparation failed.
            if waiting && output.ends_with(b"Type offer excel > ") {
                writeln!(terminal, "offer excel\n/list\n/review 1\n/quit")?;
                waiting = false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        child.wait().await
    })
    .await??;
    Ok((status, String::from_utf8(output)?))
}

#[tokio::test]
async fn startup_distinguishes_missing_model_unknown_model_and_missing_credentials() -> Result<()> {
    for (model, hint) in [
        ("", "non-empty model ID"),
        ("  ", "non-empty model ID"),
        ("private-model", "identify the model provider"),
        ("gpt-6.3-astra", "resolve provider credentials"),
    ] {
        let (status, output) = session(model, false).await?;
        assert!(!status.success());
        assert!(output.contains(hint), "{output}");
        assert!(!output.contains("private-model"));
    }
    Ok(())
}

#[tokio::test]
async fn plain_offer_explains_how_to_request_access_and_waits() -> Result<()> {
    let (status, output) = session("gpt-6.3-astra", true).await?;
    assert!(status.success(), "{output}");
    assert!(output.contains("ask the agent to request"), "{output}");
    assert!(output.contains("Check /list") && output.contains("/review N"));
    assert!(output.contains("Candidate 1   excel / save_workbook"));
    assert!(output.contains("No unique matching open request."));
    assert!(!output.contains("Agent reply"));
    Ok(())
}
