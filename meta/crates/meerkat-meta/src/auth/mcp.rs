//! The durable part of an explicitly delegated Console credential. The
//! session record keys it by SHA-256, never by its bearer or its public id.
//! Neither login tokens nor signed session identifiers belong in this file.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::AuthProvider;

/// Stable wire names. Presets expand to a set at issuance, so adding a
/// permission can never expand the authority of an existing token.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Permission {
    AgentsRead,
    AgentsManage,
    ConversationsRead,
    MessagesSend,
    ApprovalsRead,
    ApprovalsDecide,
    WorkgraphRead,
    WorkgraphWrite,
    MemoryRead,
    MemoryWrite,
    SchedulesRead,
    SchedulesWrite,
    TopologyRead,
    TopologyWrite,
    OperationsRead,
    AccessRead,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct PersonalGrant {
    pub id: String,
    pub name: String,
    pub issuer: String,
    pub subject: String,
    pub provider: AuthProvider,
    pub principal: String,
    pub audience: String,
    pub require_verified_email: bool,
    /// The principal fence at issue. A subsequent advance, including by
    /// a host predating these grants, invalidates the grant permanently.
    pub principal_fence: Option<u64>,
    pub permissions: BTreeSet<Permission>,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub revoked_at: Option<u64>,
}

impl PersonalGrant {
    pub fn active(&self, second: u64, fence: Option<u64>) -> bool {
        self.revoked_at.is_none()
            && self.principal_fence == fence
            && self.created_at <= second
            && self.expires_at.is_none_or(|expiry| second < expiry)
    }
}
