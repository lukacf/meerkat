//! Deliver exactly one approved HTML artifact to a private local directory.
//! Neither the member nor the team file chooses a path. No content is run.
use super::{ContentDigest, Result, operator, release_gate, reload};
use meerkat_connect::portable::publication::PublicationRequest;
use meerkat_mobkit::{
    UnifiedRuntime,
    identity_first::{AgentIdentity, DeliveryScope, TurnOutcome, TurnOutput, TurnTicket},
};
use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

pub(super) struct Candidate {
    pub index: usize,
    pub ticket: TurnTicket,
}

/// Only the latest tracked send in this terminal can supply a release.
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
    let submitted = submitted.ok_or("missing tracked proposal")?;
    if candidate.ticket != submitted.ticket {
        return Err("unexpected proposal ticket".into());
    }
    let request = review
        .publications
        .get(candidate.index)
        .ok_or("unknown publication request")?;
    if !inputs.files_unchanged() {
        return Err("the reviewed files changed".into());
    }
    // Re-read Meta's actual turn. The presentation thread passes no artifact,
    // destination, or member identity into this boundary.
    let member = AgentIdentity::parse(request.member.as_str())?;
    let turn = runtime
        .identity_runtime()
        .ok_or("missing identity runtime")?
        .turn_outcome(&member, candidate.ticket);
    let TurnOutcome::Completed {
        output: TurnOutput::Text {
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
    let content = ContentDigest::of_bytes(body.as_bytes());
    let target = inputs
        .options
        .state_dir
        .as_deref()
        .ok_or("missing state directory")?
        .canonicalize()?
        .join("releases")
        .join(request.resource.as_str())
        .join(format!("{content}.html"));
    let ticket = candidate.ticket.to_string();
    let review = render(request, &ticket, &content, &target, inputs)?;
    let challenge = ContentDigest::of_bytes(review.as_bytes());
    let gate = release_gate::hold(
        runtime,
        member.as_str(),
        &ticket,
        challenge.as_str(),
        submitted.scope,
    )
    .await?;
    Ok((
        Held {
            gate,
            target,
            body: body.clone(),
        },
        Prompt {
            body,
            review,
            challenge,
        },
    ))
}

fn render(
    request: &PublicationRequest,
    ticket: &str,
    content: &ContentDigest,
    target: &Path,
    inputs: &reload::Inputs<'_>,
) -> Result<String> {
    Ok(serde_json::to_string_pretty(&serde_json::json!({
        "project":inputs.options.project,
        "team_sha256":ContentDigest::of_bytes(inputs.team),
        "destination_sha256":inputs.destination.map(ContentDigest::of_bytes),
        "additions_sha256":inputs.additions.iter().map(|bytes|ContentDigest::of_bytes(bytes)).collect::<Vec<_>>(),
        "operation":"build.publish",
        "request":request,
        "turn":ticket,
        "local_file":target.to_str().ok_or("expected a UTF-8 state directory")?,
        "content_sha256":content,
    }))?)
}

impl Prompt {
    pub(super) fn confirm(&self, input: &mut impl BufRead) -> io::Result<bool> {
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
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        if let Err(e) = builder.create(dir)
            && (e.kind() != io::ErrorKind::AlreadyExists || !dir.symlink_metadata()?.is_dir())
        {
            return Err(io::Error::other("expected a private release directory"));
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(scope)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(target).map_err(|err| err.error)?;
    #[cfg(unix)]
    fs::File::open(scope)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
