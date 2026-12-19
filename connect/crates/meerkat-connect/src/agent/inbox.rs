//! Untrusted suggestions live only for the lifetime of this agent session.

use async_trait::async_trait;
use meerkat_connect::provisioning::lead::HostedLead;
use meerkat_connect::provisioning::proposal::{
    Proposal, ProposalError, ProposalSink, PublicServerSink,
};
use meerkat_connect::provisioning::research::{
    exa::Exa,
    publisher::PublisherReference,
    registry::{Listing, PackageListing, Registry},
};
use meerkat_core::{RunId, SessionId};
use std::sync::{Arc, Mutex};

pub(super) mod recommend;

const CAPACITY: usize = 32;

#[derive(PartialEq)]
enum Suggestion {
    Connector(Box<Proposal>),
    Server(String, HostedLead),
    Registry(Listing, String, String),
    Package(PackageListing, String, String),
}

struct Entry {
    run: RunId,
    call: String,
    suggestion: Suggestion,
    observation: Option<String>,
}

impl Entry {
    // Server leads have separate numbering and no operation to corroborate.
    fn proposal(&self) -> Option<(&Proposal, Option<&str>)> {
        match &self.suggestion {
            Suggestion::Connector(proposal) => Some((proposal, self.observation.as_deref())),
            Suggestion::Server(..) | Suggestion::Registry(..) | Suggestion::Package(..) => None,
        }
    }
}

pub(super) struct Inbox {
    session: SessionId,
    search: Option<Arc<Exa>>,
    registry: Option<Arc<Registry>>,
    publisher: Option<Arc<PublisherReference>>,
    entries: Mutex<Vec<Entry>>,
}

impl Inbox {
    #[cfg(test)]
    pub(super) fn new(id: SessionId, search: Option<Arc<Exa>>) -> Self {
        Self::with_registry(id, search, None, None)
    }
    pub(super) fn with_registry(
        id: SessionId,
        search: Option<Arc<Exa>>,
        registry: Option<Arc<Registry>>,
        publisher: Option<Arc<PublisherReference>>,
    ) -> Self {
        Self {
            session: id,
            search,
            registry,
            publisher,
            entries: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn finish_search(&self) {
        if let Some(search) = &self.search {
            search.finish();
        }
        if let Some(registry) = &self.registry {
            registry.finish();
        }
    }

    pub(super) fn listings(&self) -> super::Result<Vec<Listing>> {
        Ok(self
            .registry
            .as_deref()
            .map(Registry::listings)
            .transpose()?
            .unwrap_or_default())
    }

    pub(super) fn packages(&self) -> super::Result<Vec<PackageListing>> {
        Ok(self
            .registry
            .as_deref()
            .map(Registry::packages)
            .transpose()?
            .unwrap_or_default())
    }

    pub(super) fn observation(&self, index: usize) -> super::Result<Option<String>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        let (_, observation) = entries
            .iter()
            .filter_map(Entry::proposal)
            .nth(index)
            .ok_or("Unknown suggestion")?;
        Ok(observation.map(str::to_owned))
    }

    pub(super) fn software_proposal(&self, index: usize) -> super::Result<Proposal> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        let (proposal, _) = entries
            .iter()
            .filter_map(Entry::proposal)
            .nth(index)
            .ok_or("Unknown suggestion")?;
        if proposal.public_read.is_some() {
            return Err(format!(
                "This draft is for a public read. Use /public {} to review it",
                index + 1
            )
            .into());
        }
        Ok(proposal.clone())
    }

