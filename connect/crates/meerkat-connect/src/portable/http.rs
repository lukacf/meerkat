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

#[cfg(feature = "colony-host")]
pub(super) const SLACK_GUIDANCE: &str = "A Slack channel tool reads only one page. For full visible history including replies or an Excel export, explain why and end your reply with the exact review line for this read, even if already granted. Only the operator can approve that separate collection. Never claim the page is complete.";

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
    #[cfg(feature = "colony-host")]
    live: Option<super::live::LiveReads>,
}

impl MemberHttp {
    pub fn new(auth: Arc<dyn McpAuthResolver>) -> Self {
        Self {
            reads: BTreeMap::new(),
            auth,
            #[cfg(feature = "colony-host")]
            live: None,
        }
    }

    #[cfg(feature = "colony-host")]
    pub(super) fn with_live(auth: Arc<dyn McpAuthResolver>, live: super::live::LiveReads) -> Self {
        Self {
            live: Some(live),
            ..Self::new(auth)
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

    pub(crate) fn install(
        &self,
        _member: &str,
        build: &mut SessionBuildOptions,
    ) -> Result<(), SessionError> {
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
        #[cfg(feature = "colony-host")]
        if let Some(live) = &self.live {
            install_live(live, _member, build)?;
        }
        build.mcp_auth_resolver_override = Some(
            meerkat::encode_mcp_auth_resolver_override_for_service(self.auth.clone()),
        );
        Ok(())
    }
}

// The hook has checked the roster identity, profile and realm. Only extend
// that member's build, and only under the gates in the claimed definition.
// A running member attaches through Core's own grant path separately.
#[cfg(feature = "colony-host")]
fn install_live(
    live: &super::live::LiveReads,
    member: &str,
    build: &mut SessionBuildOptions,
) -> Result<(), SessionError> {
    let invalid = || SessionError::Unsupported("live account profile changed".into());
    let gate = build.grant_gated_tools.as_ref().ok_or_else(invalid)?;
    let aliases = super::live::account_names(member).collect::<BTreeMap<_, _>>();
    if aliases.iter().any(|(server, alias)| {
        !gate.mcp_servers.contains(server) || gate.tools.contains(alias.as_str())
    }) || [build.host_tools.as_ref(), build.external_tools.as_ref()]
        .into_iter()
        .flatten()
        .any(|dispatcher| {
            dispatcher.tool_catalog().iter().any(|entry| {
                aliases
                    .values()
                    .any(|alias| alias == entry.tool.name.as_str())
            })
        })
    {
        return Err(invalid());
    }
    let bindings = live.member_http(member).ok_or_else(invalid)?;
    live.install_account_guidance(member, build)?;
    for binding in bindings {
        let request = binding.read.request();
        if aliases.get(request.server.as_str()) != Some(&request.tool) {
            return Err(invalid());
        }
        let row = super::host::ReviewedRead {
            identity: binding.member.clone(),
            operation: request.access.operation,
            resource: request.access.resource,
            purpose: request.purpose,
            name: request.tool.into(),
            mcp_server: Some(request.server),
            public_arguments: binding.read.public_arguments().clone(),
        };
        build.mcp_servers.push(binding.read.server().clone());
        if binding.read.identity().server_url() == crate::provisioning::slack::ENDPOINT {
            build
                .additional_instructions
                .get_or_insert_default()
                .push(SLACK_GUIDANCE.to_owned());
        }
        build.additional_instructions.get_or_insert_default().push(format!(
            "Optional read {} on {} for {}. When {} is available, use exactly these public arguments {}. If you need this unavailable read, ask the operator with the review line\n{}",
            row.operation, row.resource, row.purpose, row.name,
            serde_json::json!(row.public_arguments), row.review_line()
        ));
    }
    Ok(())
}

/// The builder has one call context provider for the whole team. Index the
/// same reviewed reads by server so it can delegate without choosing a member.
pub(crate) struct HttpPolicy {
    fixed: BTreeMap<String, Arc<FixedHttpRead>>,
    #[cfg(feature = "colony-host")]
    live: Option<super::live::LiveReads>,
}

impl HttpPolicy {
    pub fn from_members(members: &BTreeMap<String, MemberHttp>) -> Result<Self, HostError> {
        let mut servers = BTreeMap::new();
        for (name, route) in members.values().flat_map(|member| &member.reads) {
            if servers.insert(name.clone(), route.read.clone()).is_some() {
                return Err(HostError::InvalidHttpRead);
            }
        }
        Ok(Self {
            fixed: servers,
            #[cfg(feature = "colony-host")]
            live: members.values().find_map(|member| member.live.clone()),
        })
    }

    fn read(&self, name: &str) -> Option<Arc<FixedHttpRead>> {
        if let Some(read) = self.fixed.get(name) {
            return Some(read.clone());
        }
        #[cfg(feature = "colony-host")]
        if let Some(live) = &self.live {
            return live
                .http_read(&Id::new(name).ok()?)
                .map(|binding| binding.read.clone());
        }
        None
    }
}

#[async_trait]
impl McpCallContextProvider for HttpPolicy {
    fn tool_mutation_class(&self, config: &McpServerConfig, operation: &str) -> ToolMutationClass {
        self.read(&config.name)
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
            .read(&target.config.name)
            .ok_or(McpCallContextError::Denied)?;
        read.prepare(target, call, context).await
    }
}
