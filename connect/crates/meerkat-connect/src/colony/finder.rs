//! A host opt-in for one public question, independent of the selected team.
//! This stage has no route to the team, catalog, accounts or activation.
use super::{Result, draft::ask};
use meerkat_connect::provisioning::{
    Id,
    http::{PublicInspection, PublicInventory},
    lead::ReadLead,
};
use meerkat_core::Config;
use std::io::BufRead;

mod agent;
#[cfg(any(unix, windows))]
pub(super) use agent::Discovery;
pub(super) use agent::check_host;

#[derive(Clone, Copy)]
pub(super) struct Finder<'a> {
    pub settings: &'a Settings,
    pub config: &'a Config,
}

pub(super) fn model_id(value: &str) -> std::result::Result<String, &'static str> {
    if value.is_empty()
        || value.len() > 256
        || value.starts_with('-')
        || value.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || (!matches!(c, '\'' | '"' | '\\') && c.escape_debug().count() != 1)
        })
    {
        Err("Use one visible model ID without whitespace, up to 256 UTF-8 bytes")
    } else {
        Ok(value.to_owned())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Search {
    Off,
    Core,
    Exa,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Settings {
    pub model: String,
    // Browser requests use the reviewed profile's exact provider. An
    // operator-supplied terminal model still uses Core's normal resolution.
    pub provider: Option<meerkat_core::Provider>,
    pub search: Search,
}

pub(super) struct Found {
    pub lead: ReadLead,
    pub inspection: Option<Box<PublicInspection>>,
}

// Only the local operator can confirm a public question. Keep the
// approved model and search route bound to it across the stdio channel.
pub(super) struct ConfirmedNeed {
    need: String,
    settings: Settings,
    task: Task,
}

impl ConfirmedNeed {
    pub(super) fn description(&self) -> &str {
        &self.need
    }
}

pub(super) enum Answer {
    Keywords(Vec<String>),
    Read(Box<Found>),
}

impl Answer {
    fn into_read(self) -> Result<Found> {
        match self {
            Self::Read(found) => Ok(*found),
            Self::Keywords(_) => Err("Expected a read suggestion".into()),
        }
    }
}

enum Task {
    Keywords,
    Select {
        inventory: Option<Box<PublicInventory>>,
        approved_search: Search,
    },
    Arguments(Box<Found>),
}

fn approve_search(settings: &Settings, listed: bool, answer: &str) -> Result<Search> {
    match answer {
        "find" => Ok(settings.search),
        "list-only" if listed && settings.search != Search::Off => Ok(Search::Off),
        _ => Err("Search cancelled".into()),
    }
}

impl Finder<'_> {
    /// For one browser-confirmed public question. This cannot share an
    /// inventory or schema, submit a registry request or authorize a read.
    #[cfg(any(unix, windows))]
    pub(super) async fn ask_public(&self, need: String, keywords: bool) -> Result<Answer> {
        ReadLead::prompt(&need, self.settings.search == Search::Core)
            .ok_or("Expected a public description of 1–256 bytes")?;
        let task = if keywords {
            Task::Keywords
        } else {
            Task::Select {
                inventory: None,
                approved_search: self.settings.search,
            }
        };
        self.query(ConfirmedNeed {
            need,
            settings: self.settings.clone(),
            task,
        })
        .await
    }

    /// The server supplied the list. The model may recommend a name but
    /// cannot inspect it, choose an endpoint or request additional tools.
    #[cfg(any(unix, windows))]
    pub(super) async fn suggest_listed(
        &self,
        need: &str,
        inventory: &PublicInventory,
    ) -> Result<ReadLead> {
        if self.settings.search != Search::Off {
            return Err("Listing assistance requires search to be off.".into());
        }
        let lead = Box::pin(agent::suggest(
            self.config,
            self.settings,
            need,
            Some(inventory),
        ))
        .await?;
        if !inventory.operations().contains(&lead.operation) {
            return Err("The suggested operation was not listed.".into());
        }
        Ok(lead)
    }

    /// Draft from one inspected definition in a fresh tool-free session.
    /// Terminal and browser both check the answer before offering it.
    pub(super) async fn draft_checked(
        &self,
        need: &str,
        operation: &str,
        inspection: &PublicInspection,
    ) -> Result<meerkat_connect::fixed_http_read::PublicReadArguments> {
        let args = self
            .draft_values(need, operation, inspection.input_schema())
            .await?;
        inspection.check_arguments(&args)?;
        if args.is_empty() {
            return Err("No selectors drafted. Enter {} manually for an unfiltered read.".into());
        }
        Ok(args)
    }

    pub(super) async fn draft_values(
        &self,
        need: &str,
        operation: &str,
        schema: &serde_json::Value,
    ) -> Result<meerkat_connect::fixed_http_read::PublicReadArguments> {
        Ok(Box::pin(agent::draft(
            self.config,
            self.settings,
            operation,
            schema,
            need,
        ))
        .await?)
    }

    pub(super) async fn query(&self, request: ConfirmedNeed) -> Result<Answer> {
        if &request.settings != self.settings {
            return Err("Finder settings changed. Confirm the request again.".into());
        }
        let (inventory, approved_search) = match request.task {
            Task::Keywords => {
                let terms =
                    Box::pin(agent::keywords(self.config, self.settings, &request.need)).await?;
                return Ok(Answer::Keywords(terms));
            }
            Task::Select {
                inventory,
                approved_search,
            } => (inventory, approved_search),
            Task::Arguments(mut found) => {
                let inspection = found
                    .inspection
                    .as_ref()
                    .ok_or("Missing inspected definition")?;
                found.lead.public_arguments =
                    Box::pin(self.draft_checked(&request.need, &found.lead.operation, inspection))
                        .await?;
                return Ok(Answer::Read(found));
            }
        };
        let effective = Settings {
            search: approved_search,
            ..request.settings
        };
        let lead = Box::pin(agent::suggest(
            self.config,
            &effective,
            &request.need,
            inventory.as_deref(),
        ))
        .await?;
        let inspection = if let Some(inventory) = inventory {
            Some(Box::new(inventory.select(Id::new(&lead.operation)?)?))
        } else {
            None
        };
        Ok(Answer::Read(Box::new(Found { lead, inspection })))
    }

    pub(super) fn find(&self, input: &mut impl BufRead) -> Result<Option<Found>> {
        let request = confirm(self.settings, None, input)?;
        // The local operator holds the stdin lock while collecting a draft.
        let run = |request| {
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(Box::pin(self.query(request)))
            })
        };
        let original = request.need.clone();
        match run(request) {
            // Only the first model failure can return to local setup. Any
            // cancellation during review must stop consuming startup input.
            Ok(found) => review(input, self.settings, original, found, run).map(Some),
            Err(error) => {
                eprintln!("Finder stopped. {error}");
                Ok(None)
            }
        }
    }
}

