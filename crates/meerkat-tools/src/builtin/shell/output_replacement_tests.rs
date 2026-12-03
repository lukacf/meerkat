//! Rows for what a detached job and a monitor keep out of their output.
//!
//! A configured environment value is replaced in a job's output, and the
//! replacement runs before the output is bounded: the rows place a value
//! where a bound cuts the output and read every place the output goes (the
//! status read, the job list, the end notice, the stored result, a
//! monitor's kept stderr).
//!
//! Every value here is artificial.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use meerkat_core::completion_feed::{CompletionEnrichment, CompletionEnrichmentProvider};
use meerkat_core::types::SecurityMode;
use serde_json::json;

use super::job_manager::MonitorStartOptions;
use super::{JobId, JobManager, ShellConfig, ShellJobStatusTool, ShellJobsListTool, ShellTool};
use crate::builtin::{BuiltinTool, ToolOutput};

/// The configured value of the rows: no three characters in a row of it
/// occur in a pad, an identifier or the omission marker.
const VALUE: &str = "Qz7Jx4Vw9Kp2Mb6Td8Rg1Y";

/// The name the rows configure the value under.
const VARIABLE: &str = "ROW_VAR";

/// The output cap of the rows: stdout shows twenty characters from each end
/// of a longer stream, stderr ten.
const CAP: usize = 40;

/// The first three characters in a row of `value` that `text` holds.
fn part_shown<'a>(value: &'a str, text: &str) -> Option<&'a str> {
    (0..=value.len().saturating_sub(3))
        .map(|start| &value[start..start + 3])
        .find(|part| text.contains(part))
}

/// The first six characters in a row of `value` that `bytes` hold: the
/// measure for a file that is not text.
fn long_part_in_bytes<'a>(value: &'a str, bytes: &[u8]) -> Option<&'a str> {
    (0..=value.len().saturating_sub(6))
        .map(|start| &value[start..start + 6])
        .find(|part| {
            bytes
                .windows(part.len())
                .any(|window| window == part.as_bytes())
        })
}

/// A trusted-host `sh` configuration for `project` with the rows' cap and
/// the rows' value configured under [`VARIABLE`].
fn config(project: &Path) -> ShellConfig {
    let mut config = ShellConfig {
        enabled: true,
        default_timeout_secs: 30,
        restrict_to_project: false,
        shell: "sh".to_string(),
        shell_path: Some(PathBuf::from("/bin/sh")),
        project_root: project.to_path_buf(),
        security_mode: SecurityMode::Unrestricted,
        max_output_chars: CAP,
        ..Default::default()
    };
    config
        .env_vars
        .insert(VARIABLE.to_owned(), VALUE.to_owned());
    config
}

/// A tool result as the agent's surface returns it: the typed value and the
/// text the model reads.
fn shown(output: ToolOutput) -> (serde_json::Value, String) {
    match output {
        ToolOutput::JsonRenderedAsText { value, text } => (value, text),
        other => {
            let value = other.into_json().expect("a job tool result is JSON");
            let text = value.to_string();
            (value, text)
        }
    }
}

#[derive(Debug)]
struct NoDelivery;

