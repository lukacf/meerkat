//! A host opt-in for one public question, independent of the selected team.
//! This stage has no route to the team, catalog, accounts or activation.
use super::{Result, draft::ask};
use meerkat_connect::provisioning::lead::ReadLead;
use meerkat_core::Config;
use std::io::BufRead;

mod agent;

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

// Only the terminal confirmation below constructs this request. Keep the
// approved model and search route bound to it across the stdio channel.
pub(super) struct ConfirmedNeed {
    need: String,
    settings: Settings,
}

impl Finder<'_> {
    pub(super) async fn query(&self, request: ConfirmedNeed) -> Result<ReadLead> {
        if &request.settings != self.settings {
            return Err("Finder settings changed. Confirm the request again.".into());
        }
        Ok(Box::pin(agent::suggest(self.config, self.settings, &request.need)).await?)
    }

    pub(super) fn find(&self, input: &mut impl BufRead) -> Result<Option<ReadLead>> {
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
    let mut need = ask(input, "What should a hosted MCP service read")?;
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
    match settings.search {
        Search::Core => eprintln!(
            "Web search is enabled. The search provider may also receive this information."
        ),
        Search::Exa => eprintln!(
            "Connect will first send this public description to Exa for one search and include its unverified excerpts in the model request. Model web search is off."
        ),
        Search::Off => eprintln!("Web search is off. The model may have outdated information."),
    }
    if ask(input, "Type find to ask Connect or press Enter to cancel")? != "find" {
        return Err("Search cancelled".into());
    }
    Ok(ConfirmedNeed {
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
    eprintln!(
        "The host has not followed the citation. Choose an independently verified endpoint. Press Enter to cancel."
    );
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