pub(super) fn confirm(
    settings: &Settings,
    suggestion: Option<&str>,
    input: &mut impl BufRead,
) -> Result<ConfirmedNeed> {
    model_id(&settings.model)?;
    eprintln!(
        "Enter only public service terms and fixed public selectors. Keep team details, credentials and account IDs out of this request."
    );
    if let Some(text) = suggestion {
        eprintln!(
            "Untrusted member suggestion   {text:?}\nType suggested to select it, or enter your own description."
        );
    }
    eprintln!(
        "Type /explore to choose from the operations of a public MCP server before asking Finder."
    );
    eprintln!("Type /discover to have Finder suggest public registry keywords from the need.");
    let mut need = ask(input, "What should a hosted MCP service read")?;
    let discover = need == "/discover";
    let inventory = if discover {
        need = ask(input, "Public need for registry discovery")?;
        None
    } else if need == "/explore" {
        let listing = super::draft::explore(input)?;
        need = ask(input, "Public need for this server")?;
        Some(Box::new(listing))
    } else {
        None
    };
    if need == "suggested" {
        need = suggestion
            .ok_or("No current suggestion for this member and read")?
            .to_owned();
    }
    ReadLead::prompt(&need, settings.search == Search::Core)
        .ok_or("Expected a public description of 1–256 bytes")?;
    eprintln!(
        "Send {need:?} to model {:?}. This can incur provider charges.",
        settings.model
    );
    if discover {
        eprintln!(
            "Finder will suggest up to three keywords without tools or web search. No directory query until you approve a keyword."
        );
        if ask(
            input,
            "Type keywords to request suggestions or press Enter to cancel",
        )? != "keywords"
        {
            return Err("Keyword suggestions cancelled".into());
        }
        return Ok(ConfirmedNeed {
            need,
            settings: settings.clone(),
            task: Task::Keywords,
        });
    }
    confirm_selection(input, settings, need, inventory)
}

