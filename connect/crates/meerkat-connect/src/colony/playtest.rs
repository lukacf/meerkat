//! A private playtest consumes one delivered workflow artifact. The runner gets
//! the reviewed bytes, never a path to reopen. Its report conveys no authority.
use super::{ContentDigest, Result, operator, release, release_run, reload, stdio};
use meerkat_connect::portable::publication::PublicationRequest;
use meerkat_mobkit::UnifiedRuntime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) mod replay;

struct Build {
    html: String,
    content: ContentDigest,
    path: PathBuf,
    request: PublicationRequest,
    workflow: Value,
    evidence: release_run::Evidence,
}

#[derive(Clone)]
pub(super) struct Test(Arc<Build>);

pub(super) struct Trial {
    build: Arc<Build>,
    review_sha256: ContentDigest,
    steps: Vec<Step>,
}

#[derive(Serialize)]
struct Document<'a> {
    html: &'a str,
    review_sha256: &'a ContentDigest,
    content_sha256: &'a ContentDigest,
    steps: &'a [Step],
}

// Read the completed workflow and derive the only local path for this
// proposal. Neither the terminal nor a member can provide a file name.
async fn proposal(
    runtime: &UnifiedRuntime,
    inputs: &reload::Inputs<'_>,
    review: &operator::Review,
    candidate: release::Candidate,
) -> Result<Build> {
    if !runtime.speaks_for_composition() || !inputs.files_unchanged() {
        return Err("team or reviewed inputs changed".into());
    }
    let release::Selection::Run { id, step } = candidate.selection else {
        return Err("expected a workflow build".into());
    };
    let request = review
        .publications
        .get(candidate.index)
        .ok_or("unknown publication request")?;
    let (html, workflow, evidence) =
        Box::pin(release_run::read(runtime, review, request, id, step)).await?;
    let content = ContentDigest::of_bytes(html.as_bytes());
    let path = release::target(inputs, request, &content)?;
    Ok(Build {
        html,
        content,
        path,
        request: request.clone(),
        workflow,
        evidence,
    })
}

pub(super) async fn prepare(
    runtime: &UnifiedRuntime,
    inputs: &reload::Inputs<'_>,
    review: &operator::Review,
    candidate: release::Candidate,
) -> Result<Test> {
    let build = Box::pin(proposal(runtime, inputs, review, candidate)).await?;
    verify(&build.path, build.html.as_bytes())?;
    Ok(Test(Arc::new(build)))
}

impl Test {
    /// A fresh check of the completed run and exact private file precedes
    /// both the browser review and the one-time run decision.
    pub(super) async fn revision_source(
        &self,
        runtime: &UnifiedRuntime,
        inputs: &reload::Inputs<'_>,
        flow: &str,
        digest: &ContentDigest,
    ) -> Option<(&str, &ContentDigest)> {
        let build = &self.0;
        (build.workflow["flow_id"] == flow
            && &build.content == digest
            && build.current(runtime, inputs).await)
            .then_some((build.html.as_str(), build.evidence.record_digest()))
    }
}

pub(super) async fn delivery(
    runtime: &UnifiedRuntime,
    inputs: &reload::Inputs<'_>,
    review: &operator::Review,
    candidate: release::Candidate,
) -> Result<String> {
    let build = Box::pin(proposal(runtime, inputs, review, candidate)).await?;
    let state = match observe(&build.path, build.html.as_bytes()) {
        Ok(Presence::Exact) => "exact match",
        Ok(Presence::Absent) => "absent",
        Err(_) => "unverified. Inspect the private destination before retrying.",
    };
    if !build.evidence.current(runtime).await || !inputs.files_unchanged() {
        return Err("workflow or reviewed inputs changed".into());
    }
    Ok(format!("Local build {}   {state}", build.content))
}

#[derive(Debug, PartialEq)]
enum Presence {
    Absent,
    Exact,
}