    pub(super) fn proposals(&self) -> super::Result<Vec<Proposal>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(entries
            .iter()
            .filter_map(Entry::proposal)
            .map(|(proposal, _)| proposal.clone())
            .collect())
    }

    pub(super) fn servers(&self) -> super::Result<Vec<(String, HostedLead)>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(entries
            .iter()
            .filter_map(|entry| match &entry.suggestion {
                Suggestion::Server(need, lead) => Some((need.clone(), lead.clone())),
                Suggestion::Connector(_) | Suggestion::Registry(..) | Suggestion::Package(..) => {
                    None
                }
            })
            .collect())
    }

    fn record(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        suggestion: Suggestion,
    ) -> Result<(), ProposalError> {
        if session != &self.session {
            return Err(ProposalError::Refused);
        }
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| ProposalError::OutcomeUnknown)?;
        // A replay can still confirm receipt when the inbox is full.
        if let Some(existing) = entries.iter().find(|e| &e.run == run && e.call == call_id) {
            return if existing.suggestion == suggestion {
                Ok(())
            } else {
                Err(ProposalError::Refused)
            };
        }
        if entries.len() >= CAPACITY {
            return Err(ProposalError::Refused);
        }
        // Later searches and replays must not change the original evidence.
        let observation = match &suggestion {
            Suggestion::Connector(proposal) => self.evidence(proposal)?,
            Suggestion::Server(..) | Suggestion::Registry(..) | Suggestion::Package(..) => None,
        };
        if self.publisher.is_some() && observation.is_some() {
            eprintln!(
                "Recording suggestion {} with the direct publisher reference.",
                entries.iter().filter_map(Entry::proposal).count() + 1
            );
        }
        entries.push(Entry {
            run: run.clone(),
            call: call_id.to_owned(),
            suggestion,
            observation,
        });
        Ok(())
    }

    fn evidence(&self, proposal: &Proposal) -> Result<Option<String>, ProposalError> {
        Ok(self
            .search
            .as_ref()
            .map(|s| s.observation(&proposal.source, &proposal.operation))
            .transpose()
            .map_err(|_| ProposalError::Refused)?
            .or_else(|| {
                let reference = self.publisher.as_ref()?;
                if !meerkat_connect::provisioning::slack::suggestion(proposal)
                    || !proposal.provider.eq_ignore_ascii_case("slack")
                {
                    return None;
                }
                reference.receipt(&proposal.source, &proposal.operation)
            }))
    }
}

#[async_trait]
impl ProposalSink for Inbox {
    fn review_reference(&self, proposal: &Proposal) -> Option<&'static str> {
        if self.search.is_none() && self.publisher.is_none() {
            return None;
        }
        meerkat_connect::provisioning::slack::review_reference(proposal)
    }

    async fn submit(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        proposal: Proposal,
    ) -> Result<(), ProposalError> {
        self.record(
            session,
            run,
            call_id,
            Suggestion::Connector(Box::new(proposal)),
        )
    }
}

#[async_trait]
impl PublicServerSink for Inbox {
    async fn submit_server(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        need: String,
        lead: HostedLead,
    ) -> Result<(), ProposalError> {
        if meerkat_connect::provisioning::slack::requires_registration(lead.endpoint()) {
            return Err(ProposalError::Refused);
        }
        self.record(session, run, call_id, Suggestion::Server(need, lead))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(operation: &str) -> Proposal {
        Proposal {
            public_read: None,
            bundle: None,
            need: "Issue tracking".into(),
            provider: "Example".into(),
            source: "https://example.org/releases".into(),
            operation: operation.into(),
            rationale: "Summarize the current sprint.".into(),
        }
    }

    const NEED: &str = "Public calendar";
    const ENDPOINT: &str = "https://calendar.example.org/mcp";

    fn server(endpoint: &str) -> HostedLead {
        HostedLead::parse(
            NEED,
            &serde_json::json!({
                "provider": "Calendar",
                "source": "https://calendar.example.org/docs",
                "rationale": "Check holidays",
                "keywords": ["calendar"],
                "endpoint": endpoint
            })
            .to_string(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn server_replays_require_the_same_session_kind_need_and_lead() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), None);
        let run = RunId::new();
        for _ in 0..2 {
            inbox
                .submit_server(&session, &run, "a", NEED.into(), server(ENDPOINT))
                .await
                .unwrap();
        }
        for (id, need, address) in [
            (SessionId::new(), NEED, ENDPOINT),
            (session.clone(), "Other calendar", ENDPOINT),
            (session.clone(), NEED, "https://calendar.example.org/other"),
        ] {
            assert_eq!(
                inbox
                    .submit_server(&id, &run, "a", need.into(), server(address))
                    .await,
                Err(ProposalError::Refused)
            );
        }
        assert_eq!(
            inbox.submit(&session, &run, "a", proposal("read")).await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit(&session, &run, "b", proposal("list"))
            .await
            .unwrap();
        assert_eq!(
            inbox
                .submit_server(&session, &run, "b", NEED.into(), server(ENDPOINT))
                .await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit_server(&session, &RunId::new(), "a", NEED.into(), server(ENDPOINT))
            .await
            .unwrap();
        assert_eq!(
            inbox.servers().unwrap(),
            vec![(NEED.to_owned(), server(ENDPOINT)); 2]
        );
        assert_eq!(inbox.proposals().unwrap(), [proposal("list")]);
    }

    #[tokio::test]
    async fn server_leads_do_not_renumber_connectors_or_their_evidence() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), Some(Arc::new(Exa::default())));
        let run = RunId::new();
        let other = server("https://calendar.example.org/other");
        inbox
            .submit_server(&session, &run, "a", NEED.into(), server(ENDPOINT))
            .await
            .unwrap();
        assert!(inbox.software_proposal(0).is_err());
        assert!(inbox.observation(0).is_err());
        inbox
            .submit(&session, &run, "b", proposal("read"))
            .await
            .unwrap();
        inbox
            .submit_server(&session, &run, "c", NEED.into(), other.clone())
            .await
            .unwrap();
        inbox
            .submit(&session, &run, "d", proposal("list"))
            .await
            .unwrap();
        assert_eq!(
            inbox.servers().unwrap(),
            [
                (NEED.to_owned(), server(ENDPOINT)),
                (NEED.to_owned(), other)
            ]
        );
        assert_eq!(
            inbox.proposals().unwrap(),
            [proposal("read"), proposal("list")]
        );
        for (index, operation) in ["read", "list"].into_iter().enumerate() {
            assert_eq!(inbox.software_proposal(index).unwrap(), proposal(operation));
            assert!(
                inbox
                    .observation(index)
                    .unwrap()
                    .unwrap()
                    .contains("Citation absent")
            );
        }
        assert!(inbox.software_proposal(2).is_err());
        assert!(inbox.observation(2).is_err());
    }