fn confirm_selection(
    input: &mut impl BufRead,
    settings: &Settings,
    need: String,
    inventory: Option<Box<PublicInventory>>,
) -> Result<ConfirmedNeed> {
    if inventory.is_some() {
        eprintln!(
            "Share endpoint and listed names with Finder. This selection sends no schemas, descriptions or account data."
        );
    }
    match settings.search {
        Search::Core => eprintln!(
            "Web search is enabled. The search provider may also receive this information."
        ),
        Search::Exa => eprintln!(
            "Connect will first send this public description to Exa for one search and include its unverified excerpts in the model request. Model web search is off."
        ),
        Search::Off => eprintln!("Web search is off. The model may have outdated information."),
    }
    if inventory.is_some() && settings.search != Search::Off {
        eprintln!(
            "Type list-only instead to send the need, endpoint and names to the model without web search for this request."
        );
    }
    let answer = ask(input, "Type find to ask Connect or press Enter to cancel")?;
    let approved_search = approve_search(settings, inventory.is_some(), &answer)?;
    if approved_search != settings.search {
        eprintln!("Finder will use the listing with web search off.");
    }
    Ok(ConfirmedNeed {
        task: Task::Select {
            approved_search,
            inventory,
        },
        need,
        settings: settings.clone(),
    })
}

// Use the same inspection for the initial suggestion, optional argument
// draft and final scope check. Never give Finder a second choice of service.
pub(super) fn review(
    input: &mut impl BufRead,
    settings: &Settings,
    original: String,
    answer: Answer,
    mut run: impl FnMut(ConfirmedNeed) -> Result<Answer>,
) -> Result<Found> {
    let found = match answer {
        Answer::Read(found) => *found,
        Answer::Keywords(terms) => {
            let inventory = super::draft::discover(input, &terms)?;
            eprintln!(
                "Send {original:?} to model {:?} for operation selection. Model charges apply.",
                settings.model
            );
            let request =
                confirm_selection(input, settings, original.clone(), Some(Box::new(inventory)))?;
            run(request)?.into_read()?
        }
    };
    let Some(inspection) = &found.inspection else {
        return Ok(found);
    };
    describe(&found.lead)?;
    eprintln!(
        "Selected {:?} at {:?}.",
        found.lead.operation,
        inspection.endpoint()
    );
    super::draft::show_inspection(inspection);
    if found.lead.public_arguments.is_empty() {
        eprintln!(
            "No selectors proposed. Ask for a draft, or enter exact JSON after read, including {{}} for no arguments."
        );
    } else if inspection
        .check_arguments(&found.lead.public_arguments)
        .is_err()
    {
        eprintln!(
            "The proposed arguments do not match the live schema. Ask for a draft or correct them manually after read."
        );
    }
    eprintln!("Type draft for help preparing arguments from this operation's input schema.");
    let question = "Type read to confirm this operation is read-only or press Enter to cancel";
    match ask(input, question)?.as_str() {
        "read" => Ok(found),
        "draft" => {
            let need = confirm_schema(input, &settings.model, &original)?;
            let revised = run(ConfirmedNeed {
                need,
                settings: settings.clone(),
                task: Task::Arguments(Box::new(found)),
            })?
            .into_read()?;
            eprintln!(
                "Schema-checked draft for {:?}   {}",
                revised.lead.operation,
                serde_json::to_string(&revised.lead.public_arguments)?
            );
            if ask(input, question)? != "read" {
                return Err("Read selection cancelled".into());
            }
            Ok(revised)
        }
        _ => Err("Read selection cancelled".into()),
    }
}

fn confirm_schema(input: &mut impl BufRead, model: &str, original: &str) -> Result<String> {
    eprintln!(
        "Keep selectors public. No credentials, account identifiers or team details. Original description   {original:?}"
    );
    let answer = ask(
        input,
        "Type same for the original description or enter the exact public selectors",
    )?;
    let need = if answer == "same" {
        original.to_owned()
    } else {
        answer
    };
    if need.len() > 256 {
        return Err("Expected public selectors of 1–256 bytes".into());
    }
    eprintln!(
        "Send {need:?}, the selected operation name and its displayed input schema to {model:?} in a fresh session. Check the schema for sensitive data. Web search is off. Model charges apply."
    );
    if ask(
        input,
        "Type share-schema for one draft or press Enter to cancel",
    )? != "share-schema"
    {
        return Err("Draft cancelled".into());
    }
    Ok(need)
}

