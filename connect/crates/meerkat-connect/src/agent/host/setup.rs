//! Guided selection of an untrusted discovery result. Only the existing
//! preparation handlers can publish an offer. Grant review stays separate.
use super::{Catalog, LocalSetup, Result, Session, Terminal, prepare, remote, slack};
use meerkat_connect::provisioning::{Id, proposal::Proposal, research::registry::Listing};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    Workbook,
    Slack,
    Bundle,
    Profile(&'static str),
    Public,
    Hosted,
}

#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Suggestion(usize, Route, Box<Proposal>),
    Registry(usize, Listing),
}

impl Choice {
    fn description(&self) -> String {
        match self {
            Self::Registry(_, item) => format!(
                "Public registry · {:?} version {:?} at {:?}",
                item.name, item.version, item.endpoint
            ),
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
                    Route::Hosted => "Hosted read (choose sign-in method)",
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
    node: bool,
    web_search: bool,
    occupied: impl FnOnce(&Id, &str) -> bool,
) -> Option<Route> {
    if writer.matches_proposal(proposal) {
        return (node && writer.available(catalog)).then_some(Route::Workbook);
    }
    if slack::suggestion(proposal) {
        let setup = meerkat_connect::provisioning::slack::research_lead();
        return (!web_search && setup.available(catalog)).then_some(Route::Slack);
    }
    if proposal.bundle.is_some() {
        return node.then_some(Route::Bundle);
    }
    if let Some(profile) = remote::profile(proposal) {
        let server = Id::new(profile.name()).ok()?;
        let tool = prepare::published_name(&server, profile.operation());
        return (!occupied(&server, &tool)).then_some(Route::Profile(profile.endpoint()));
    }
    Some(if proposal.public_read.is_some() {
        Route::Public
    } else {
        Route::Hosted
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
    item.endpoint != slack::ENDPOINT
}

impl Session<'_> {
    pub(super) fn setup_route(&self, proposal: &Proposal, catalog: &Catalog) -> Option<Route> {
        route(
            proposal,
            catalog,
            &self.writer,
            self.options.node.is_some(),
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
        for (i, item) in self.inbox.listings()?.into_iter().enumerate() {
            if public_listing(&item) {
                choices.push(Choice::Registry(i, item));
            }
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
        use Choice::{Registry, Suggestion};
        let action = match choice {
            Registry(i, _) => self.explore(terminal, Some(*i)).await?,
            Suggestion(_, Route::Workbook, _) => self.offer_recipe(terminal, "/workbook").await?,
            Suggestion(i, Route::Slack, _) => self.add_slack(*i, terminal).await?,
            Suggestion(i, Route::Bundle, _) => self.prepare(*i, terminal).await?,
            Suggestion(i, Route::Profile(_), _) => {
                self.add_http(*i, remote::Mode::Profile, terminal).await?
            }
            Suggestion(i, Route::Public, _) => {
                self.add_http(*i, remote::Mode::Public, terminal).await?
            }
            Suggestion(i, Route::Hosted, _) => {
                let mode = match terminal
                    .ask("Type public for no account or account for sign-in")
                    .await?
                    .as_str()
                {
                    "public" => remote::Mode::Public,
                    "account" => remote::Mode::Account,
                    _ => return Err("Cancelled".into()),
                };
                self.add_http(*i, mode, terminal).await?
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
            Choice::Registry(0, item.clone()),
        ];
        assert_eq!(selected("1", &menu), Some(0));
        assert_eq!(selected("2", &menu), Some(1));
        let changed = Listing {
            version: "2".into(),
            ..item
        };
        assert!(recheck(1, &menu[1], &menu).is_ok());
        assert!(recheck(1, &Choice::Registry(0, changed), &menu).is_err());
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
    fn local_setup_needs_node_and_a_free_name() {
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
        let choose = |p: &Proposal, catalog: &Catalog, node| {
            route(p, catalog, &writer, node, false, |_, _| false)
        };
        assert_eq!(choose(&lead, &empty, true), Some(Route::Workbook));
        assert_eq!(choose(&lead, &empty, false), None);
        assert_eq!(choose(&lead, &taken, true), None);
        lead.bundle = Some(serde_json::from_value(serde_json::json!({
            "archive_url":"https://example.org/lead.mcpb", "archive_sha256": "a".repeat(64), "input_schema_json":"{}"
        })).unwrap());
        assert_eq!(choose(&lead, &empty, true), Some(Route::Bundle));
        assert_eq!(choose(&lead, &empty, false), None);
    }

    #[test]
    fn shortcuts_keep_the_host_identity_and_public_drafts_never_select_accounts() {
        let writer = workbook::setup().unwrap();
        let empty = Catalog::default();
        let mut lead = proposal(&meerkat_connect::provisioning::slack::research_lead());
        lead.provider = "other".into();
        let choose = |p: &Proposal, web, taken| route(p, &empty, &writer, false, web, |_, _| taken);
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
        assert_eq!(choose(&lead, false, false), Some(Route::Hosted));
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
