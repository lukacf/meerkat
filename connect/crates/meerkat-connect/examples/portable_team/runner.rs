//! Explicit local operator process. The host picks the executable at launch.
//! No team, model or workflow result may supply a program, flags or paths.
use super::{ContentDigest, Result, playtest, reload};
use meerkat_mobkit::UnifiedRuntime;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    str::FromStr,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

#[derive(Clone)]
pub(super) struct Runner {
    path: PathBuf,
    digest: ContentDigest,
}

fn digest(path: &Path) -> Result<ContentDigest> {
    // The executable and its dependencies remain under exclusive operator
    // control. Catch accidental edits between launch and confirmation.
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 1024 * 1024 {
        return Err("Expected a regular playtest script up to 1 MiB".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err("The playtest script is not executable".into());
        }
    }
    let mut bytes = Vec::new();
    Read::take(fs::File::open(path)?, meta.len() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err("Playtest script changed".into());
    }
    Ok(ContentDigest::of_bytes(&bytes))
}

impl FromStr for Runner {
    type Err = &'static str;
    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        let path = Path::new(value);
        let message = "Supply an absolute path to a trusted executable playtest script up to 1 MiB";
        if !cfg!(unix) || !path.is_absolute() {
            return Err(message);
        }
        let path = path.canonicalize().map_err(|_| message)?;
        Ok(Self {
            digest: digest(&path).map_err(|_| message)?,
            path,
        })
    }
}

impl Runner {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) async fn run(
        &self,
        runtime: &UnifiedRuntime,
        inputs: &reload::Inputs<'_>,
        trial: playtest::Trial,
    ) -> Result<(String, serde_json::Value)> {
        if !trial.current(runtime, inputs).await
            || !runtime.speaks_for_composition()
            || !inputs.files_unchanged()
            || !inputs.config.confinement.is_empty()
        {
            return Err("The reviewed deployment or build changed".into());
        }
        let output = self.invoke(trial.input()).await?;
        trial
            .feedback(&output)
            .ok_or_else(|| "Unconfirmed browser result".into())
    }

    async fn invoke(&self, data: Vec<u8>) -> Result<Vec<u8>> {
        if digest(&self.path)? != self.digest {
            return Err("Playtest script changed".into());
        }
        let dir = tempfile::tempdir()?;
        let mut cmd = Command::new(&self.path);
        cmd.env_clear()
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("TMPDIR", dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for name in ["PATH", "CHROME_EXECUTABLE", "PLAYWRIGHT_BROWSERS_PATH"] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        let mut child = cmd.spawn()?;
        let mut stdin = child.stdin.take().ok_or("Missing playtest input")?;
        let stdout = child.stdout.take().ok_or("Missing playtest output")?;
        let mut output = Vec::new();
        let status = tokio::time::timeout(Duration::from_secs(60), async {
            stdin.write_all(&data).await?;
            drop(stdin);
            stdout.take(4097).read_to_end(&mut output).await?;
            if output.len() > 4096 {
                return Err(std::io::Error::other("Oversized playtest report"));
            }
            child.wait().await
        })
        .await;
        match status {
            Ok(Ok(exit)) if exit.success() => Ok(output),
            _ => {
                let _ = child.kill().await;
                Err("Playtest did not produce a confirmed report".into())
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn only_the_original_trusted_script_can_receive_the_document() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test runner");
        fs::write(&file, b"#!/bin/sh\n/bin/cat\n").unwrap();
        assert!(Runner::from_str("test runner").is_err());
        assert!(Runner::from_str(file.to_str().unwrap()).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        let run = Runner::from_str(file.to_str().unwrap()).unwrap();
        assert_eq!(run.invoke(b"private".to_vec()).await.unwrap(), b"private");
        assert!(run.invoke(vec![b'x'; 4097]).await.is_err());
        fs::write(&file, b"#!/bin/sh\nexit 0\n").unwrap();
        assert!(run.invoke(vec![]).await.is_err());
    }
}
