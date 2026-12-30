//! Software review at the operator terminal. Model text is never terminal input.
use super::{Candidate, Result, Session, Software, Terminal, offers};
use meerkat_connect::provisioning::{
    ContentDigest, DeclaredEffect, Id,
    acquisition::{
        Selection,
        preview::{Preview, Release, ReviewInputs},
    },
    proposal::{BundleLead, Proposal},
    research::registry::PackageListing,
};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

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

// Keep schema text out of terminal input. Multi-line JSON pasted into a
// line-oriented prompt could otherwise be interpreted as subsequent answers.
fn read_schema(path: &Path) -> Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let limit = BundleLead::MAX_SCHEMA_BYTES;
    if !file.metadata()?.is_file() {
        return Err("Expected a regular file for the public input schema".into());
    }
    let mut text = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut text)?;
    if text.len() > limit {
        return Err("Input schema exceeds 16 KiB".into());
    }
    Ok(text)
}

pub(super) fn show_packages(packages: &[PackageListing]) {
    if packages.is_empty() {
        return;
    }
    eprintln!(
        "Unverified MCPB releases. The registry cannot verify the publisher, Node compatibility or available tools. No archive has been fetched by this search."
    );
    for (i, package) in packages.iter().enumerate() {
        eprintln!(
            "Package lead {}   {:?} version {:?} at {:?}",
            i + 1,
            package.name,
            package.version,
            package.archive_url
        );
        if package.conflicts_with(packages) {
            eprintln!(
                "Conflicting registry digests for this URL. This listing starts with {}… Verify independently before selecting.",
                &package.archive_sha256.as_str()[..12]
            );
        }
    }
    eprintln!(
        "For a self-contained, account-free Node MCPB, use /setup to review a one-time launch to list tools. With an operation citation, enter package N at the /prepare archive prompt. Verify its URL, contents and SHA-256 independently."
    );
}

// An exact menu choice selects a URL and an additional consistency check.
// Only the operator supplies the trusted digest.
fn archive_choice(
    answer: String,
    packages: &[PackageListing],
) -> Result<(String, Option<ContentDigest>)> {
    if matches!(answer.as_str(), "" | "cancel") {
        return Err("Cancelled".into());
    }
    if let Some(number) = answer.strip_prefix("package ") {
        let package = number
            .parse::<usize>()
            .ok()
            .filter(|n| n.to_string() == number)
            .and_then(|n| n.checked_sub(1))
            .and_then(|index| packages.get(index))
            .ok_or("Unknown package number. Check /list.")?;
        eprintln!(
            "Check that {:?} version {:?} supplies this exact operation and needs no account.",
            package.name, package.version
        );
        return Ok((
            package.archive_url.clone(),
            Some(package.archive_sha256.clone()),
        ));
    }
    if !answer.starts_with("https://") {
        return Err("Expected a verified HTTPS URL or package number".into());
    }
    Ok((answer, None))
}

pub(super) fn checked_release<'a>(
    proposal: &'a Proposal,
    digest: &ContentDigest,
    supplied: Option<&'a BundleLead>,
) -> Result<Release<'a>> {
    Ok(match supplied {
        Some(lead) if &lead.archive_sha256 == digest => Release::from_citation(proposal, lead)?,
        Some(_) => {
            return Err(
                "Archive digest differs from the independent SHA-256. Inspection cancelled.".into(),
            );
        }
        None => Release::checked(proposal, digest)?,
    })
}

fn show_selection(bytes: &[u8], pin: &ContentDigest, input_schema_json: &str) -> Result<Id> {
    let Selection { proposal, recipe } = serde_json::from_slice(bytes)?;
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
        input_schema_json,
        recipe.schema_digest
    );
    Ok(recipe.name)
}