pub(super) fn describe(lead: &ReadLead) -> Result<()> {
    eprintln!(
        "Unverified suggestion from Connect. Check the documentation and read-only scope independently."
    );
    eprintln!(
        "Provider {:?}\nCitation {:?}\nReason {:?}\nOperation {:?}\nPublic arguments {}",
        lead.provider,
        lead.source,
        lead.rationale,
        lead.operation,
        serde_json::to_string(&lead.public_arguments)?
    );
    eprintln!("The host has not followed the citation. Press Enter to cancel.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_selection_requires_a_single_visible_id() {
        assert!(model_id("provider/model-1.2").is_ok());
        for bad in ["", "-a", "a b", "a\nb", "a\u{202e}", &"a".repeat(257)] {
            assert!(model_id(bad).is_err());
        }
    }

    #[tokio::test]
    async fn keyword_request_does_not_consent_to_search_or_follow_a_changed_route() {
        let settings = Settings {
            provider: None,
            model: "provider/model".into(),
            search: Search::Exa,
        };
        for row in [
            "/discover\nsuggested\nkeywords\n",
            "/discover\ncalendar\nfind\n",
            "/discover\ncalendar\nsearch\n",
            "/discover\ncalendar\nkeywords",
            "/discover\ncalendar\n\n",
            &format!("/discover\n{}\nkeywords\n", "x".repeat(257)),
        ] {
            assert!(confirm(&settings, None, &mut row.as_bytes()).is_err());
        }
        let mut input = "/discover\nsuggested\nkeywords\nnext\n".as_bytes();
        let request = confirm(&settings, Some("public calendar"), &mut input).unwrap();
        assert_eq!(input, b"next\n");
        assert!(matches!(request.task, Task::Keywords));
        assert_eq!(request.description(), "public calendar");
        let changed = Settings {
            model: "different".into(),
            ..settings
        };
        let finder = Finder {
            settings: &changed,
            config: &Config::default(),
        };
        assert!(
            matches!(finder.query(request).await, Err(e) if e.to_string().contains("settings changed"))
        );
    }

    #[test]
    fn list_only_requires_an_inventory_and_never_changes_host_defaults() {
        for search in [Search::Core, Search::Exa, Search::Off] {
            let settings = Settings {
                provider: None,
                model: "provider/model".into(),
                search,
            };
            assert!(approve_search(&settings, false, "list-only").is_err());
            assert!(approve_search(&settings, true, "yes").is_err());
            let choice = approve_search(&settings, true, "list-only");
            if search == Search::Off {
                assert!(choice.is_err());
            } else {
                assert!(choice.unwrap() == Search::Off);
            }
            for listed in [true, false] {
                assert!(approve_search(&settings, listed, "find").unwrap() == search);
            }
        }
    }

    #[test]
    fn schema_sharing_needs_separate_consent_for_the_public_selectors() {
        let confirm = |row: &str| confirm_schema(&mut row.as_bytes(), "provider/model", "original");
        assert_eq!(confirm("same\nshare-schema\n").unwrap(), "original");
        assert_eq!(confirm("new value\nshare-schema\n").unwrap(), "new value");
        for bad in [
            "same\n",
            "same\nshare-schema",
            "same\nfind\n",
            "same\nread\n",
            "same\n\n",
            "same\nuse\n",
            &format!("{}\nshare-schema\n", "x".repeat(257)),
        ] {
            assert!(confirm(bad).is_err());
        }
    }

    #[tokio::test]
    async fn exa_needs_explicit_consent_for_the_selected_description_and_route() {
        let settings = Settings {
            provider: None,
            model: "provider/model".into(),
            search: Search::Exa,
        };
        for input in [
            "calendar\n",
            "calendar\nyes\n",
            "calendar\nfind",
            "suggested\n\n",
        ] {
            assert!(confirm(&settings, Some("public dates"), &mut input.as_bytes()).is_err());
        }
        let request = confirm(
            &settings,
            Some("public dates"),
            &mut b"suggested\nfind\n".as_slice(),
        )
        .unwrap();
        assert_eq!(request.need, "public dates");
        let changed = Settings {
            search: Search::Core,
            ..settings
        };
        let finder = Finder {
            settings: &changed,
            config: &Config::default(),
        };
        assert!(
            matches!(finder.query(request).await, Err(e) if e.to_string().contains("settings changed"))
        );
    }
}
