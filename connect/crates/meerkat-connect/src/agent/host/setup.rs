//! Guided selection of an untrusted discovery result. Only the existing
//! preparation handlers can publish an offer. Grant review stays separate.
use super::{
    Catalog, LocalSetup, Result, Session, Terminal, prepare, recommend::PackageReview, remote,
    slack,
};
use meerkat_connect::provisioning::{
    Id,
    lead::HostedLead,
    proposal::Proposal,
    research::registry::{Listing, NpmListing},
};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    Workbook,
    Slack,
    Bundle,
    Profile(&'static str),
    Public,
    Citation,
}

#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Suggestion(usize, Route, Box<Proposal>),
    Registry(usize, Listing, Vec<String>),
    Web(String, HostedLead),
    Package(PackageReview),
    Npm(NpmListing, Vec<String>),
}

pub(super) fn npm_description(item: &NpmListing, notes: &[String]) -> String {
    let mut description = format!(
        "Unverified npm stdio server · {:?} version {:?} · npm {:?} version {:?}",
        item.name, item.version, item.package, item.package_version
    );
    for note in notes {
        description.push_str("\n    Agent recommends this npm package ");
        description.push_str(note);
    }
    description
}

pub(super) fn web_description(need: &str, lead: &HostedLead) -> String {
    format!(
        "Untrusted web suggestion · {:?} for {need:?} at {:?} · Citation {:?} · Rationale {:?}",
        lead.provider(),
        lead.endpoint(),
        lead.source(),
        lead.rationale()
    )
}

impl Choice {
    fn description(&self) -> String {
        match self {
            Self::Npm(item, notes) => npm_description(item, notes),
            Self::Package(PackageReview {
                item,
                conflict,
                notes,
            }) => {
                let mut row = format!(
                    "Unverified registry package · {:?} version {:?} at {:?} · SHA-256 starts with {}… · List operations with one separately approved local launch",
                    item.name,
                    item.version,
                    item.archive_url,
                    &item.archive_sha256.as_str()[..12]
                );
                if *conflict {
                    row.push_str("\n    Conflicting registry digests for this URL. Verify independently before selecting.");
                }
                for note in notes {
                    row.push_str("\n    Agent recommends this package ");
                    row.push_str(note);
                }
                row
            }
            Self::Web(need, lead) => web_description(need, lead),
            Self::Registry(_, item, notes) => {
                let mut row = format!(
                    "Public registry · {:?} version {:?} at {:?}",
                    item.name, item.version, item.endpoint
                );
                for note in notes {
                    row.push_str("\n    Agent recommends this server ");
                    row.push_str(note);
                }
                row
            }
            Self::Suggestion(i, route, proposal) => {
                let label = match route {
                    Route::Workbook => "Built-in Excel writer",
                    Route::Slack if !proposal.provider.eq_ignore_ascii_case("slack") => {
                        "Slack channel read (suggested provider differs, verify before proceeding)"
                    }
                    Route::Slack => "Slack channel read",
                    Route::Bundle => "Local software bundle",
                    Route::Profile(endpoint) => endpoint,
                    Route::Public => "Public read without sign-in",
                    Route::Citation => "Hosted read or independently verified Node MCPB",
                };
                let scope = if let Some(draft) = &proposal.public_read {
                    format!(
                        " · {} for {} with {}",
                        draft.resource,
                        draft.purpose,
                        serde_json::json!(draft.arguments)
                    )
                } else if let Some(lead) = &proposal.bundle {
                    format!(" · {:?} SHA-256 {}", lead.archive_url, lead.archive_sha256)
                } else {
                    String::new()
                };
                format!(
                    "{label} · {:?} via {:?} for {:?} · {:?}{scope} (suggestion {})",
                    proposal.provider,
                    proposal.operation,
                    proposal.need,
                    proposal.source,
                    i + 1
                )
            }
        }
    }
}

