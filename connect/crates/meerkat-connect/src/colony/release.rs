//! Deliver exactly one approved HTML artifact to a private local directory.
//! Neither the member nor the team file chooses a path. No content is run.
use super::{ContentDigest, Result, operator, release_gate, release_run, reload};
use meerkat_connect::portable::publication::PublicationRequest;
use meerkat_mobkit::{
    UnifiedRuntime,
    identity_first::{AgentIdentity, DeliveryScope, TurnOutcome, TurnOutput, TurnTicket},
};
#[cfg(any(not(windows), test))]
use std::fs;
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

pub(super) struct Candidate {
    pub index: usize,
    pub selection: Selection,
}

pub(super) enum Selection {
    Turn(TurnTicket),
    Run {
        id: meerkat_mob::RunId,
        step: String,
    },
}

/// Only the latest tracked send in this terminal can supply a chat proposal.
/// Meta retains old tickets across respawns. Bind the send to the original
/// session before dispatch, then compare with Meta at hold and decision.
pub(super) struct Submission {
    scope: DeliveryScope,
    ticket: TurnTicket,
}

pub(super) async fn capture(
    runtime: &UnifiedRuntime,
    review: &operator::Review,
    line: &str,
    submitted: &mut Option<Submission>,
) -> Option<DeliveryScope> {
    let request: serde_json::Value = serde_json::from_str(line).ok()?;
    if request["method"] != "meta/send" || request["params"]["track_turn"] != true {
        return None;
    }
    *submitted = None;
    let member = request["params"]["identity"].as_str()?;
    if !review
        .publications
        .iter()
        .any(|r| r.member.as_str() == member)
    {
        return None;
    }
    let identity = AgentIdentity::parse(member).ok()?;
    runtime
        .identity_runtime()?
        .capture_delivery_scope(&identity)
        .await
        .ok()
}

impl Submission {
    pub(super) fn from_reply(scope: DeliveryScope, response: &str) -> Option<Self> {
        let reply: serde_json::Value = serde_json::from_str(response).ok()?;
        let ticket = TurnTicket::parse(reply["result"]["turn"]["ticket"].as_str()?).ok()?;
        Some(Self { scope, ticket })
    }
}

pub(super) struct Prompt {
    workflow: bool,
    review: String,
    body: String,
    challenge: ContentDigest,
}

pub(super) struct Held {
    gate: release_gate::Gate,
    target: PathBuf,
    body: String,
}

pub(super) async fn hold(
    runtime: &UnifiedRuntime,
    inputs: &reload::Inputs<'_>,
    review: &operator::Review,
    candidate: Candidate,
    submitted: Option<Submission>,
) -> Result<(Held, Prompt)> {
    let request = review
        .publications
        .get(candidate.index)
        .ok_or("unknown publication request")?;
    if !inputs.files_unchanged() {
        return Err("the reviewed files changed".into());
    }
    // Only a source selector crosses the operator boundary. Read the
    // complete, untruncated proposal from the running team.
    let member = AgentIdentity::parse(request.member.as_str())?;
    let (body, context, source) = match candidate.selection {
        Selection::Turn(ticket) => {
            let submitted = submitted.ok_or("missing tracked proposal")?;
            if ticket != submitted.ticket {
                return Err("unexpected proposal ticket".into());
            }
            let turn = runtime
                .identity_runtime()
                .ok_or("missing identity runtime")?
                .turn_outcome(&member, ticket);
            let TurnOutcome::Completed {
                output:
                    TurnOutput::Text {
                        text,
                        truncated: false,
                    },
            } = turn
            else {
                return Err("no complete text for the selected turn".into());
            };
            let body = request
                .proposed_html(member.as_str(), &text)
                .ok_or("no matching HTML build")?
                .to_owned();
            (
                body,
                ("turn", serde_json::Value::String(ticket.to_string())),
                release_gate::Source::Turn {
                    scope: submitted.scope,
                    ticket,
                },
            )
        }
        Selection::Run { id, step } => {
            let (body, context, receipt) =
                Box::pin(release_run::read(runtime, review, request, id, step)).await?;
            (
                body,
                ("workflow", context),
                release_gate::Source::Run(receipt),
            )
        }
    };
    let content = ContentDigest::of_bytes(body.as_bytes());
    let target = target(inputs, request, &content)?;
    let workflow = matches!(source, release_gate::Source::Run(_));
    let review = render(request, context, &content, &target, inputs)?;
    let challenge = ContentDigest::of_bytes(review.as_bytes());
    let gate = Box::pin(release_gate::hold(
        runtime,
        member.as_str(),
        challenge.as_str(),
        source,
    ))
    .await?;
    Ok((
        Held {
            gate,
            target,
            body: body.clone(),
        },
        Prompt {
            workflow,
            body,
            review,
            challenge,
        },
    ))
}

