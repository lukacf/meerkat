//! The open usage-audit verdicts on the records of a scope, and the answer
//! that a record is kept, as a host asks for them.

use super::IdentityRuntime;
use crate::identity_first::agent_memory::AgentMemoryError;
use crate::memory::records::{MemoryAuthor, MemoryScope};
use crate::memory::verdicts::{OpenVerdictCursor, OpenVerdictsPage, VerdictKeepReceipt};

impl IdentityRuntime {
    /// One page of the records of `scope` that an open dead-weight verdict
    /// stands against, the one that has waited longest first. An identity's
    /// scope may be named whether or not the identity is still registered,
    /// as a purge names it.
    pub(crate) async fn agent_memory_open_verdicts(
        &self,
        scope: &MemoryScope,
        after: Option<OpenVerdictCursor>,
        limit: usize,
    ) -> Result<OpenVerdictsPage, AgentMemoryError> {
        self.scoped_agent_memory()
            .await?
            .open_verdicts(scope, after, limit)
            .await
    }

    /// The answer that the record `memory_id` names in `scope` is kept,
    /// recorded as `resolved_by`'s. `None` for an id that names no record
    /// of `scope` with an active revision.
    pub(crate) async fn keep_agent_memory_by(
        &self,
        scope: &MemoryScope,
        memory_id: &str,
        reason: &str,
        resolved_by: MemoryAuthor,
    ) -> Result<Option<VerdictKeepReceipt>, AgentMemoryError> {
        self.scoped_agent_memory()
            .await?
            .keep_record(scope, memory_id, reason, resolved_by)
            .await
    }
}
