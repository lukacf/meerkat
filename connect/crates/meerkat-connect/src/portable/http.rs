//! Destination-owned HTTP reads use Core's MCP route directly. A member's
//! resolver applies to the entire build. All its servers must be reviewed
//! and use the same account source.

use super::host::HostError;
use crate::{embedded::Id, fixed_http_read::FixedHttpRead};
use async_trait::async_trait;
use meerkat_core::{
    McpServerConfig, ToolCallView, ToolDispatchContext, ToolMutationClass,
    service::{SessionBuildOptions, SessionError},
};
use meerkat_mcp::{
    McpAuthResolver, McpCallContext, McpCallContextError, McpCallContextProvider, McpCallTarget,
};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HttpAdmission {
    Startup,
    OperatorGrant,
}

pub(crate) struct HttpRead {
    pub admission: HttpAdmission,
    pub project: Id,
    pub member: Id,
    pub read: Arc<FixedHttpRead>,
    pub auth: Arc<dyn McpAuthResolver>,
}

pub(crate) struct MemberHttp {
    pub reads: BTreeMap<String, HttpRead>,
    auth: Arc<dyn McpAuthResolver>,
}

impl MemberHttp {
    pub fn new(auth: Arc<dyn McpAuthResolver>) -> Self {
        Self {
            reads: BTreeMap::new(),
            auth,
        }
    }

    pub fn add(&mut self, route: HttpRead) -> Result<(), HostError> {
        if !Arc::ptr_eq(&self.auth, &route.auth)
            || self
                .reads
                .insert(route.read.server().name.clone(), route)
                .is_some()
        {
            return Err(HostError::InvalidHttpRead);
        }
        Ok(())
    }

    pub(crate) fn install(&self, build: &mut SessionBuildOptions) -> Result<(), SessionError> {
        let servers: BTreeMap<_, _> = build.mcp_servers.iter().map(|s| (&s.name, s)).collect();
        if build.mcp_auth_resolver_override.is_some()
            || build.mcp_servers.len() != self.reads.len()
            || !self.reads.iter().all(|(name, route)| {
                let gated = build
                    .grant_gated_tools
                    .as_ref()
                    .is_some_and(|gate| gate.mcp_servers.contains(name));
                servers.get(name).copied() == Some(route.read.server())
                    && gated == (route.admission == HttpAdmission::OperatorGrant)
            })
        {
            return Err(SessionError::Unsupported(
                "the reviewed MCP profile or account source changed".into(),
            ));
        }
        build.mcp_auth_resolver_override = Some(
            meerkat::encode_mcp_auth_resolver_override_for_service(self.auth.clone()),
        );
        Ok(())
    }
}

/// The builder has one call context provider for the whole team. Index the
/// same reviewed reads by server so it can delegate without choosing a member.
pub(crate) struct HttpPolicy(BTreeMap<String, Arc<FixedHttpRead>>);

impl HttpPolicy {
    pub fn from_members(members: &BTreeMap<String, MemberHttp>) -> Result<Self, HostError> {
        let mut servers = BTreeMap::new();
        for (name, route) in members.values().flat_map(|member| &member.reads) {
            if servers.insert(name.clone(), route.read.clone()).is_some() {
                return Err(HostError::InvalidHttpRead);
            }
        }
        Ok(Self(servers))
    }
}

#[async_trait]
impl McpCallContextProvider for HttpPolicy {
    fn tool_mutation_class(&self, config: &McpServerConfig, operation: &str) -> ToolMutationClass {
        self.0
            .get(&config.name)
            .map_or(ToolMutationClass::Unknown, |read| {
                read.tool_mutation_class(config, operation)
            })
    }
    async fn prepare(
        &self,
        target: McpCallTarget<'_>,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Option<McpCallContext>, McpCallContextError> {
        let read = self
            .0
            .get(&target.config.name)
            .ok_or(McpCallContextError::Denied)?;
        read.prepare(target, call, context).await
    }
}