pub(super) fn target(
    inputs: &reload::Inputs<'_>,
    request: &PublicationRequest,
    content: &ContentDigest,
) -> Result<PathBuf> {
    Ok(inputs
        .options
        .state_dir
        .as_deref()
        .ok_or("missing state directory")?
        .canonicalize()?
        .join("releases")
        .join(request.resource.as_str())
        .join(format!("{content}.html")))
}

fn render(
    request: &PublicationRequest,
    (kind, context): (&str, serde_json::Value),
    content: &ContentDigest,
    target: &Path,
    inputs: &reload::Inputs<'_>,
) -> Result<String> {
    let review = serde_json::json!({
        (kind):context,
        "review_id":uuid::Uuid::new_v4().to_string(),
        "project":inputs.options.project,
        "team_sha256":ContentDigest::of_bytes(inputs.team),
        "destination_sha256":inputs.destination.map(ContentDigest::of_bytes),
        "additions_sha256":inputs.additions.iter().map(|bytes|ContentDigest::of_bytes(bytes)).collect::<Vec<_>>(),
        "operation":"build.publish",
        "request":request,
        "local_file":target.to_str().ok_or("expected a UTF-8 state directory")?,
        "content_sha256":content,
    });
    Ok(serde_json::to_string_pretty(&review)?)
}

impl Prompt {
    /// Expose the complete held workflow review as data only. Meta binds its
    /// pending action to this review (including its random ID) and HTML digest.
    #[cfg(any(unix, windows))]
    pub(super) fn browser(self) -> Result<(uuid::Uuid, serde_json::Value)> {
        if !self.workflow {
            return Err("browser delivery requires a workflow proposal".into());
        }
        let mut details: serde_json::Value = serde_json::from_str(&self.review)?;
        if ContentDigest::of_bytes(self.review.as_bytes()) != self.challenge
            || details["content_sha256"] != ContentDigest::of_bytes(self.body.as_bytes()).as_str()
            || !details["workflow"].is_object()
        {
            return Err("workflow review or build content changed".into());
        }
        let id = serde_json::from_value(details["review_id"].clone())?;
        details["html"] = self.body.into();
        details["review_sha256"] = serde_json::json!(self.challenge);
        Ok((id, details))
    }

    pub(super) fn confirm(&self, input: &mut impl BufRead) -> io::Result<bool> {
        if self.workflow {
            println!(
                "Original workflow proposal. Read the member responses below before deciding."
            );
        } else {
            println!("Chat proposal only. No workflow review is attached.");
        }
        println!(
            "Review this local HTML file. Its contents are untrusted and may run code if opened."
        );
        println!("{}\nComplete HTML (quoted)   {:?}", self.review, self.body);
        let expected = format!("publish {}", self.challenge);
        print!("Type {expected} to deliver, or press Enter to reject > ");
        operator::confirmed(input, &expected)
    }
}

impl Held {
    pub(super) async fn withdraw(self, runtime: &UnifiedRuntime) -> Result<()> {
        release_gate::withdraw(runtime, self.gate).await
    }

