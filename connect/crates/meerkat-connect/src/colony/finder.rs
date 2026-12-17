//! A host opt-in for one public question, independent of the selected team.
//! This stage has no route to the team, catalog, accounts or activation.
use super::{Result, draft::ask};
use meerkat_connect::provisioning::lead::ReadLead;
use meerkat_core::Config;
use std::io::BufRead;

mod agent;

#[derive(Clone, Copy)]
pub(super) struct Finder<'a> {
    pub model: &'a str,
    pub web_search: bool,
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

#[derive(Clone)]
pub(super) struct Settings {
    pub model: String,
    pub web_search: bool,
}

impl Finder<'_> {
    pub(super) async fn query(&self, need: &str) -> Result<ReadLead> {
        let prompt = ReadLead::prompt(need, self.web_search)
            .ok_or("Expected a public description of 1–256 bytes")?;
        let raw = Box::pin(agent::suggest(
            self.config,
            self.model,
            self.web_search,
            &prompt,
        ))
        .await?;
        ReadLead::parse(need,&raw).ok_or("No usable read suggestion. Try a more specific public description or use manual setup.".into())
    }

    pub(super) fn find(&self, input: &mut impl BufRead) -> Result<ReadLead> {
        let need = confirm(self.model, self.web_search, None, input)?;
        // The local operator holds the stdin lock while collecting a draft.
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(Box::pin(self.query(&need)))
        })
    }
}

pub(super) fn confirm(
    model: &str,
    web_search: bool,
    suggestion: Option<&str>,
    input: &mut impl BufRead,
) -> Result<String> {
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
    ReadLead::prompt(&need, web_search).ok_or("Expected a public description of 1–256 bytes")?;
    eprintln!(
        "Send {need:?} to model {:?}. This can incur provider charges.",
        model
    );
    if web_search {
        eprintln!("Web search is enabled. The search provider may also receive this information.");
    } else {
        eprintln!("Web search is off. The model may have outdated information.");
    }
    if ask(input, "Type find to ask Connect or press Enter to cancel")? != "find" {
        return Err("Search cancelled".into());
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
}