#[async_trait::async_trait]
impl super::ShellJobDeliveryProjector for NoDelivery {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The realm the rows' job store files jobs under.
const REALM: &str = "output-rows";

/// One stored artifact of a job: its media type and its decoded data.
struct Artifact {
    media_type: String,
    data: String,
}

/// A durable job runtime of its own for one session.
struct Jobs {
    root: tempfile::TempDir,
    work: PathBuf,
    session: meerkat_core::SessionId,
    runtime: super::DurableShellJobRuntime,
    store: Arc<dyn meerkat_jobs::DetachedJobStore>,
}

impl Jobs {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let work = work.canonicalize().unwrap();
        let session = meerkat_core::SessionId::new();
        let store: Arc<dyn meerkat_jobs::DetachedJobStore> = Arc::new(
            meerkat_jobs::SqliteDetachedJobStore::open(root.path().join("jobs.db")).unwrap(),
        );
        let blobs: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(root.path().join("blobs")));
        let runtime = super::DurableShellJobRuntime::new(
            REALM,
            session.clone(),
            store.clone(),
            blobs,
            Arc::new(NoDelivery),
        )
        .unwrap();
        Self {
            root,
            work,
            session,
            runtime,
            store,
        }
    }

    /// A job manager of the session over the rows' configuration.
    fn manager(&self) -> Arc<JobManager> {
        Arc::new(
            JobManager::new(config(&self.work))
                .bind_canonical_async_ops(
                    self.session.clone(),
                    Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(self.runtime.clone()),
        )
    }

    /// Every file under the runtime's root, with its bytes.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn read_into(directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    read_into(&path, files);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    files.push((path, bytes));
                }
            }
        }
        let mut files = Vec::new();
        read_into(self.root.path(), &mut files);
        files
    }

    /// Every artifact the blob store holds, decoded.
    fn artifacts(&self) -> Vec<Artifact> {
        let blobs = self.root.path().join("blobs");
        self.files()
            .into_iter()
            .filter(|(path, _)| path.starts_with(&blobs))
            .map(|(path, bytes)| {
                let stored: serde_json::Value = serde_json::from_slice(&bytes)
                    .unwrap_or_else(|error| panic!("{} is JSON: {error}", path.display()));
                let data = base64::engine::general_purpose::STANDARD
                    .decode(stored["data"].as_str().expect("an artifact has data"))
                    .expect("an artifact's data is base64");
                Artifact {
                    media_type: stored["media_type"]
                        .as_str()
                        .expect("an artifact has a media type")
                        .to_owned(),
                    data: String::from_utf8(data).expect("an artifact's data is text"),
                }
            })
            .collect()
    }

    /// The one stored result of the session's one job, as JSON.
    fn stored_result(&self) -> serde_json::Value {
        let artifacts = self.artifacts();
        let mut results = artifacts
            .iter()
            .filter(|artifact| artifact.media_type == "application/vnd.meerkat.shell-result+json");
        let result = results.next().expect("the job stored its result");
        assert!(results.next().is_none(), "one job stores one result");
        serde_json::from_str(&result.data).expect("a stored result is JSON")
    }

    /// Nothing stored for the session holds a part of the rows' value: no
    /// artifact, no row of the job store, no file under the runtime's root.
    #[track_caller]
    fn assert_nothing_stored_holds_a_part(&self, rows: &impl std::fmt::Debug) {
        for artifact in self.artifacts() {
            assert_eq!(
                part_shown(VALUE, &artifact.data),
                None,
                "the stored {} holds a part of the value: {}",
                artifact.media_type,
                artifact.data
            );
        }
        assert_eq!(
            part_shown(VALUE, &format!("{rows:?}")),
            None,
            "the job store's rows hold a part of the value"
        );
        for (path, bytes) in self.files() {
            assert_eq!(
                long_part_in_bytes(VALUE, &bytes),
                None,
                "{} holds a part of the value",
                path.display()
            );
        }
    }
}

