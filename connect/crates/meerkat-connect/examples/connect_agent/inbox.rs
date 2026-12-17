//! Untrusted suggestions live only for the lifetime of this example session.

use async_trait::async_trait;
use meerkat_connect::provisioning::proposal::{Proposal, ProposalError, ProposalSink};
use meerkat_core::{RunId, SessionId};
use std::sync::Mutex;

const CAPACITY: usize = 32;

pub(super) struct Inbox {
    session: SessionId,
    entries: Mutex<Vec<(RunId, String, Proposal)>>,
}

impl Inbox {
    pub(super) fn new(id: SessionId) -> Self {
        Self {
            session: id,
            entries: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn proposals(&self) -> super::Result<Vec<Proposal>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(entries.iter().map(|(_, _, p)| p.clone()).collect())
    }
}

#[async_trait]
impl ProposalSink for Inbox {
    async fn submit(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        proposal: Proposal,
    ) -> Result<(), ProposalError> {
        if session != &self.session {
            return Err(ProposalError::Refused);
        }
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| ProposalError::OutcomeUnknown)?;
        // A replay can still confirm receipt when the inbox is full.
        if let Some((_, _, existing)) = entries.iter().find(|(r, id, _)| r == run && id == call_id)
        {
            return if existing == &proposal {
                Ok(())
            } else {
                Err(ProposalError::Refused)
            };
        }
        if entries.len() >= CAPACITY {
            return Err(ProposalError::Refused);
        }
        entries.push((run.clone(), call_id.to_owned(), proposal));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(operation: &str) -> Proposal {
        Proposal {
            bundle: None,
            need: "Issue tracking".into(),
            provider: "Example".into(),
            source: "https://example.org/releases".into(),
            operation: operation.into(),
            rationale: "Summarize the current sprint.".into(),
        }
    }

    #[tokio::test]
    async fn only_identical_replays_within_the_session_succeed() {
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone());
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
        let inbox = Inbox::new(session.clone());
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
        let inbox = Inbox::new(session.clone());
        let _ = std::panic::catch_unwind(|| {
            let _guard = inbox.entries.lock().unwrap();
            panic!("interrupt submission");
        });
        assert!(inbox.proposals().is_err());
        assert_eq!(
            inbox
                .submit(&session, &RunId::new(), "call", proposal("read"))
                .await,
            Err(ProposalError::OutcomeUnknown)
        );
    }
}