fn route(
    proposal: &Proposal,
    catalog: &Catalog,
    writer: &LocalSetup,
    web_search: bool,
    occupied: impl FnOnce(&Id, &str) -> bool,
) -> Option<Route> {
    if super::npm::operation_choice(proposal) {
        return None;
    }
    if writer.matches_proposal(proposal) {
        return writer.available(catalog).then_some(Route::Workbook);
    }
    if slack::suggestion(proposal) {
        let setup = meerkat_connect::provisioning::slack::research_lead();
        return (!web_search && setup.available(catalog)).then_some(Route::Slack);
    }
    if proposal.bundle.is_some() {
        return Some(Route::Bundle);
    }
    if let Some(profile) = remote::profile(proposal) {
        let server = Id::new(profile.name()).ok()?;
        let tool = prepare::published_name(&server, profile.operation());
        return (!occupied(&server, &tool)).then_some(Route::Profile(profile.endpoint()));
    }
    Some(if proposal.public_read.is_some() {
        Route::Public
    } else {
        Route::Citation
    })
}

fn selected(input: &str, choices: &[Choice]) -> Option<usize> {
    let index = input.parse::<usize>().ok()?.checked_sub(1)?;
    (index < choices.len() && (index + 1).to_string() == input).then_some(index)
}

fn recheck<'a>(index: usize, choice: &'a Choice, current: &[Choice]) -> Result<&'a Choice> {
    if current.get(index) != Some(choice) {
        return Err("Discovery results changed. Open /setup again.".into());
    }
    Ok(choice)
}

pub(super) fn public_listing(item: &Listing) -> bool {
    // Directory listings only support public inspection. A Slack registration
    // requires a separate operator review tied to the official citation.
    !slack::requires_registration(&item.endpoint)
}

pub(super) fn public_server(lead: &HostedLead) -> bool {
    !slack::requires_registration(lead.endpoint())
}

fn append_public_choices(
    choices: &mut Vec<Choice>,
    listings: Vec<(Listing, Vec<String>)>,
    servers: Vec<(String, HostedLead)>,
) {
    for (i, (item, notes)) in listings.into_iter().enumerate() {
        if public_listing(&item) {
            choices.push(Choice::Registry(i, item, notes));
        }
    }
    // Web suggestions have no /explore number. Keep the full snapshot so
    // even a change to the citation or rationale invalidates selection.
    for (need, lead) in servers {
        if public_server(&lead) {
            choices.push(Choice::Web(need, lead));
        }
    }
}

pub(super) fn node_executable(path: &Path) -> Result<PathBuf> {
    let invalid = "Supply an absolute path to a trusted Node executable";
    if !path.is_absolute() {
        return Err(invalid.into());
    }
    #[cfg(windows)]
    let _selected =
        forge_windows::storage::trusted_executable_with_parents(path).map_err(|_| invalid)?;
    let resolved = path.canonicalize().map_err(|_| invalid)?;
    if !resolved.is_file()
        || resolved
            .to_str()
            .is_none_or(|name| name.contains('=') || name.chars().any(char::is_control))
        || !super::storage::executable(&resolved)
    {
        return Err(invalid.into());
    }
    Ok(resolved)
}

// Staging resolves paths again. Check what the MCP transport will actually
// start against the operator's choice before probing it or approving access.
fn check_launch(
    node: &Path,
    transport: &meerkat_core::mcp_config::McpTransportConfig,
) -> Result<()> {
    use meerkat_core::mcp_config::McpTransportConfig;
    if !matches!(transport, McpTransportConfig::Stdio(config) if Some(config.command.as_str()) == node.to_str())
        || node_executable(node)? != node
    {
        return Err("The selected Node path changed. No grant decision made.".into());
    }
    Ok(())
}

pub(super) async fn launch_version(
    node: &Path,
    installation: &super::Installation,
) -> Result<String> {
    let staged = installation.staged();
    check_launch(node, &staged.server().transport)?;
    let version = node_version(node).await?;
    staged.plan().check_node_version(&version)?;
    check_launch(node, &staged.server().transport)?;
    Ok(version)
}