/// Reads a job's status until the job has ended, and returns that read.
async fn ended(status: &ShellJobStatusTool, job_id: &str) -> (serde_json::Value, String) {
    tokio::time::timeout(std::time::Duration::from_mins(1), async {
        loop {
            let read = shown(status.call(json!({"job_id": job_id})).await.unwrap());
            let state = read.0["status"]["status"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if state != "running" && state != "queued" {
                break read;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the job ends")
}

/// A finished detached job whose command writes one line to each stream,
/// longer than the cap, with the configured value four characters from each
/// end: the shown head ends inside the first copy and the shown tail starts
/// inside the second. Returns the manager that ran it and its id.
async fn shortened_job(jobs: &Jobs) -> (Arc<JobManager>, String) {
    let manager = jobs.manager();
    let shell = ShellTool::with_job_manager(config(&jobs.work), manager.clone());
    let line = format!(
        "printf '%s%s%s%s%s' aaaa \"${VARIABLE}\" {} \"${VARIABLE}\" bbbb",
        "f".repeat(60)
    );
    let submitted = shell
        .call(json!({"command": format!("{line}; {line} >&2"), "background": true}))
        .await
        .expect("the job was submitted");
    let job_id = shown(submitted).0["job_id"].as_str().unwrap().to_owned();
    ended(&ShellJobStatusTool::new(manager.clone()), &job_id).await;
    (manager, job_id)
}

/// The two shown ends of a shortened stream: what stands before the omission
/// marker and what stands after it.
#[track_caller]
fn shown_ends(stream: &str) -> (&str, &str) {
    let (head, rest) = stream
        .split_once("\n[... ")
        .unwrap_or_else(|| panic!("the stream is shortened: {stream}"));
    let (_marker, tail) = rest
        .split_once(" ...]\n")
        .unwrap_or_else(|| panic!("the marker ends before the tail: {stream}"));
    (head, tail)
}

/// A shortened stdout and stderr of [`shortened_job`] hold the replacement
/// where the value stood at each cut, no part of the value, and no more
/// than the cap allows each end.
#[track_caller]
fn assert_streams_replaced_within_the_cap(what: &str, stdout: &str, stderr: &str) {
    for (stream, text, cap) in [("stdout", stdout, CAP), ("stderr", stderr, CAP / 2)] {
        assert_eq!(
            part_shown(VALUE, text),
            None,
            "{what}: the shortened {stream} shows a part of the value: {text}"
        );
        let (head, tail) = shown_ends(text);
        assert!(
            head.chars().count() <= cap / 2 && tail.chars().count() <= cap - cap / 2,
            "{what}: each shown end of {stream} is within its half of the cap {cap}: {text}"
        );
    }
    // The replacement is made before the cut, so each end is cut out of the
    // replaced text: on stdout the whole marker is shown, on stderr the cut
    // falls inside the marker.
    assert_eq!(
        shown_ends(stdout),
        ("aaaa[REDACTED]ffffff", "ffffff[REDACTED]bbbb"),
        "{what}: stdout"
    );
    assert_eq!(
        shown_ends(stderr),
        ("aaaa[REDAC", "ACTED]bbbb"),
        "{what}: stderr"
    );
}

/// A job's status read: a value the cap would cut is replaced on both
/// sides, on both streams, and the shown ends stay within the cap.
#[tokio::test]
async fn a_shortened_jobs_status_replaces_a_configured_value_at_both_cuts() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs).await;

    let (value, text) = shown(
        ShellJobStatusTool::new(manager)
            .call(json!({"job_id": job_id}))
            .await
            .unwrap(),
    );
    assert_streams_replaced_within_the_cap(
        "the status read",
        value["status"]["stdout"].as_str().expect("stdout is text"),
        value["status"]["stderr"].as_str().expect("stderr is text"),
    );
    assert_eq!(
        part_shown(VALUE, &format!("{value} {text}")),
        None,
        "the status read shows a part of the value"
    );
}

/// The job list names the job and holds none of its output.
#[tokio::test]
async fn a_shortened_jobs_list_entry_holds_no_part_of_a_configured_value() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs).await;

    let (value, text) = shown(
        ShellJobsListTool::new(manager)
            .call(json!({}))
            .await
            .unwrap(),
    );
    let read = format!("{value} {text}");
    assert!(read.contains(&job_id), "the list names the job: {read}");
    assert_eq!(
        part_shown(VALUE, &read),
        None,
        "the job list shows a part of the value: {read}"
    );
}

/// The notice a finished job gives its session holds the same shortened,
/// replaced streams.
#[tokio::test]
async fn a_shortened_jobs_end_notice_replaces_a_configured_value_at_both_cuts() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs).await;

    let operation = manager
        .canonical_operation_for_job(&JobId::from_string(job_id.as_str()))
        .expect("the job has its operation");
    let notice = tokio::time::timeout(std::time::Duration::from_mins(1), async {
        loop {
            match manager.enrich(&operation) {
                CompletionEnrichment::Found(data) => break data,
                CompletionEnrichment::Busy => tokio::task::yield_now().await,
                CompletionEnrichment::Missing => panic!("a finished job has its notice"),
            }
        }
    })
    .await
    .expect("the notice is read");
    assert_eq!(notice.job_id, job_id);

    let (stdout, stderr) = notice
        .detail
        .split_once("\n[stderr]\n")
        .unwrap_or_else(|| panic!("the notice holds both streams: {}", notice.detail));
    let (_status_line, stdout) = stdout
        .split_once('\n')
        .unwrap_or_else(|| panic!("the notice starts with the exit status: {stdout}"));
    assert_streams_replaced_within_the_cap("the end notice", stdout, stderr);
}

