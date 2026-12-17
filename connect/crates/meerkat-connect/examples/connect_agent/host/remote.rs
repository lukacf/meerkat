//! Setup for a missing, operator-verified HTTP read. A proposal is a citation.
//! All route fields come from the trusted terminal, including the raw operation.
use super::{
    Candidate, HttpOffer, Result, Session, Terminal, offers,
    prepare::{self, AfterAcceptance},
};
use meerkat_connect::{
    fixed_http_read::PublicReadArguments,
    provisioning::{ContentDigest, Id},
};
use serde_json::{Map, Value, json};
use std::sync::Arc;

fn argument(line: &str) -> Result<(String, Value)> {
    let (key, text) = line.split_once('=').ok_or("Expected name=value")?;
    let (key, value) = if let Some(key) = key.strip_suffix(':') {
        let typed: Value =
            serde_json::from_str(text).map_err(|_| "Expected a boolean or unsigned integer")?;
        if !(typed.is_boolean() || typed.is_u64()) {
            return Err("Expected a boolean or unsigned integer".into());
        }
        (key, typed)
    } else {
        (key, Value::String(text.into()))
    };
    Ok((key.into(), value))
}

async fn selectors(terminal: &Terminal) -> Result<PublicReadArguments> {
    eprintln!(
        "These fixed arguments will be visible to the model. Use name=value for an identifier or name:=value for a boolean or number. Enter an empty line to finish."
    );
    let mut fields = Map::new();
    loop {
        let line = terminal.ask("Public argument").await?;
        if line.is_empty() {
            break;
        }
        let (key, value) = argument(&line)?;
        if fields.insert(key, value).is_some() {
            return Err("Duplicate public argument".into());
        }
        serde_json::from_value::<PublicReadArguments>(Value::Object(fields.clone()))
            .map_err(|_| "Invalid public argument")?;
    }
    Ok(serde_json::from_value(Value::Object(fields))?)
}

impl Session<'_> {
    pub(super) async fn add_http(
        &mut self,
        index: usize,
        terminal: &Terminal,
    ) -> Result<AfterAcceptance> {
        let proposals = self.inbox.proposals()?;
        let proposal = proposals.get(index).ok_or("Unknown suggestion")?;
        if proposal.bundle.is_some() {
            return Err("Use a separate hosted-service suggestion for this read".into());
        }
        eprintln!(
            "Unverified suggestion from the agent   {:?} for {:?} via {:?}\nEvidence {:?}   {:?}",
            proposal.provider,
            proposal.need,
            proposal.operation,
            proposal.source,
            proposal.rationale
        );
        eprintln!(
            "Check the provider, endpoint, operation and read-only effect independently. Never enter credentials. The model receives the server name, operation, description and arguments."
        );
        let server = Id::new(terminal.ask("Server name").await?)?;
        let operation = Id::new(terminal.ask("Verified read operation").await?)?;
        if operation.as_str() != proposal.operation {
            return Err("The requested operation differs from the verified read".into());
        }
        let url = terminal.ask("Verified HTTP MCP endpoint").await?;
        let account = terminal.ask("Expected account subject").await?;
        let resource = Id::new(terminal.ask("Resource ID").await?)?;
        let purpose = Id::new(terminal.ask("Purpose ID").await?)?;
        let description = terminal.ask("Public read description").await?;
        let arguments = selectors(terminal).await?;
        let tool = prepare::published_name(&server, operation.as_str());
        let bytes = toolkit_package::canonical_json(&json!({
            "server":server,"operation":operation,"tool":tool,"url":url,"account":account,
            "resource":resource,"purpose":purpose,"description":description,
            "public_arguments":arguments
        }))?;
        let pin = ContentDigest::of_bytes(&bytes);
        let candidate = Candidate::Http(Arc::new(HttpOffer::reviewed(&bytes, &pin)?));
        let next = offers(&self.candidates, Some(&candidate))?;
        candidate.describe()?;
        eprintln!(
            "Review SHA-256 {pin}. Accepting publishes this candidate to the agent. It does not sign in, connect or approve access."
        );
        let action = prepare::acceptance(terminal, &server).await?;
        self.publish(candidate, next)?;
        eprintln!(
            "Candidate {} is available for discovery.",
            self.candidates.len()
        );
        Ok(action)
    }

    /// End this disposable session after local sign-out, including if we
    /// cannot confirm the outcome. Do not reuse an existing connection.
    pub(super) async fn account(
        &self,
        index: usize,
        logout: bool,
        terminal: &Terminal,
    ) -> Result<bool> {
        let Some(Candidate::Http(route)) = self.candidates.get(index) else {
            eprintln!("Select an HTTP candidate from /list.");
            return Ok(false);
        };
        let name = &route.offer().server;
        if !logout {
            match self.accounts.status(route.read()).await {
                Ok(phase) => eprintln!(
                    "{name} account status   {phase:?}. Access requires a separate grant."
                ),
                Err(error) => eprintln!("{:?}", error.to_string()),
            }
            return Ok(false);
        }
        eprintln!(
            "Sign out locally from {name} and stop this session including all its tools. Provider permissions are unchanged."
        );
        if terminal.ask(&format!("Type logout {name}")).await? != format!("logout {name}") {
            eprintln!("Sign-out cancelled.");
            return Ok(false);
        }
        self.accounts.logout(route.read()).await?;
        eprintln!("Signed out locally. Closing session.");
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_selector_types_are_explicit() {
        assert_eq!(argument("channel=123").unwrap().1, json!("123"));
        assert_eq!(argument("limit:=123").unwrap().1, json!(123));
        assert_eq!(argument("new:=true").unwrap().1, json!(true));
        for value in [
            "id:=null",
            "id:=[]",
            "id:=-1",
            "id:=1.0",
            "id:=\"abc\"",
            "missing",
        ] {
            assert!(argument(value).is_err());
        }
    }
}