fn verify(path: &Path, html: &[u8]) -> io::Result<()> {
    match observe(path, html)? {
        Presence::Exact => Ok(()),
        Presence::Absent => Err(io::ErrorKind::NotFound.into()),
    }
}

// As in release::deliver, the operator owns the canonical state tree.
#[cfg(unix)]
fn observe(path: &Path, html: &[u8]) -> io::Result<Presence> {
    use std::{
        fs::OpenOptions,
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let invalid = || io::Error::other("expected the exact private release");
    let scope = path.parent().ok_or_else(invalid)?;
    let releases = scope.parent().ok_or_else(invalid)?;
    let owner = releases
        .parent()
        .ok_or_else(invalid)?
        .symlink_metadata()?
        .uid();
    for dir in [releases, scope] {
        let meta = match dir.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Presence::Absent),
            result => result?,
        };
        if !meta.is_dir() || meta.uid() != owner || meta.mode() & 0o077 != 0 {
            return Err(invalid());
        }
    }
    // Only a missing directory entry proves absence. Once seen, a
    // disappearing file is an inconclusive observation.
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Presence::Absent),
        result => result?,
    };
    if !meta.is_file() || path.canonicalize()? != path || html.len() > 128 * 1024 {
        return Err(invalid());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let opened = file.metadata()?;
    if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino())
        || !opened.is_file()
        || opened.nlink() != 1
        || opened.uid() != owner
        || opened.mode() & 0o077 != 0
        || opened.len() != html.len() as u64
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(html.len() as u64 + 1).read_to_end(&mut bytes)?;
    if bytes != html {
        return Err(invalid());
    }
    Ok(Presence::Exact)
}

#[cfg(windows)]
fn observe(path: &Path, html: &[u8]) -> io::Result<Presence> {
    let invalid = || io::Error::other("expected the exact private release");
    let scope = path.parent().ok_or_else(invalid)?;
    let releases = scope.parent().ok_or_else(invalid)?;
    let mut pins = Vec::new();
    for entry in [releases, scope, path] {
        // Only an absent directory entry counts as absent. ACL failures,
        // redirects and changes between inspection and open are inconclusive.
        match entry.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Presence::Absent),
            result => result?,
        };
        if entry != path {
            pins.push(forge_windows::storage::private_directory(entry)?);
        }
    }
    let bytes = crate::report::private_bytes(path, 128 * 1024).ok_or_else(invalid)?;
    if bytes != html {
        return Err(invalid());
    }
    Ok(Presence::Exact)
}

#[cfg(not(any(unix, windows)))]
fn observe(_: &Path, _: &[u8]) -> io::Result<Presence> {
    Err(io::ErrorKind::Unsupported.into())
}

// Deserialize directly from text. Materializing a generic JSON object first
// would silently discard duplicate action keys.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Tap(String),
    Expect(String),
}

fn plan(raw: &str) -> Option<Vec<Step>> {
    if raw.len() > 16 * 1024 || raw.contains(['\n', '\r']) {
        return None;
    }
    let steps: Vec<Step> = serde_json::from_str(raw).ok()?;
    if !(2..=12).contains(&steps.len())
        || !matches!(steps.first(), Some(Step::Tap(_)))
        || !matches!(steps.last(), Some(Step::Expect(_)))
    {
        return None;
    }
    for step in &steps {
        let (Step::Tap(label) | Step::Expect(label)) = step;
        if label.trim().is_empty()
            || label.chars().count() > 100
            || !label
                .chars()
                .all(|c| matches!(c, '\\' | '\'' | '"') || c.escape_debug().count() == 1)
        {
            return None;
        }
    }
    Some(steps)
}

fn suggestion(workflow: &Value) -> Option<Vec<Step>> {
    let [review] = workflow["responses"].as_array()?.as_slice() else {
        return None;
    };
    let mut lines = review["output"].as_str()?.lines();
    let raw = lines.next_back()?.strip_prefix("Playtest ")?;
    if !raw.starts_with('[')
        || !raw.ends_with(']')
        || lines.any(|line| line.starts_with("Playtest "))
    {
        return None;
    }
    plan(raw)
}

