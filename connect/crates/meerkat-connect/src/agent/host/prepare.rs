//! Software review at the operator terminal. Model text is never terminal input.
use super::{Candidate, Result, Session, Software, Terminal, offers};
use meerkat_connect::provisioning::{
    ContentDigest, DeclaredEffect, Id,
    acquisition::{
        Selection,
        preview::{Release, ReviewInputs},
    },
};
use std::{collections::BTreeMap, fs::File};

// Both components are validated ASCII identifiers. Preserve the distinguishing
// suffix for long or normalized names without silently aliasing two operations.
pub(super) fn published_name(server: &Id, operation: &str) -> String {
    let raw = format!("{server}_{operation}");
    let mut name = raw.replace(['.', ':', '/', '@'], "_");
    if name != raw || name.len() > 64 {
        let digest = ContentDigest::of_bytes(raw.as_bytes());
        name.truncate(47);
        name.push('_');
        name.push_str(&digest.as_str()[..16]);
    }
    name
}

fn show_selection(bytes: &[u8], pin: &ContentDigest) -> Result<()> {
    let Selection { proposal, recipe } = serde_json::from_slice(bytes)?;
    let bundle = proposal.bundle.ok_or("Missing bundle evidence")?;
    eprintln!(
        "Review {:?} for {:?}   {:?}\nEvidence {:?}\nRelease {:?}\nArchive SHA-256 {}",
        proposal.provider,
        proposal.need,
        proposal.rationale,
        recipe.source,
        recipe.archive_url,
        recipe.archive_digest
    );
    eprintln!(
        "Software {} / {} version {:?}   license {:?}\nDescription shown to the agent   {:?}",
        recipe.publisher, recipe.name, recipe.version, recipe.license, recipe.description
    );
    eprintln!(
        "Node entry point {:?}\nArguments {:?}\nPublic settings {:?}",
        recipe.entrypoint, recipe.arguments, recipe.configuration
    );
    eprintln!(
        "Operation {} as {:?}   {:?} for {} seconds\nInput schema {:?}\nSchema SHA-256 {}\nSelection SHA-256 {pin}",
        recipe.operation,
        recipe.tool,
        recipe.effect,
        recipe.duration_ms / 1000,
        bundle.input_schema_json,
        recipe.schema_digest
    );
    Ok(())
}

pub(super) enum AfterAcceptance {
    Wait,
    Request,
}

pub(super) async fn acceptance(terminal: &Terminal, name: &Id) -> Result<AfterAcceptance> {
    confirm_catalog_change(terminal, &format!("accept {name}")).await
}

pub(super) async fn confirm_catalog_change(
    terminal: &Terminal,
    command: &str,
) -> Result<AfterAcceptance> {
    eprintln!(
        "Append 'and continue' to ask the agent to request the tools now. This sends a model turn and may use available tools or incur charges."
    );
    let answer = terminal.ask(&format!("Type {command}")).await?;
    next_turn(command, &answer)
}

fn next_turn(command: &str, answer: &str) -> Result<AfterAcceptance> {
    if answer == command {
        Ok(AfterAcceptance::Wait)
    } else if answer == format!("{command} and continue") {
        Ok(AfterAcceptance::Request)
    } else {
        Err("Cancelled".into())
    }
}

// Only the final Core request offers a choice of continuing the task.
// A startup opt-in keeps the original, unsuffixed confirmation.
enum Continuation {
    Wait,
    Choose,
    Automatic,
}

impl Continuation {
    fn for_request(outstanding: usize, automatic: bool) -> Option<Self> {
        match (outstanding, automatic) {
            (0, _) => None,
            (1, false) => Some(Self::Choose),
            (1, true) => Some(Self::Automatic),
            _ => Some(Self::Wait),
        }
    }

    fn answer(&self, command: &str, answer: &str) -> Option<AfterAcceptance> {
        match (self, next_turn(command, answer).ok()?) {
            (Self::Choose, action) => Some(action),
            (Self::Automatic, AfterAcceptance::Wait) => Some(AfterAcceptance::Request),
            (Self::Wait, AfterAcceptance::Wait) => Some(AfterAcceptance::Wait),
            (_, AfterAcceptance::Request) => None,
        }
    }
}

