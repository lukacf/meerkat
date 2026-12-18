//! Setup for a missing, operator-verified HTTP read. A proposal is a citation.
//! All route fields come from the trusted terminal, including the raw operation.
use super::{
    Candidate, HttpOffer, Result, Session, Terminal, offers,
    prepare::{self, AfterAcceptance},
};
use meerkat_connect::{
    fixed_http_read::PublicReadArguments,
    provisioning::{ContentDigest, Id, http::PublicInspection},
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

pub(super) enum Mode {
    Account,
    Public,
}

enum Service {
    Account { url: String, subject: String },
    Public(Box<PublicInspection>),
}

impl Session<'_> {
    pub(super) async fn add_http(
        &mut self,
        index: usize,
        mode: Mode,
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
        if self
            .candidates
            .iter()
            .any(|entry| entry.offer().server == server)
        {
            return Err("Choose an unused server name".into());
        }
        let operation = Id::new(terminal.ask("Verified read operation").await?)?;
        if operation.as_str() != proposal.operation {
            return Err("The requested operation differs from the verified read".into());
        }
        let service = match mode {
            Mode::Account => Service::Account {
                url: terminal.ask("Verified HTTP MCP endpoint").await?,
                subject: terminal.ask("Expected account subject").await?,
            },
            Mode::Public => {
                let url = terminal.ask("Verified public HTTPS MCP endpoint").await?;
                eprintln!(
                    "Inspect {url:?} for {operation}. This sends an MCP handshake and lists tools without an account."
                );
                if terminal.ask(&format!("Type inspect {server}")).await?
                    != format!("inspect {server}")
                {
                    return Err("Cancelled".into());
                }
                let inspection =
                    PublicInspection::inspect(server.clone(), url, operation.clone()).await?;
                eprintln!(
                    "Untrusted provider description   {:?} for {:?}",
                    inspection.provider_description(),
                    inspection.audience()
                );
                eprintln!(
                    "Untrusted input schema for {operation}   {:?}",
                    inspection.input_schema().to_string()
                );
                eprintln!(
                    "Confirm the operation is read-only and the fixed arguments define its entire scope."
                );
                Service::Public(Box::new(inspection))
            }
        };
        let resource = Id::new(terminal.ask("Resource ID").await?)?;
        let purpose = Id::new(terminal.ask("Purpose ID").await?)?;
        let description = terminal.ask("Public read description").await?;
        let arguments = selectors(terminal).await?;
        let tool = prepare::published_name(&server, operation.as_str());
        let route = match service {
            Service::Public(inspection) => {
                inspection.reviewed_read(tool, resource, purpose, description, arguments)?
            }
            Service::Account { url, subject } => {
                let bytes = toolkit_package::canonical_json(&json!({
                    "server":server,"operation":operation,"tool":tool,"url":url,"account":subject,
                    "resource":resource,"purpose":purpose,"description":description,
                    "public_arguments":arguments
                }))?;
                HttpOffer::reviewed(&bytes, &ContentDigest::of_bytes(&bytes))?
            }
        };
        let candidate = Candidate::Http(Arc::new(route));
        let next = offers(&self.candidates, Some(&candidate))?;
        candidate.describe()?;
        eprintln!(
            "Review SHA-256 {}. Accepting publishes the offer only. A separate grant is required.",
            candidate.offer().manifest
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
        let Some(read) = route.selected_read() else {
            eprintln!("This public read uses no account.");
            return Ok(false);
        };
        let name = &route.offer().server;
        if !logout {
            match self.accounts.status(read).await {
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
        self.accounts.logout(read).await?;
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