/// The local studio requires an affirmative source review with a reproducible
/// plan. The plan is evidence for the operator, never a browser execution.
#[cfg(any(unix, windows))]
pub(super) fn approved_review(workflow: &Value) -> bool {
    let Some(output) = workflow["responses"][0]["output"].as_str() else {
        return false;
    };
    let mut lines = output.lines();
    lines.next() == Some("APPROVE")
        && lines.next().is_some()
        && lines.next().is_none()
        && suggestion(workflow).is_some()
}

fn choose(input: &mut impl BufRead, suggested: Option<Vec<Step>>) -> io::Result<Option<Vec<Step>>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected one complete playtest plan",
        )
    };
    let Some(line) = stdio::read_line(input)? else {
        return Ok(None);
    };
    let answer = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .ok_or_else(invalid)?;
    let steps = match answer {
        "" => return Ok(None),
        "suggested" => suggested,
        raw => raw.strip_prefix("plan ").and_then(plan),
    };
    steps.map(Some).ok_or_else(invalid)
}

impl Test {
    pub(super) fn confirm(
        &self,
        input: &mut impl BufRead,
        runner: &Path,
    ) -> io::Result<Option<Trial>> {
        let build = &self.0;
        let runner = runner.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let path = build.path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        println!(
            "Playtesting runs code in a browser. Use only trusted HTML and a trusted runner in a disposable environment."
        );
        println!(
            "Runner {runner:?}\nPrivate release {path:?}\nProducer {:?}",
            build.evidence.member()
        );
        println!(
            "Workflow and responses (quoted)   {:?}",
            build.workflow.to_string()
        );
        println!(
            "The private file matches the workflow bytes. Other runs may have produced the same file."
        );
        println!("Complete HTML (quoted)   {:?}", build.html);
        let suggested = suggestion(&build.workflow);
        if let Some(steps) = &suggested {
            println!("Suggested plan   {}", serde_json::to_string(steps)?);
        } else {
            println!("No single valid suggestion. Enter your own plan or cancel.");
        }
        println!(
            r#"Use 2–12 actions on one line, e.g. plan [{{"tap":"Start"}},{{"expect":"Ready"}}]"#
        );
        print!(
            "Type suggested, enter plan followed by the JSON array, or press Enter to cancel > "
        );
        io::stdout().flush()?;
        let Some(steps) = choose(input, suggested)? else {
            return Ok(None);
        };
        let review = json!({
            "review_id":uuid::Uuid::new_v4().to_string(),
            "operation":"playtest",
            "request":build.request,
            "workflow":build.workflow,
            "local_file":path,
            "content_sha256":build.content,
            "runner":runner,
            "steps":steps
        });
        let rendered = serde_json::to_string(&review)?;
        let review_sha256 = ContentDigest::of_bytes(rendered.as_bytes());
        let expected = format!("playtest {review_sha256}");
        println!("Review (quoted)   {rendered:?}");
        println!("Selected plan   {}", serde_json::to_string(&steps)?);
        print!("Type {expected} to run, or press Enter to cancel > ");
        Ok(operator::confirmed(input, &expected)?.then(|| Trial {
            build: self.0.clone(),
            review_sha256,
            steps,
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    review_sha256: ContentDigest,
    content_sha256: ContentDigest,
    completed: usize,
    result: String,
    reason: String,
}

fn report(
    output: &[u8],
    content: &ContentDigest,
    review: &ContentDigest,
    count: usize,
) -> Option<Report> {
    if output.len() > 4096 || !output.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let checked: Report = serde_json::from_slice(output).ok()?;
    if &checked.content_sha256 != content || &checked.review_sha256 != review {
        return None;
    }
    match (checked.result.as_str(), checked.reason.as_str()) {
        ("passed", "completed") if checked.completed == count => Some(checked),
        (
            "failed",
            "tap_unavailable"
            | "expectation_missing"
            | "page_error"
            | "external_request"
            | "unchanged",
        ) if checked.completed < count => Some(checked),
        _ => None,
    }
}

impl Build {
    async fn current(&self, runtime: &UnifiedRuntime, inputs: &reload::Inputs<'_>) -> bool {
        let build = self;
        build.evidence.current(runtime).await
            && release::target(inputs, &build.request, &build.content).is_ok_and(|path| {
                path == build.path && verify(&path, build.html.as_bytes()).is_ok()
            })
    }
}
impl Trial {
    pub(super) async fn current(
        &self,
        runtime: &UnifiedRuntime,
        inputs: &reload::Inputs<'_>,
    ) -> bool {
        self.build.current(runtime, inputs).await
    }

    pub(super) fn input(&self) -> Vec<u8> {
        serde_json::to_vec(&Document {
            html: &self.build.html,
            review_sha256: &self.review_sha256,
            content_sha256: &self.build.content,
            steps: &self.steps,
        })
        .expect("document contains only strings and actions")
    }

    pub(super) fn feedback(&self, output: &[u8]) -> Option<(String, Value)> {
        let checked = report(
            output,
            &self.build.content,
            &self.review_sha256,
            self.steps.len(),
        )?;
        let workflow = &self.build.workflow;
        Some((
            workflow["flow_id"].as_str()?.to_owned(),
            json!({
                "playtest":{
                    "run_id":workflow["run_id"],
                    "step":workflow["step"],
                    "content_sha256":checked.content_sha256,
                    "steps":self.steps,
                    "completed":checked.completed,
                    "result":checked.result,
                    "reason":checked.reason,
                }
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"[{"tap":"A crate of craters"},{"expect":"Delivered!"}]"#;

    #[test]
    fn suggestion_requires_one_direct_response_and_one_exact_final_line() {
        let valid = format!("Playtest {PLAN}");
        let response = |text: &str| json!({"responses":[{"output":text}]});
        let steps = suggestion(&response(&format!("Try the first job.\n{valid}\n"))).unwrap();
        assert_eq!(serde_json::to_string(&steps).unwrap(), PLAN);
        for text in [
            format!("{valid}\nmore"),
            format!("{valid}\n{valid}"),
            format!(" {valid}"),
            format!("{valid} "),
            format!("Playtest  {PLAN}"),
            "Playtest []".to_owned(),
        ] {
            assert!(suggestion(&response(&text)).is_none());
        }
        assert!(suggestion(&json!({"responses":[{"output":"OK"},{"output":valid}]})).is_none());
    }

    #[test]
    fn a_plan_is_one_explicit_choice_with_bounded_printable_actions() {
        assert!(choose(&mut &b"\n"[..], plan(PLAN)).unwrap().is_none());
        assert!(
            choose(&mut &b"suggested\r\n"[..], plan(PLAN))
                .unwrap()
                .is_some()
        );
        let custom = format!("plan {PLAN}\n");
        assert!(choose(&mut custom.as_bytes(), None).unwrap().is_some());
        for invalid in ["suggested\n", PLAN, "[\n]\n"] {
            assert!(
                matches!(choose(&mut invalid.as_bytes(), None), Err(e) if e.kind() == io::ErrorKind::InvalidData)
            );
        }
        for bad in [
            r#"[{"tap":"go","tap":"exit"},{"expect":"ok"}]"#,
            r#"[{"tap":"go","expect":"ok"},{"expect":"ok"}]"#,
            r#"[{"expect":"go"},{"tap":"go"}]"#,
            r#"[{"tap":""},{"expect":"ok"}]"#,
            r#"[{"tap":"go"},{"expect":"\u001b"}]"#,
            r#"[{"tap":"go"},{"eval":"script"},{"expect":"ok"}]"#,
        ] {
            assert!(plan(bad).is_none(), "{bad}");
        }
        let many = |n: usize| format!(r#"[{}{{"expect":"ok"}}]"#, r#"{"tap":"go"},"#.repeat(n));
        assert!(plan(&many(11)).is_some());
        assert!(plan(&many(12)).is_none());
        assert!(plan(&PLAN.replace("Delivered!", &"x".repeat(101))).is_none());
    }

    #[test]
    fn only_a_closed_report_matching_the_document_and_step_count_is_accepted() {
        let digest = ContentDigest::of_bytes(b"build");
        let review = ContentDigest::of_bytes(b"this plan and invocation");
        let pass = json!({"review_sha256":review,"content_sha256":digest,"completed":2,"result":"passed","reason":"completed"});
        let fail = json!({"review_sha256":review,"content_sha256":digest,"completed":1,"result":"failed","reason":"expectation_missing"});
        let valid = |v: &Value| report(v.to_string().as_bytes(), &digest, &review, 2).is_some();
        assert!(valid(&pass));
        assert!(valid(&fail));
        for (base, key, bad) in [
            (
                &pass,
                "content_sha256",
                json!(ContentDigest::of_bytes(b"other")),
            ),
            (
                &pass,
                "review_sha256",
                json!(ContentDigest::of_bytes(b"prior plan")),
            ),
            (&pass, "completed", json!(1)),
            (&pass, "reason", json!("page_error")),
            (&pass, "approve", json!(true)),
            (&fail, "reason", json!("completed")),
            (&fail, "reason", json!("arbitrary runner text")),
            (&fail, "completed", json!(2)),
        ] {
            let mut changed = base.clone();
            changed[key] = bad;
            assert!(!valid(&changed));
        }
        let duplicate = pass.to_string().replacen('{', r#"{"completed":0,"#, 1);
        assert!(report(duplicate.as_bytes(), &digest, &review, 2).is_none());
        assert!(report(format!("{pass}\n{pass}").as_bytes(), &digest, &review, 2).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_delivery_distinguishes_absence_from_unverified_releases() -> Result<()> {
        use forge_windows::storage::create_private_dir;
        use std::fs;

        let root = tempfile::tempdir()?;
        let releases = root.path().canonicalize()?.join("releases");
        let scope = releases.join("game");
        let target = scope.join("draft.html");
        assert_eq!(observe(&target, b"build")?, Presence::Absent);
        create_private_dir(&releases)?;
        create_private_dir(&scope)?;
        assert_eq!(observe(&target, b"build")?, Presence::Absent);
        crate::draft::save_private(&target, b"build")?;
        assert_eq!(observe(&target, b"build")?, Presence::Exact);
        assert!(observe(&target, b"other").is_err());
        let alias = scope.join("alias");
        fs::hard_link(&target, &alias)?;
        assert!(observe(&target, b"build").is_err());
        fs::remove_file(alias)?;
        assert_eq!(observe(&target, b"build")?, Presence::Exact);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn delivery_must_remain_private_unmodified_and_unredirected() {
        use std::{
            fs,
            os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
        };
        let root = tempfile::tempdir().unwrap();
        let scope = root.path().canonicalize().unwrap().join("releases/game");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&scope)
            .unwrap();
        let target = scope.join("draft.html");
        assert_eq!(observe(&target, b"build").unwrap(), Presence::Absent);
        assert!(verify(&target, b"build").is_err());
        let check = || {
            let result = observe(&target, b"build");
            assert_ne!(result.as_ref().ok(), Some(&Presence::Absent));
            result.is_ok()
        };
        fs::write(&target, b"build").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(check());
        fs::write(&target, b"other").unwrap();
        assert!(!check());
        fs::write(&target, b"build").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!check());
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let moved = scope.join("moved");
        fs::rename(&target, &moved).unwrap();
        symlink(&moved, &target).unwrap();
        assert!(!check());
        fs::remove_file(&target).unwrap();
        fs::rename(&moved, &target).unwrap();
        assert!(check());
        let other = scope.with_file_name("other");
        fs::rename(&scope, &other).unwrap();
        symlink(&other, &scope).unwrap();
        assert!(!check());
    }
}