    pub(super) async fn settle(
        self,
        runtime: &UnifiedRuntime,
        inputs: &reload::Inputs<'_>,
        approve: bool,
    ) -> Result<String> {
        let unchanged = inputs.files_unchanged();
        release_gate::decide(runtime, self.gate, approve && unchanged).await?;
        if !approve || !unchanged {
            return Ok("Rejected. No file delivered.".into());
        }
        // A decision and an OS write are distinct. Never infer delivery
        // from an approval audit, and never replay the effect on startup.
        match deliver(&self.target, self.body.as_bytes()) {
            Ok(()) => Ok(format!("Delivered locally to {:?}.", self.target)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Ok("The release path already exists. No file was replaced.".into())
            }
            Err(_) => Ok(format!(
                "Delivery unconfirmed. Inspect {:?} before requesting another review.",
                self.target
            )),
        }
    }
}

// The operator owns the private state tree exclusively throughout the
// interactive session. Refuse redirection even through pre-existing links.
fn deliver(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let scope = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    for dir in [scope.parent().ok_or(io::ErrorKind::InvalidInput)?, scope] {
        #[cfg(windows)]
        {
            use forge_windows::storage::{create_private_dir, verify_private_dir};
            match create_private_dir(dir) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => verify_private_dir(dir)?,
                Err(err) => return Err(err),
            }
        }
        #[cfg(not(windows))]
        {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            if let Err(e) = builder.create(dir)
                && (e.kind() != io::ErrorKind::AlreadyExists || !dir.symlink_metadata()?.is_dir())
            {
                return Err(io::Error::other("expected a private release directory"));
            }
        }
    }
    #[cfg(windows)]
    let _pins = forge_windows::storage::private_directory(scope)?;
    #[cfg(windows)]
    let mut tmp = super::draft::private_temp(scope)?;
    #[cfg(not(windows))]
    let mut tmp = tempfile::NamedTempFile::new_in(scope)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    #[cfg(windows)]
    forge_windows::storage::publish_file(&tmp.into_temp_path(), target, false)?;
    #[cfg(not(windows))]
    tmp.persist_noclobber(target).map_err(|err| err.error)?;
    #[cfg(unix)]
    fs::File::open(scope)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(unix, windows))]
    #[test]
    fn browser_prompt_keeps_full_text_and_checks_the_held_digests() {
        let id = uuid::Uuid::new_v4();
        let html = "<!doctype html><html><script>untrusted()</script></html>";
        let review = serde_json::json!({
            "review_id": id,
            "content_sha256": ContentDigest::of_bytes(html.as_bytes()),
            "workflow": {"responses":[{"output":"Do not deliver."}]}
        })
        .to_string();
        let prompt = || Prompt {
            workflow: true,
            body: html.into(),
            challenge: ContentDigest::of_bytes(review.as_bytes()),
            review: review.clone(),
        };
        let (received, details) = prompt().browser().unwrap();
        assert_eq!(received, id);
        assert_eq!(details["html"], html);
        assert_eq!(
            details["workflow"]["responses"][0]["output"],
            "Do not deliver."
        );
        assert_eq!(details["review_sha256"], prompt().challenge.as_str());
        let mut changed = prompt();
        changed.body.push(' ');
        assert!(changed.browser().is_err());
        let mut changed = prompt();
        changed.review.push(' ');
        assert!(changed.browser().is_err());
        let mut chat = prompt();
        chat.workflow = false;
        assert!(chat.browser().is_err());
    }

    #[test]
    fn delivery_never_replaces_a_prior_result() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("releases/game/build.html");
        deliver(&path, b"first").unwrap();
        assert_eq!(
            deliver(&path, b"second").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(path).unwrap(), b"first");
    }
    #[cfg(unix)]
    #[test]
    fn delivery_refuses_redirected_directories() {
        for name in ["releases", "releases/game"] {
            let temp = tempfile::tempdir().unwrap();
            let external = tempfile::tempdir().unwrap();
            let path = temp.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(external.path(), path).unwrap();
            assert!(deliver(&temp.path().join("releases/game/build.html"), b"stop").is_err());
            assert!(external.path().read_dir().unwrap().next().is_none());
        }
    }
}