pub(super) async fn confirm_attachment(
    terminal: &Terminal,
    command: &str,
    outstanding: usize,
    automatic: bool,
) -> Result<Option<AfterAcceptance>> {
    let Some(continuation) = Continuation::for_request(outstanding, automatic) else {
        return Ok(None);
    };
    match continuation {
        Continuation::Wait => {}
        Continuation::Choose => eprintln!(
            "To resume the task after connecting, type '{command} and continue'. This sends one model turn that may use available tools and incur charges."
        ),
        Continuation::Automatic => eprintln!(
            "Once connected, the operator will send one continuation turn. The model may use available tools and incur charges."
        ),
    }
    let answer = terminal.ask(&format!("Type {command}")).await?;
    Ok(continuation.answer(command, &answer))
}

impl Session<'_> {
    pub(super) async fn prepare(
        &mut self,
        index: usize,
        terminal: &Terminal,
    ) -> Result<AfterAcceptance> {
        let proposal = &self.inbox.software_proposal(index)?;
        if self.options.node.is_none() {
            return Err("Start with --node to use local packages".into());
        }
        let lead = proposal.bundle.as_ref().ok_or(
            "Missing public bundle evidence. Use /install with a separately reviewed recipe instead"
        )?;
        eprintln!(
            "Unverified {:?} proposal for {:?}   {:?}\nSource {:?}\nArchive {:?}",
            proposal.provider,
            proposal.operation,
            proposal.rationale,
            proposal.source,
            lead.archive_url
        );
        eprintln!(
            "Verify the publisher, release URL and archive independently. Do not copy a checksum from the agent."
        );
        if self.options.mirror.is_some() {
            eprintln!(
                "Entering the digest authorizes inspection of the corresponding local mirror file."
            );
        } else {
            eprintln!(
                "Entering the digest authorizes a download for inspection from {:?}",
                lead.archive_url
            );
        }
        let digest = ContentDigest::parse(terminal.ask("Verified archive SHA-256").await?)?;
        let release = Release::checked(proposal, &digest)?;
        let file = if let Some(dir) = &self.options.mirror {
            File::open(dir.join(format!("{digest}.mcpb")))
                .map_err(|_| "Mirror archive unavailable")?
        } else {
            tokio::select! {
                _ = terminal.interrupted() => return Err("Terminal interrupted".into()),
                file = release.fetch() => file?,
            }
        };
        let review = proposal.clone();
        let (preview, archive) = tokio::task::spawn_blocking(move || -> Result<_> {
            let mut archive = file;
            let preview = Release::checked(&review, &digest)?.inspect(&mut archive)?;
            Ok((preview, archive))
        })
        .await??;
        let manifest = preview.manifest();
        let name = Id::new(&manifest.name)?;
        let operation = &proposal.operation;
        let [major, minor, patch] = preview.minimum_node();
        eprintln!(
            "Inspected {} entries. Requires Node {major}.{minor}.{patch} or newer.",
            preview.inventory().len()
        );
        eprintln!(
            "Unverified publisher {:?}   license {:?}\n{name} version {:?}   {:?}\nEntry point {:?}   declared arguments {:?}",
            manifest.author.name,
            manifest.license,
            manifest.version,
            manifest.description,
            manifest.server.entry_point,
            manifest.server.mcp_config.args
        );
        eprintln!("Proposed input schema   {:?}", lead.input_schema_json);
        eprintln!(
            "Independently review the code and license at this exact archive digest. Confirm it is self-contained and needs no account. Public settings must contain no secrets."
        );
        let publisher = Id::new(terminal.ask("Verified publisher ID").await?)?;
        let license = terminal.ask("Verified license").await?;
        if license.trim().is_empty() {
            return Err("Missing license".into());
        }
        let mut configuration = BTreeMap::new();
        for key in manifest.user_config.keys() {
            let value = terminal.ask(&format!("Public setting {key}")).await?;
            configuration.insert(key.clone(), value);
        }
        eprintln!(
            "Verify the complete input schema and behavior of {operation} for ALL arguments. Cancel for unsupported effects."
        );
        let effect = match terminal
            .ask("Classify all arguments as read or write")
            .await?
            .as_str()
        {
            "read" => DeclaredEffect::Read,
            "write" => DeclaredEffect::Write,
            _ => return Err("Cancelled".into()),
        };
        let bytes = preview.draft(ReviewInputs {
            publisher,
            license,
            configuration,
            effect,
            tool: published_name(&name, operation),
            duration_ms: 600_000,
        })?;
        let pin = ContentDigest::of_bytes(&bytes);
        show_selection(&bytes, &pin)?;
        eprintln!(
            "Acceptance makes this candidate discoverable. Access, installation and launch require separate decisions."
        );
        let next_turn = acceptance(terminal, &name).await?;
        let candidate = Candidate::local(
            Software::accepted(&bytes, &pin, proposal, archive)?,
            pin.to_string(),
        );
        let next = offers(&self.candidates, Some(&candidate))?;
        self.publish(candidate, next)?;
        eprintln!(
            "Candidate {} is available for discovery.",
            self.candidates.len()
        );
        Ok(next_turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_requires_the_exact_action_and_server() {
        for command in ["accept learn", "offer excel"] {
            assert!(matches!(
                next_turn(command, command),
                Ok(AfterAcceptance::Wait)
            ));
            assert!(matches!(
                next_turn(command, &format!("{command} and continue")),
                Ok(AfterAcceptance::Request)
            ));
            for other in [
                "",
                "accept excel",
                "offer learn",
                "offer excel and continue ",
            ] {
                assert!(next_turn(command, other).is_err());
            }
        }
    }

    #[test]
    fn only_the_last_unflagged_attachment_accepts_an_explicit_continuation() {
        use AfterAcceptance::{Request, Wait};

        for command in ["launch excel", "connect learn"] {
            let resume = format!("{command} and continue");
            let choose = Continuation::for_request(1, false).unwrap();
            assert!(matches!(choose.answer(command, command), Some(Wait)));
            assert!(matches!(choose.answer(command, &resume), Some(Request)));

            let automatic = Continuation::for_request(1, true).unwrap();
            assert!(matches!(automatic.answer(command, command), Some(Request)));
            assert!(automatic.answer(command, &resume).is_none());

            for flag in [false, true] {
                assert!(Continuation::for_request(0, flag).is_none());
                let earlier = Continuation::for_request(2, flag).unwrap();
                assert!(matches!(earlier.answer(command, command), Some(Wait)));
                assert!(earlier.answer(command, &resume).is_none());
            }
        }
    }

    #[test]
    fn a_malformed_or_misdirected_attachment_never_approves() {
        for command in ["launch excel", "connect learn"] {
            for mode in [
                Continuation::Choose,
                Continuation::Automatic,
                Continuation::Wait,
            ] {
                for wrong in [
                    "",
                    "cancel",
                    "approve excel and continue",
                    "launch learn and continue",
                    "connect excel and continue",
                    &format!(" {command}"),
                    &format!("{command} and continue "),
                    &format!("{command}  and continue"),
                    &format!("{command} and continue and continue"),
                    &format!("{command} and continue\n"),
                ] {
                    assert!(mode.answer(command, wrong).is_none(), "{wrong:?}");
                }
            }
        }
    }

    #[test]
    fn bounded_tool_names_preserve_short_names_and_distinguish_similar_operations() {
        let server = Id::new("a".repeat(191)).unwrap();
        let a = published_name(&server, "read");
        assert_eq!(a.len(), 64);
        assert_ne!(a, published_name(&server, "write"));
        let server = Id::new("slack").unwrap();
        assert_eq!(
            published_name(&server, "channel_history"),
            "slack_channel_history"
        );
        assert_ne!(
            published_name(&server, "channel.history"),
            published_name(&server, "channel:history")
        );
    }
}
