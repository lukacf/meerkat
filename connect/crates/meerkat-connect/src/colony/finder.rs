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
    pub search: Search,
}

pub(super) struct Found {
    pub lead: ReadLead,
    pub inspection: Option<Box<PublicInspection>>,
}

// Only the terminal confirmation below constructs this request. Keep the
// approved model and search route bound to it across the stdio channel.
pub(super) struct ConfirmedNeed {
    inventory: Option<Box<PublicInventory>>,
    need: String,
    settings: Settings,
    approved_search: Search,
}

fn approve_search(settings: &Settings, listed: bool, answer: &str) -> Result<Search> {
    match answer {
        "find" => Ok(settings.search),
        "list-only" if listed && settings.search != Search::Off => Ok(Search::Off),
        _ => Err("Search cancelled".into()),
    }
}

impl Finder<'_> {
    pub(super) async fn query(&self, request: ConfirmedNeed) -> Result<Found> {
        if &request.settings != self.settings {
            return Err("Finder settings changed. Confirm the request again.".into());
        }
        let effective = Settings {
            search: request.approved_search,
            ..request.settings
        };
        let lead = Box::pin(agent::suggest(
            self.config,
            &effective,
            &request.need,
            request.inventory.as_deref(),
        ))
        .await?;
        let inspection = if let Some(inventory) = request.inventory {
            Some(Box::new(inventory.select(Id::new(&lead.operation)?)?))
        } else {
            None
        };
        Ok(Found { lead, inspection })
    }

    pub(super) fn find(&self, input: &mut impl BufRead) -> Result<Option<Found>> {
        let request = confirm(self.settings, None, input)?;
        // The local operator holds the stdin lock while collecting a draft.
        let result = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(Box::pin(self.query(request)))
        });
        match result {
            Ok(lead) => Ok(Some(lead)),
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
    let mut need = ask(input, "What should a hosted MCP service read")?;
    let inventory = if need == "/explore" {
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
    if inventory.is_some() {
        eprintln!(
            "Share endpoint and listed names with Finder. No schemas, descriptions or account data will be sent."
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
        approved_search,
        inventory,
        need,
        settings: settings.clone(),
    })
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
    fn model_selection_stays_in_the_terminal() {
        assert!(model_id("provider/model-1.2").is_ok());
        for bad in ["", "-a", "a b", "a\nb", "a\u{202e}", &"a".repeat(257)] {
            assert!(model_id(bad).is_err());
        }
    }

    #[test]
    fn list_only_requires_an_inventory_and_never_changes_host_defaults() {
        for search in [Search::Core, Search::Exa, Search::Off] {
            let settings = Settings {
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

    #[tokio::test]
    async fn exa_needs_explicit_consent_for_the_selected_description_and_route() {
        let settings = Settings {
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
