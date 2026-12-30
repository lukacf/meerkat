//! Optional client-side selection for clients that load every discovery
//! page into their context. This header can narrow a request, never authorize
//! one. A tool with multiple permissions belongs to each related area.
use std::collections::BTreeSet;

use axum::http::HeaderMap;
use serde::Deserialize;

use super::{DoorTool, Permission};

#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Area {
    Agents,
    Conversations,
    Workgraph,
    Approvals,
    Schedules,
    Memory,
    Topology,
    Operations,
    Access,
}

impl From<Permission> for Area {
    fn from(permission: Permission) -> Self {
        match permission {
            Permission::AgentsRead | Permission::AgentsManage => Self::Agents,
            Permission::ConversationsRead | Permission::MessagesSend => Self::Conversations,
            Permission::WorkgraphRead | Permission::WorkgraphWrite => Self::Workgraph,
            Permission::ApprovalsRead | Permission::ApprovalsDecide => Self::Approvals,
            Permission::SchedulesRead | Permission::SchedulesWrite => Self::Schedules,
            Permission::MemoryRead | Permission::MemoryWrite => Self::Memory,
            Permission::TopologyRead | Permission::TopologyWrite => Self::Topology,
            Permission::OperationsRead => Self::Operations,
            Permission::AccessRead => Self::Access,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Areas(BTreeSet<Area>);

impl Areas {
    pub(super) fn from_headers(headers: &HeaderMap) -> Option<Self> {
        let mut areas = Self::default();
        for header in headers.get_all("x-meerkat-mcp-areas") {
            let value = header.to_str().ok()?;
            if value.len() > 256 {
                return None;
            }
            for entry in value.split(',') {
                let key =
                    serde::de::value::StrDeserializer::<serde::de::value::Error>::new(entry.trim());
                areas.0.insert(Area::deserialize(key).ok()?);
            }
        }
        Some(areas)
    }

    pub(super) fn allows(&self, tool: &DoorTool) -> bool {
        self.0.is_empty()
            || tool.permissions.is_empty()
            || tool
                .permissions
                .iter()
                .any(|permission| self.0.contains(&Area::from(*permission)))
    }
}