pub(super) async fn node_version(node: &Path) -> Result<String> {
    use std::{process::Stdio, time::Duration};
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(node)
            .arg("--version")
            .env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    let version = std::str::from_utf8(&output.stdout)?.trim();
    if !output.status.success() {
        return Err("Could not verify the Node version".into());
    }
    Ok(version.to_owned())
}

impl Session<'_> {
    // Only the terminal operator can choose this runtime. Staged packages
    // and their launch plans keep the same choice until the session ends.
    pub(super) async fn select_node(&mut self, terminal: &Terminal) -> Result<()> {
        if self.options.node.is_some() {
            return Ok(());
        }
        eprintln!(
            "Choose a trusted Node.js installation that meets the package’s version requirement. Never use a path suggested by a model or service."
        );
        let answer = terminal
            .ask("Trusted Node executable (absolute path) or cancel")
            .await?;
        if matches!(answer.as_str(), "" | "cancel") {
            return Err("Cancelled".into());
        }
        let node = node_executable(Path::new(&answer))?;
        eprintln!(
            "Use {node:?} for local packages in this session. Launch requires separate confirmation and runs software as your OS user."
        );
        terminal.confirm("use node").await?;
        self.options.node = Some(node);
        eprintln!("Node selected for this session.");
        Ok(())
    }

    pub(super) fn setup_route(&self, proposal: &Proposal, catalog: &Catalog) -> Option<Route> {
        route(
            proposal,
            catalog,
            &self.writer,
            self.options.web_search,
            |server, tool| {
                self.candidates.iter().any(|entry| {
                    let offer = entry.offer();
                    &offer.server == server || offer.tool == tool
                })
            },
        )
    }

    fn choices(&self) -> Result<Vec<Choice>> {
        let catalog = self
            .catalog
            .read()
            .map_err(|_| "Catalog unavailable")?
            .clone();
        let mut choices = Vec::new();
        for (i, proposal) in self.inbox.proposals()?.into_iter().enumerate() {
            if let Some(route) = self.setup_route(&proposal, &catalog) {
                choices.push(Choice::Suggestion(i, route, Box::new(proposal)));
            }
        }
        append_public_choices(
            &mut choices,
            self.inbox.registry_review()?,
            self.inbox.servers()?,
        );
        choices.extend(
            self.inbox
                .package_review(&self.inbox.packages()?)?
                .into_iter()
                .map(Choice::Package),
        );
        if self.options.mirror.is_none() {
            choices.extend(
                self.inbox
                    .npm_review()?
                    .into_iter()
                    .map(|(item, notes)| Choice::Npm(item, notes)),
            );
        }
        Ok(choices)
    }

    pub(super) async fn setup(
        &mut self,
        terminal: &Terminal,
    ) -> Result<Option<prepare::AfterAcceptance>> {
        let choices = self.choices()?;
        if choices.is_empty() {
            eprintln!(
                "No setup choices available. Ask the agent to find a missing tool or use /list to check existing candidates."
            );
            return Ok(None);
        }
        eprintln!(
            "Unverified discovery results. Verify the publisher independently. Selecting a number grants no access."
        );
        for (i, choice) in choices.iter().enumerate() {
            eprintln!("Setup {}   {}", i + 1, choice.description());
        }
        let answer = terminal.ask("Setup number or cancel").await?;
        let Some(index) = selected(&answer, &choices) else {
            eprintln!("Setup cancelled.");
            return Ok(None);
        };
        let choice = recheck(index, &choices[index], &self.choices()?)?;
        use Choice::{Npm, Package, Registry, Suggestion, Web};
        let action = match choice {
            Npm(item, _) => Box::pin(self.list_npm(terminal, item)).await?,
            Package(review) => self.list_package(terminal, &review.item).await?,
            Registry(_, item, _) => {
                self.explore_public(terminal, remote::PublicSource::Registry(item))
                    .await?
            }
            Web(need, lead) => {
                self.explore_public(terminal, remote::PublicSource::Web(need, lead))
                    .await?
            }
            Suggestion(_, Route::Workbook, _) => self.offer_recipe(terminal, "/workbook").await?,
            Suggestion(i, Route::Slack, _) => self.add_slack(*i, terminal).await?,
            Suggestion(i, Route::Bundle, _) => self.prepare(*i, terminal).await?,
            Suggestion(i, Route::Profile(_), _) => {
                self.add_http(*i, remote::Mode::Profile, terminal).await?
            }
            Suggestion(i, Route::Public, _) => {
                self.add_http(*i, remote::Mode::Public, terminal).await?
            }
            Suggestion(i, Route::Citation, _) => {
                match terminal
                    .ask("Type public for no account, account for sign-in, or bundle for a local Node MCPB")
                    .await?
                    .as_str()
                {
                    "public" => self.add_http(*i, remote::Mode::Public, terminal).await?,
                    "account" => self.add_http(*i, remote::Mode::Account, terminal).await?,
                    "bundle" => self.prepare(*i, terminal).await?,
                    _ => return Err("Cancelled".into()),
                }
            }
        };
        Ok(Some(action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::provisioning::{Connector, ContentDigest, DeclaredEffect, workbook};

    fn proposal(setup: &LocalSetup) -> Proposal {
        Proposal {
            need: "weekly report".into(),
            provider: setup.provider.to_string(),
            source: setup.source.clone(),
            operation: setup.operation.to_string(),
            rationale: "Prepare the requested report".into(),
            bundle: None,
            public_read: None,
        }
    }

    #[test]
    fn selection_uses_only_the_current_menu_and_exact_numbers() {
        let writer = workbook::setup().unwrap();
        let item = Listing {
            name: "org.example/news".into(),
            version: "1".into(),
            endpoint: "https://example.org/mcp".into(),
            website: None,
        };
        assert!(public_listing(&item));
        assert!(!public_listing(&Listing {
            endpoint: slack::ENDPOINT.into(),
            ..item.clone()
        }));
        let menu = [
            Choice::Suggestion(0, Route::Workbook, Box::new(proposal(&writer))),
            Choice::Registry(0, item.clone(), vec![]),
        ];
        assert_eq!(selected("1", &menu), Some(0));
        assert_eq!(selected("2", &menu), Some(1));
        let changed = Listing {
            version: "2".into(),
            ..item
        };
        assert!(recheck(1, &menu[1], &menu).is_ok());
        let noted = Choice::Registry(0, changed.clone(), vec!["for a news search".into()]);
        let description = noted.description();
        assert!(description.contains("Agent recommends this server for a news search"));
        assert!(recheck(0, &Choice::Registry(0, changed.clone(), vec![]), &[noted]).is_err());
        assert!(recheck(1, &Choice::Registry(0, changed, vec![]), &menu).is_err());
        assert!(recheck(1, &menu[1], &menu[..1]).is_err());
        assert!(recheck(0, &menu[1], &menu).is_err());
        for answer in [
            "",
            "cancel",
            "0",
            "+1",
            "01",
            "1 ",
            "2 and continue",
            "3",
            "18446744073709551616",
        ] {
            assert!(selected(answer, &menu).is_none());
        }
    }

    #[test]
    fn setup_appends_only_public_web_leads_and_rechecks_the_whole_selection() {
        let need = "Public holidays";
        let endpoint = "https://calendar.example.org/mcp";
        let web = |address, reason| {
            let raw = serde_json::json!({
                "provider":"Calendar", "source":"https://publisher.example.org/docs",
                "rationale":reason, "keywords":["calendar"], "endpoint":address
            });
            HostedLead::parse(need, &raw.to_string()).unwrap()
        };
        let listing = Listing {
            name: "org.example/news".into(),
            version: "1".into(),
            endpoint: "https://example.org/mcp".into(),
            website: None,
        };
        let writer = workbook::setup().unwrap();
        let lead = web(endpoint, "Check dates");
        let mut menu = vec![Choice::Suggestion(
            0,
            Route::Workbook,
            Box::new(proposal(&writer)),
        )];
        append_public_choices(
            &mut menu,
            vec![
                (
                    Listing {
                        endpoint: slack::ENDPOINT.into(),
                        ..listing.clone()
                    },
                    vec![],
                ),
                (listing.clone(), vec![]),
            ],
            vec![
                (need.into(), web(slack::ENDPOINT, "Requires sign-in")),
                (need.into(), lead.clone()),
            ],
        );
        assert_eq!(menu.len(), 3);
        assert_eq!(menu[1], Choice::Registry(1, listing, vec![]));
        assert_eq!(selected("3", &menu), Some(2));
        let selected = Choice::Web(need.into(), lead.clone());
        assert!(recheck(2, &selected, &menu).is_ok());
        let description = selected.description();
        assert!(description.contains("Untrusted"));
        for field in [
            need,
            lead.provider(),
            endpoint,
            lead.source(),
            lead.rationale(),
        ] {
            assert!(description.contains(&format!("{field:?}")));
        }
        for changed in [
            Choice::Web("Other need".into(), lead),
            Choice::Web(need.into(), web(endpoint, "Changed evidence")),
            Choice::Web(
                need.into(),
                web("https://other.example.org/mcp", "Check dates"),
            ),
        ] {
            assert!(recheck(2, &changed, &menu).is_err());
        }
    }

    #[test]
    fn npm_selection_must_match_the_whole_displayed_release() {
        let item = NpmListing {
            name: "org.example/maps".into(),
            version: "1".into(),
            package: "@example/maps".into(),
            package_version: "2.1.0".into(),
        };
        let choose = |listing| Choice::Npm(listing, vec!["for route planning".into()]);
        let choice = choose(item.clone());
        let description = choice.description();
        for field in [
            &item.name,
            &item.version,
            &item.package,
            &item.package_version,
        ] {
            assert!(description.contains(&format!("{field:?}")));
        }
        assert!(description.contains("Agent recommends this npm package for route planning"));
        assert!(recheck(0, &choice, &[choose(item.clone())]).is_ok());
        assert!(recheck(0, &choice, &[Choice::Npm(item.clone(), vec![])]).is_err());
        assert!(
            recheck(
                0,
                &choice,
                &[choose(NpmListing {
                    package_version: "2.1.1".into(),
                    ..item
                })]
            )
            .is_err()
        );
    }

    #[test]
    fn package_choice_is_bound_to_the_exact_listing() {
        use meerkat_connect::provisioning::research::registry::PackageListing;
        let package = PackageListing {
            name: "org.example/news".into(),
            version: "1".into(),
            archive_url: "https://example.org/news.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"first"),
        };
        let choice = |item| {
            Choice::Package(PackageReview {
                item,
                conflict: false,
                notes: vec!["for news · Unverified rationale \"Closer match\"".into()],
            })
        };
        let selected = choice(package.clone());
        let label = selected.description();
        assert!(label.contains(&package.archive_url));
        assert!(label.contains("Agent recommends this package for news"));
        assert!(label.contains("Closer match"));
        assert!(!label.contains(package.archive_sha256.as_str()));
        assert!(recheck(0, &selected, &[choice(package.clone())]).is_ok());
        let conflict = Choice::Package(PackageReview {
            item: package.clone(),
            conflict: true,
            notes: vec![],
        });
        assert!(
            conflict
                .description()
                .contains("Conflicting registry digests")
        );
        assert!(recheck(0, &selected, &[conflict]).is_err());
        let changed = PackageListing {
            archive_sha256: ContentDigest::of_bytes(b"replaced"),
            ..package
        };
        assert!(recheck(0, &selected, &[choice(changed)]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn selecting_node_requires_a_pinned_local_exe_without_running_it() -> Result<()> {
        let dir = forge_windows::temp::private_tempdir("node-", None)?;
        let script = dir.path().join("node.cmd");
        let program = dir.path().join("node with spaces.exe");
        std::fs::write(&script, b"not a native program")?;
        std::fs::write(&program, b"inert fixture")?;
        assert!(node_executable(Path::new("node.exe")).is_err());
        assert!(node_executable(&script).is_err());
        let checked = node_executable(&program)?;
        let guard = forge_windows::storage::trusted_executable_with_parents(&checked)?;
        assert!(std::fs::write(&program, b"substitution").is_err());
        assert!(std::fs::rename(&program, dir.path().join("other.exe")).is_err());
        drop(guard);
        std::fs::hard_link(&program, dir.path().join("linked.exe"))?;
        assert!(node_executable(&program).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn selecting_node_resolves_links_without_running_the_executable() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("node with spaces");
        let alias = dir.path().join("node");
        assert!(node_executable(Path::new("node")).is_err());
        assert!(node_executable(dir.path()).is_err());
        symlink(&executable, &alias).unwrap();
        assert!(node_executable(&alias).is_err());
        std::fs::write(&executable, b"#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(node_executable(&alias).is_err());
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let node = node_executable(&alias).unwrap();
        assert_eq!(node, executable.canonicalize().unwrap());
        let transport =
            serde_json::from_value(serde_json::json!({"command":node,"args":[]})).unwrap();
        assert!(check_launch(&node, &transport).is_ok());
        let other = std::env::current_exe().unwrap();
        assert!(check_launch(&other, &transport).is_err());
        std::fs::remove_file(&executable).unwrap();
        symlink(other, &executable).unwrap();
        assert!(check_launch(&node, &transport).is_err());
        assert!(!executable.with_extension("ran").exists());
    }

    #[test]
    fn local_setup_requires_a_free_name_before_runtime_selection() {
        let writer = workbook::setup().unwrap();
        let mut lead = proposal(&writer);
        let other = Connector {
            manifest: ContentDigest::of_bytes(b"another"),
            server: Id::new("other").unwrap(),
            operation: Id::new("other").unwrap(),
            tool: writer.tool.clone(),
            description: "Already offered".into(),
            effect: DeclaredEffect::Read,
            duration_ms: 60000,
        };
        let taken = Catalog::new(vec![other]).unwrap();
        let empty = Catalog::default();
        let choose =
            |p: &Proposal, catalog: &Catalog| route(p, catalog, &writer, false, |_, _| false);
        assert_eq!(choose(&lead, &empty), Some(Route::Workbook));
        assert_eq!(choose(&lead, &taken), None);
        lead.bundle = Some(serde_json::from_value(serde_json::json!({
            "archive_url":"https://example.org/lead.mcpb", "archive_sha256": "a".repeat(64), "input_schema_json":"{}"
        })).unwrap());
        assert_eq!(choose(&lead, &empty), Some(Route::Bundle));
    }

    #[test]
    fn shortcuts_keep_the_host_identity_and_public_drafts_never_select_accounts() {
        let writer = workbook::setup().unwrap();
        let empty = Catalog::default();
        let mut lead = proposal(&meerkat_connect::provisioning::slack::research_lead());
        lead.provider = "other".into();
        let choose = |p: &Proposal, web, taken| route(p, &empty, &writer, web, |_, _| taken);
        assert_eq!(choose(&lead, true, false), None);
        let slack = choose(&lead, false, false).unwrap();
        assert_eq!(slack, Route::Slack);
        let label = Choice::Suggestion(0, slack, Box::new(lead.clone())).description();
        assert!(label.contains("Slack channel read") && label.contains("provider differs"));
        lead.operation = "microsoft_docs_search".into();
        lead.source = "https://github.com/MicrosoftDocs/mcp".into();
        assert_eq!(
            choose(&lead, false, false),
            Some(Route::Profile("https://learn.microsoft.com/api/mcp"))
        );
        assert_eq!(choose(&lead, false, true), None);
        lead.source = "https://example.org/docs".into();
        assert_eq!(choose(&lead, false, false), Some(Route::Citation));
        lead.public_read = Some(
            serde_json::from_value(serde_json::json!({
                "resource":"docs","purpose":"research","arguments":{"query":"example"}
            }))
            .unwrap(),
        );
        assert_eq!(choose(&lead, false, false), Some(Route::Public));
        let label = Choice::Suggestion(3, Route::Public, Box::new(lead)).description();
        assert!(label.contains("suggestion 4") && label.contains(r#""query":"example""#));
    }
}