// The publisher in the citation need not match the name in the catalog.
// Share only the published alias and candidate ID, never the proposal text,
// operator settings, description or the command line.
pub(super) fn continuation<'a>(
    offers: impl Iterator<Item = &'a super::Connector>,
    previous: usize,
) -> Result<String> {
    let mut message = String::new();
    for offer in offers.skip(previous) {
        use std::fmt::Write;
        writeln!(
            message,
            "Use find_connector with need={:?} to check candidate {}.",
            offer.tool,
            offer.id()
        )?;
    }
    if message.is_empty() {
        return Ok("Continue the original request using the tools now available. Respect any denials and do not repeat completed work.".into());
    }
    message.push_str("The operator added these candidates to the local catalog. Check each one. Request access to all candidates needed for the original task before waiting for a decision. Respect denials and skip requests already open. Continue the original task with the tools available to you. Do not repeat completed work.");
    Ok(message)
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

pub(super) async fn publisher_details(terminal: &Terminal) -> Result<(Id, String)> {
    let publisher = Id::new(terminal.ask("Verified publisher ID").await?)?;
    let license = terminal.ask("Verified license").await?;
    if license.trim().is_empty() {
        return Err("Missing license".into());
    }
    Ok((publisher, license))
}

pub(super) async fn classify(terminal: &Terminal, operation: &str) -> Result<DeclaredEffect> {
    eprintln!(
        "Verify the complete input schema and behavior of {operation} for ALL arguments. Cancel for unsupported effects."
    );
    match terminal
        .ask("Classify all arguments as read or write")
        .await?
        .as_str()
    {
        "read" => Ok(DeclaredEffect::Read),
        "write" => Ok(DeclaredEffect::Write),
        _ => Err("Cancelled".into()),
    }
}

impl Session<'_> {
    pub(super) async fn prepare(
        &mut self,
        index: usize,
        terminal: &Terminal,
    ) -> Result<AfterAcceptance> {
        let proposal = &self.inbox.software_proposal(index)?;
        eprintln!(
            "Unverified {:?} proposal for {:?}   {:?}\nSource {:?}",
            proposal.provider, proposal.operation, proposal.rationale, proposal.source
        );
        eprintln!(
            "Verify the publisher, release URL and archive independently. Do not copy a checksum from the agent."
        );
        let (url, schema, registry_pin) = if let Some(lead) = &proposal.bundle {
            (lead.archive_url.clone(), None, None)
        } else {
            let route = {
                let catalog = self.catalog.read().map_err(|_| "Catalog unavailable")?;
                self.setup_route(proposal, &catalog)
            };
            if route != Some(super::setup::Route::Citation) {
                return Err("Use /setup for this built-in integration".into());
            }
            eprintln!(
                "Supply a self-contained Node MCPB for {:?}. Keep credentials and private settings out of both.",
                proposal.operation
            );
            eprintln!(
                "Use an HTTPS URL without a query or fragment. Downloads require a direct 200 response. For redirects, start with --mirror DIR and place the verified archive at DIR/<sha256>.mcpb."
            );
            let packages = self.inbox.packages()?;
            show_packages(&packages);
            let (url, registry_pin) =
                archive_choice(terminal.ask("Verified HTTPS archive URL").await?, &packages)?;
            eprintln!(
                "Enter the path to the exact public input schema or type list to review a one-time launch to look up this operation. Listing runs trusted software as your OS user and requires a package without settings or arguments."
            );
            let path = terminal.ask("Public input schema JSON file").await?;
            if path == "list" {
                return self
                    .list_citation(terminal, proposal, url, registry_pin)
                    .await;
            }
            if matches!(path.as_str(), "" | "cancel") {
                return Err("Cancelled".into());
            }
            let schema = read_schema(Path::new(&path))?;
            (url, Some(schema), registry_pin)
        };
        eprintln!("Archive {url:?}");
        self.select_node(terminal).await?;
        if self.options.mirror.is_some() {
            eprintln!(
                "Entering the digest authorizes inspection of the corresponding local mirror file."
            );
        } else {
            eprintln!(
                "Entering the digest authorizes a download for inspection from {:?}",
                url
            );
        }
        let digest = ContentDigest::parse(terminal.ask("Verified archive SHA-256").await?)?;
        let supplied = schema.map(|input_schema_json| BundleLead {
            archive_url: url,
            archive_sha256: registry_pin.unwrap_or_else(|| digest.clone()),
            input_schema_json,
        });
        let release = checked_release(proposal, &digest, supplied.as_ref())?;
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
            let preview =
                checked_release(&review, &digest, supplied.as_ref())?.inspect(&mut archive)?;
            Ok((preview, archive))
        })
        .await??;
        self.review_release(terminal, proposal, preview, archive, None)
            .await
    }

    pub(super) async fn review_release(
        &mut self,
        terminal: &Terminal,
        proposal: &Proposal,
        preview: Preview,
        archive: File,
        verified: Option<(Id, String)>,
    ) -> Result<AfterAcceptance> {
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
        eprintln!("Input schema   {:?}", preview.evidence().input_schema_json);
        eprintln!(
            "Independently review the code and license at this exact archive digest. Confirm it is self-contained and needs no account. Public settings must contain no secrets."
        );
        let (publisher, license) = match verified {
            Some(details) => details,
            None => publisher_details(terminal).await?,
        };
        let mut configuration = BTreeMap::new();
        for key in manifest.user_config.keys() {
            let value = terminal.ask(&format!("Public setting {key}")).await?;
            configuration.insert(key.clone(), value);
        }
        let effect = classify(terminal, operation).await?;
        let bytes = preview.draft(ReviewInputs {
            publisher,
            license,
            configuration,
            effect,
            tool: published_name(&name, operation),
            duration_ms: 600_000,
        })?;
        self.accept_selection(
            terminal,
            proposal,
            &bytes,
            &preview.evidence().input_schema_json,
            archive,
        )
        .await
    }

    pub(super) async fn accept_selection(
        &mut self,
        terminal: &Terminal,
        proposal: &Proposal,
        bytes: &[u8],
        input_schema_json: &str,
        archive: File,
    ) -> Result<AfterAcceptance> {
        let pin = ContentDigest::of_bytes(bytes);
        let name = show_selection(bytes, &pin, input_schema_json)?;
        eprintln!(
            "Acceptance makes this candidate discoverable. Access, installation and launch require separate decisions."
        );
        let next_turn = acceptance(terminal, &name).await?;
        let software = Software::accepted(bytes, &pin, proposal, archive)?;
        let candidate = Candidate::local(software, pin.to_string());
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
    fn selecting_a_package_preserves_the_observed_url_and_digest_together() {
        let package = PackageListing {
            name: "org.example/report".to_owned(),
            version: "1.0".to_owned(),
            archive_url: "https://example.org/report.mcpb".to_owned(),
            archive_sha256: ContentDigest::of_bytes(b"first"),
        };
        let changed = PackageListing {
            archive_sha256: ContentDigest::of_bytes(b"second"),
            ..package.clone()
        };
        let packages = [package.clone(), changed.clone()];
        for invalid in [
            "",
            "cancel",
            "0",
            "1",
            "package 0",
            "package 01",
            "package 3",
            "package +1",
            "package 1 ",
        ] {
            assert!(archive_choice(invalid.to_owned(), &packages).is_err());
        }
        assert!(archive_choice("package 1".to_owned(), &[]).is_err());
        for (i, item) in packages.iter().enumerate() {
            assert_eq!(
                archive_choice(format!("package {}", i + 1), &packages).unwrap(),
                (item.archive_url.clone(), Some(item.archive_sha256.clone()))
            );
        }
        assert_eq!(
            archive_choice(package.archive_url.clone(), &packages).unwrap(),
            (package.archive_url, None)
        );
    }

    #[test]
    fn registry_choice_must_match_the_independent_pin_before_inspection() {
        let proposal = Proposal {
            provider: "Reports".into(),
            need: "Create a workbook".into(),
            operation: "create_workbook".into(),
            rationale: "Export numbers".into(),
            source: "https://example.org/releases".into(),
            public_read: None,
            bundle: None,
        };
        let package = PackageListing {
            name: "org.example/report".into(),
            version: "1.0".into(),
            archive_url: "https://example.org/releases/report-v1+build.123.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"listed"),
        };
        let (archive_url, pin) = archive_choice("package 1".into(), &[package]).unwrap();
        let supplied = BundleLead {
            archive_url,
            archive_sha256: pin.unwrap(),
            input_schema_json: r#"{"type":"object","properties":{}}"#.into(),
        };
        let verify = |bytes: &[u8]| {
            checked_release(&proposal, &ContentDigest::of_bytes(bytes), Some(&supplied)).is_ok()
        };
        assert!(!verify(b"different"));
        assert!(verify(b"listed"));
        assert!(proposal.bundle.is_none());
    }

    #[test]
    fn catalog_update_points_to_the_published_alias_without_relaying_the_description() {
        let offer = super::super::Connector {
            manifest: ContentDigest::of_bytes(b"verified"),
            server: Id::new("excel").unwrap(),
            operation: Id::new("create_workbook").unwrap(),
            tool: "excel_create_workbook".into(),
            effect: DeclaredEffect::Write,
            description: "Untrusted text from the package".into(),
            duration_ms: 600_000,
        };
        let message = continuation(std::iter::once(&offer), 0).unwrap();
        assert!(message.contains(r#"need="excel_create_workbook""#));
        assert!(message.contains(offer.id().as_str()));
        assert!(!message.contains(&offer.description));
    }

    #[test]
    fn continuation_identifies_every_new_offer_and_omits_earlier_ones() {
        let connector = |name: &str| super::super::Connector {
            manifest: ContentDigest::of_bytes(name.as_bytes()),
            server: Id::new(name).unwrap(),
            operation: Id::new("operation").unwrap(),
            tool: format!("{name}_tool"),
            effect: DeclaredEffect::Read,
            description: "Private configuration".into(),
            duration_ms: 600_000,
        };
        let offers = [
            connector("earlier"),
            connector("reader"),
            connector("writer"),
        ];
        let message = continuation(offers.iter(), 1).unwrap();
        assert!(!message.contains(&offers[0].tool));
        assert!(!message.contains(offers[0].id().as_str()));
        for offer in &offers[1..] {
            assert!(message.contains(&format!(
                "need={:?} to check candidate {}",
                offer.tool,
                offer.id()
            )));
            assert!(!message.contains(&offer.description));
        }
        let resumed = continuation(offers.iter(), offers.len()).unwrap();
        assert!(resumed.contains("Continue the original request"));
        assert!(!resumed.contains("find_connector"));
    }

    #[test]
    fn schema_input_is_one_bounded_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("schema.json");
        let text = "{\n  \"type\": \"object\"\n}\n";
        std::fs::write(&file, text).unwrap();
        assert_eq!(read_schema(&file).unwrap(), text);
        let link = dir.path().join("alias.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_schema(&link).is_err());
        assert!(read_schema(dir.path()).is_err());
        std::fs::write(&file, vec![b' '; BundleLead::MAX_SCHEMA_BYTES + 1]).unwrap();
        assert!(read_schema(&file).is_err());
    }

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