/// What is stored of a finished job: the stored result holds the same
/// shortened, replaced streams, nothing else is stored for the job, nothing
/// stored holds a part of the value, and the status another manager reads
/// back from the store is the same.
#[tokio::test]
async fn a_shortened_jobs_stored_result_replaces_a_configured_value_at_both_cuts() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs).await;
    drop(manager);

    let result = jobs.stored_result();
    assert_streams_replaced_within_the_cap(
        "the stored result",
        result["stdout"].as_str().expect("stdout is text"),
        result["stderr"].as_str().expect("stderr is text"),
    );

    let mut stored: Vec<String> = jobs
        .artifacts()
        .into_iter()
        .map(|artifact| artifact.media_type)
        .collect();
    stored.sort();
    assert_eq!(
        stored,
        [
            "application/vnd.meerkat.shell-result+json",
            "application/vnd.meerkat.shell-runner+json",
        ],
        "a job stores its runner specification and its result, and nothing else"
    );
    let rows = jobs
        .store
        .list_for_origin(REALM, &jobs.session, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    jobs.assert_nothing_stored_holds_a_part(&rows);

    let (value, _text) = shown(
        ShellJobStatusTool::new(jobs.manager())
            .call(json!({"job_id": job_id}))
            .await
            .unwrap(),
    );
    assert_streams_replaced_within_the_cap(
        "the status another manager reads from the store",
        value["status"]["stdout"].as_str().expect("stdout is text"),
        value["status"]["stderr"].as_str().expect("stderr is text"),
    );
}

/// The bytes a monitor keeps of its stderr in the monitor row.
const KEPT_STDERR_BYTES: usize = 64;

/// A monitor keeps the end of its stderr, up to a byte limit. Where the
/// kept part would start inside a configured value, the value's remainder
/// is replaced, the kept text is within the limit, and nothing stored holds
/// a part of the value.
#[tokio::test]
async fn a_monitors_kept_stderr_replaces_a_configured_value_cut_at_its_start() {
    let jobs = Jobs::new();
    let manager = jobs.manager();
    // One hundred pad bytes, the value, then twelve bytes fewer than a
    // monitor keeps: the last sixty-four bytes of the stream start twelve
    // bytes into the value.
    let pad_after = KEPT_STDERR_BYTES - (VALUE.len() - 12);
    let command = format!(
        "printf '%s%s%s' {} \"${VARIABLE}\" {} >&2; printf '%s\\n' '{{\"type\":\"complete\"}}'",
        "d".repeat(100),
        "e".repeat(pad_after)
    );
    let mut options = MonitorStartOptions::default();
    options.limits.max_retained_diagnostic_bytes = KEPT_STDERR_BYTES;
    let job_id = manager
        .spawn_monitor_for_call(&command, None, 30, "kept-stderr-row", options)
        .await
        .expect("the monitor started")
        .to_string();
    let (value, text) = ended(&ShellJobStatusTool::new(manager.clone()), &job_id).await;
    drop(manager);

    let result = jobs.stored_result();
    let kept = result["stderr"].as_str().expect("stderr is text");
    assert_eq!(
        part_shown(VALUE, kept),
        None,
        "the kept stderr shows a part of the value: {kept}"
    );
    assert_eq!(
        kept,
        format!("[REDACTED]{}", "e".repeat(pad_after)),
        "the kept stderr starts with the replacement and ends with the stream's end"
    );
    assert!(
        kept.len() <= KEPT_STDERR_BYTES,
        "the kept stderr is within the monitor's limit: {} bytes",
        kept.len()
    );
    assert_eq!(
        part_shown(VALUE, &format!("{value} {text}")),
        None,
        "the monitor's status shows a part of the value"
    );

    let rows = jobs
        .store
        .list_for_origin(REALM, &jobs.session, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    jobs.assert_nothing_stored_holds_a_part(&rows);
}