    #[tokio::test]
    async fn server_leads_share_capacity_but_never_accept_the_slack_endpoint() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), None);
        let run = RunId::new();
        assert_eq!(
            inbox
                .submit_server(
                    &session,
                    &run,
                    "a",
                    NEED.into(),
                    server(meerkat_connect::provisioning::slack::ENDPOINT)
                )
                .await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit_server(&session, &run, "a", NEED.into(), server(ENDPOINT))
            .await
            .unwrap();
        for i in 1..CAPACITY {
            inbox
                .submit(&session, &run, &i.to_string(), proposal("read"))
                .await
                .unwrap();
        }
        assert_eq!(
            inbox
                .submit_server(&session, &run, "extra", NEED.into(), server(ENDPOINT))
                .await,
            Err(ProposalError::Refused)
        );
        assert_eq!(
            inbox
                .submit(&session, &run, "extra", proposal("read"))
                .await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit_server(&session, &run, "a", NEED.into(), server(ENDPOINT))
            .await
            .unwrap();
        assert_eq!(
            inbox.servers().unwrap(),
            [(NEED.to_owned(), server(ENDPOINT))]
        );
        assert_eq!(inbox.proposals().unwrap().len(), CAPACITY - 1);
    }

    #[tokio::test]
    async fn scope_changes_require_a_fresh_suggestion_and_never_select_software() {
        let session = SessionId::new();
        let run = RunId::new();
        let inbox = Inbox::new(session.clone(), None);
        let mut citation = proposal("read");
        inbox
            .submit(&session, &run, "first", citation.clone())
            .await
            .unwrap();
        citation.public_read = Some(
            serde_json::from_value(serde_json::json!({
                "resource":"docs", "purpose":"research", "arguments":{"query":"Example"}
            }))
            .unwrap(),
        );
        assert_eq!(
            inbox
                .submit(&session, &run, "first", citation.clone())
                .await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit(&session, &run, "second", citation.clone())
            .await
            .unwrap();
        inbox
            .submit(&session, &run, "second", citation.clone())
            .await
            .unwrap();
        assert_eq!(inbox.proposals().unwrap(), [proposal("read"), citation]);
        assert_eq!(inbox.software_proposal(0).unwrap(), proposal("read"));
        assert!(
            inbox
                .software_proposal(1)
                .unwrap_err()
                .to_string()
                .contains("/public 2")
        );
    }

    #[tokio::test]
    async fn research_can_correct_a_channel_citation_only_with_a_new_submission() {
        use meerkat_connect::provisioning::slack;
        let session = SessionId::new();
        let run = RunId::new();
        let mut lead = proposal(slack::OPERATION);
        lead.provider = "Slack".into();
        let original = lead.clone();
        let offline = Inbox::new(session.clone(), None);
        assert!(offline.review_reference(&lead).is_none());
        let inbox = Inbox::new(session.clone(), Some(Arc::new(Exa::default())));
        assert!(
            inbox
                .review_reference(&proposal("other_operation"))
                .is_none()
        );
        let reference = inbox.review_reference(&lead).unwrap();
        assert!(!slack::suggestion(&lead));
        inbox
            .submit(&session, &run, "a", lead.clone())
            .await
            .unwrap();
        lead.source = reference.into();
        assert!(slack::suggestion(&lead));
        assert!(inbox.review_reference(&lead).is_none());
        assert_eq!(
            inbox.submit(&session, &run, "a", lead.clone()).await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit(&session, &run, "b", lead.clone())
            .await
            .unwrap();
        assert_eq!(inbox.proposals().unwrap(), [original, lead]);
        assert!(
            inbox
                .observation(1)
                .unwrap()
                .unwrap()
                .contains("Citation absent")
        );
    }

    #[tokio::test]
    async fn replay_keeps_the_evidence_available_at_submission() {
        let session = SessionId::new();
        let run = RunId::new();
        let search = Arc::new(Exa::default());
        let inbox = Inbox::new(session.clone(), Some(search));
        let proposal = Proposal {
            need: "Calendar".into(),
            provider: "Calendar".into(),
            operation: "list_events".into(),
            source: "https://example.org/".into(),
            rationale: "Check appointments".into(),
            public_read: None,
            bundle: None,
        };
        inbox
            .submit(&session, &run, "first", proposal.clone())
            .await
            .unwrap();
        // Only new proposals should consult the current evidence.
        inbox.entries.lock().unwrap()[0].observation = Some("saved".into());
        inbox
            .submit(&session, &run, "first", proposal.clone())
            .await
            .unwrap();
        inbox
            .submit(&session, &run, "second", proposal)
            .await
            .unwrap();
        assert!(inbox.observation(0).unwrap().unwrap().contains("saved"));
        assert!(
            inbox
                .observation(1)
                .unwrap()
                .unwrap()
                .contains("Citation absent")
        );
    }

    #[tokio::test]
    async fn only_identical_replays_within_the_session_succeed() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), None);
        let run = RunId::new();
        let read = proposal("read");
        let list = proposal("list");
        for _ in 0..2 {
            inbox
                .submit(&session, &run, "call", read.clone())
                .await
                .unwrap();
        }
        assert_eq!(
            inbox.submit(&session, &run, "call", list.clone()).await,
            Err(ProposalError::Refused)
        );
        assert_eq!(
            inbox
                .submit(&SessionId::new(), &run, "call", read.clone())
                .await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit(&session, &RunId::new(), "call", list.clone())
            .await
            .unwrap();
        inbox
            .submit(&session, &run, "another", read.clone())
            .await
            .unwrap();
        assert_eq!(inbox.proposals().unwrap(), [read.clone(), list, read]);
    }

    #[tokio::test]
    async fn capacity_refuses_new_calls_without_evicting_existing_receipts() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), None);
        let run = RunId::new();
        for i in 0..32 {
            inbox
                .submit(&session, &run, &i.to_string(), proposal("read"))
                .await
                .unwrap();
        }
        assert_eq!(
            inbox
                .submit(&session, &run, "overflow", proposal("list"))
                .await,
            Err(ProposalError::Refused)
        );
        inbox
            .submit(&session, &run, "0", proposal("read"))
            .await
            .unwrap();
        assert_eq!(inbox.proposals().unwrap(), vec![proposal("read"); 32]);
    }

    #[tokio::test]
    async fn poisoned_inbox_refuses_reads_and_writes() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), None);
        let _ = std::panic::catch_unwind(|| {
            let _guard = inbox.entries.lock().unwrap();
            panic!("interrupt submission");
        });
        assert!(inbox.proposals().is_err());
        assert!(inbox.servers().is_err());
        assert_eq!(
            inbox
                .submit_server(
                    &session,
                    &RunId::new(),
                    "call",
                    NEED.into(),
                    server(ENDPOINT)
                )
                .await,
            Err(ProposalError::OutcomeUnknown)
        );
        assert_eq!(
            inbox
                .submit(&session, &RunId::new(), "call", proposal("read"))
                .await,
            Err(ProposalError::OutcomeUnknown)
        );
    }
}
