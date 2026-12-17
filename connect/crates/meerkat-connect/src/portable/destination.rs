//! Bind a portable team's read requirements to reviewed destination files.
//!
//! Only the host supplies these files. They can contain data for the member,
//! account identifiers and exact public call arguments. Keep them outside
//! the Forge export. The host must verify the reviewed bytes and preserve the
//! same bindings while any session, decision or grant can refer to them.
//! Parsing does not open a store, start a provider or grant any access.

use super::{Object, PortableTeam, host::HostReads};
use crate::{
    embedded::{
        Id, PlanError, ReadRequirement, RegistrationError, ServiceAccess, SnapshotCatalog,
        SnapshotScope,
    },
    fixed_http_read::{FixedHttpRead, PublicReadArguments},
    hosted_read::{HostedReadError, HostedReadPin},
};
use meerkat_core::{
    McpServerConfig, ToolDispatchContext,
    mcp_config::{McpServerAccess, McpTransportConfig},
};
use meerkat_mcp::McpAuthResolver;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    sync::Arc,
    time::Duration,
};

/// Errors omit private record contents, destinations and account details.
#[derive(Debug, thiserror::Error)]
pub enum DestinationError {
    #[error("invalid destination document")]
    Document,
    #[error("destination project differs from the reviewed project")]
    Project,
    #[error("additional files require one or more optional reads only")]
    InvalidAddition,
    #[error("list hosted discovery members once in the base destination only")]
    Discovery,
    #[error("use a different tool name for every destination scope")]
    ToolConflict,
    #[error("use a distinct MCP server name for each HTTP read")]
    ServerConflict,
    #[error("a destination tool conflicts with hosted discovery")]
    DiscoveryConflict,
    #[error("destination document contains unused or duplicate scopes")]
    Scope,
    #[error("{0}")]
    MissingStartup(String),
    #[error("choose exactly one MCP URL or hosted recipe")]
    EndpointChoice,
    #[error("expected a canonical HTTPS MCP URL without user info, query or fragment")]
    Endpoint,
    #[error("HTTP reads require the host's MCP account resolver")]
    MissingResolver,
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Registration(#[from] RegistrationError),
    #[error(transparent)]
    Hosted(#[from] HostedReadError),
}

/// The public part of a reviewed hosted recipe, suitable for operator review.
#[derive(Serialize)]
pub struct HostedSelection {
    pub identity: Id,
    pub tool: String,
    pub hosted: HostedReadPin,
    pub endpoint: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    project: Id,
    #[serde(default)]
    snapshots: Vec<Object<Excerpt>>,
    #[serde(default)]
    http_reads: Vec<Object<Route>>,
    #[serde(default)]
    hosted_discovery: Vec<Id>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Excerpt {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    operator_reviewed: bool,
    tool: String,
    description: String,
    data: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    server: Id,
    #[serde(default, deserialize_with = "present")]
    url: Option<String>,
    #[serde(default, deserialize_with = "present")]
    hosted: Option<Object<HostedReadPin>>,
    #[serde(default)]
    public_arguments: PublicReadArguments,
    account: String,
    raw_operation: String,
    tool: String,
}

// An explicit null is never a way to drop one of two endpoint selectors.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

impl Route {
    fn reviewed(self) -> Result<(Arc<FixedHttpRead>, Option<HostedSelection>), DestinationError> {
        // A destination config is reviewed data, never a place to put a
        // password or a signed URL. Allow local HTTP for loopback fixtures.
        let (url, selection) = match (self.url, self.hosted) {
            (Some(url), None) => (url, None),
            (None, Some(Object(pin))) => {
                let endpoint = pin.resolve()?;
                (
                    endpoint.clone(),
                    Some(HostedSelection {
                        identity: self.member,
                        tool: self.tool.clone(),
                        hosted: pin,
                        endpoint,
                    }),
                )
            }
            _ => return Err(DestinationError::EndpointChoice),
        };
        let endpoint = url::Url::parse(&url).map_err(|_| DestinationError::Endpoint)?;
        let local = match endpoint.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if !(endpoint.scheme() == "https" || (endpoint.scheme() == "http" && local))
            || endpoint.host().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || endpoint.as_str() != url
        {
            return Err(DestinationError::Endpoint);
        }
        let mut server =
            McpServerConfig::streamable_http(self.server.to_string(), url, Default::default());
        let McpTransportConfig::Http(http) = &mut server.transport else {
            return Err(DestinationError::Endpoint);
        };
        http.oauth_account = Some(self.account);
        server.access = Some(McpServerAccess::allowing([self.raw_operation.as_str()]));
        server.tool_names.insert(self.raw_operation, self.tool);
        let read = FixedHttpRead::reviewed(
            server,
            ServiceAccess {
                operation: self.operation,
                resource: self.resource,
            },
            self.purpose,
            Duration::from_secs(600),
        )?
        .with_public_arguments(self.public_arguments);
        Ok((Arc::new(read), selection))
    }
}

/// One dedicated MCP server and the member allowed to request its read.
/// The destination supplies the binding. Core grants still govern access.
pub struct HttpBinding {
    pub member: Id,
    pub read: Arc<FixedHttpRead>,
}

/// The destination's validated snapshots, HTTP bindings and discovery choices.
/// Use [Self::host_reads] followed by [PortableTeam::prepare_meta] to validate
/// the complete native member profiles and gates before starting the team.
pub struct DestinationReads {
    project: Id,
    local: Arc<SnapshotCatalog>,
    routes: BTreeMap<Id, HttpBinding>,
    hosted: Vec<HostedSelection>,
    discovery: BTreeSet<Id>,
}

impl DestinationReads {
    /// Parse the original file and an ordered series of optional additions.
    /// The caller decides whether each local excerpt is available to this
    /// dispatch context. Keep that decision fast and side-effect free. Core
    /// separately checks the session and grants. HTTP routes use the host's
    /// account resolver and the native MCP policy, never this callback.
    pub fn parse<'a>(
        team: &PortableTeam,
        source: Option<&[u8]>,
        additions: impl IntoIterator<Item = &'a [u8]>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<Self, DestinationError> {
        let permits = Arc::new(permits);
        let project =
            Id::new(team.definition.id.as_str()).map_err(|_| DestinationError::Project)?;
        let mut local = SnapshotCatalog::default();
        let mut routes = BTreeMap::new();
        let mut hosted = Vec::new();
        let mut discovery = BTreeSet::new();
        let mut names = BTreeSet::new();
        let base = source.into_iter().map(|bytes| (bytes, false));
        for (bytes, addition) in base.chain(additions.into_iter().map(|file| (file, true))) {
            // Free-form snapshot data would otherwise silently keep the
            // last value for a repeated key, even inside a nested object.
            serde_json::from_slice::<crate::unique_json::UniqueJson>(bytes)
                .map_err(|_| DestinationError::Document)?;
            let Object(input): Object<Destination> =
                serde_json::from_slice(bytes).map_err(|_| DestinationError::Document)?;
            if input.project != project {
                return Err(DestinationError::Project);
            }
            if addition
                && ((input.snapshots.is_empty() && input.http_reads.is_empty())
                    || input
                        .snapshots
                        .iter()
                        .any(|Object(row)| !row.operator_reviewed))
            {
                return Err(DestinationError::InvalidAddition);
            }
            for member in input.hosted_discovery {
                if addition || !discovery.insert(member) {
                    return Err(DestinationError::Discovery);
                }
            }
            for Object(row) in input.http_reads {
                if !names.insert(row.tool.clone()) {
                    return Err(DestinationError::ToolConflict);
                }
                let member = row.member.clone();
                let (read, selection) = row.reviewed()?;
                hosted.extend(selection);
                if routes
                    .insert(read.request().server, HttpBinding { member, read })
                    .is_some()
                {
                    return Err(DestinationError::ServerConflict);
                }
            }
            for Object(row) in input.snapshots {
                if !names.insert(row.tool.clone()) {
                    return Err(DestinationError::ToolConflict);
                }
                let scope = SnapshotScope {
                    project: input.project.clone(),
                    member: row.member,
                    access: ServiceAccess {
                        operation: row.operation,
                        resource: row.resource,
                    },
                    purpose: row.purpose,
                    operator_reviewed: row.operator_reviewed,
                };
                let permits = permits.clone();
                local.insert(
                    scope.clone(),
                    &row.tool,
                    &row.description,
                    NonZeroU64::MIN,
                    Value::Object(row.data),
                    move |context| permits(&scope, context),
                )?;
            }
        }
        let catalog = Self {
            project,
            local: Arc::new(local),
            routes,
            hosted,
            discovery,
        };
        let mut missing = Vec::new();
        let mut matched = 0;
        for row in team.plan.requirements()? {
            if catalog.contains(&row) {
                matched += 1;
            } else if !row.operator_reviewed {
                missing.push(format!(
                    "{} requires {} on {} for {} at startup",
                    row.member, row.access.operation, row.access.resource, row.purpose,
                ));
            }
        }
        if !missing.is_empty() {
            return Err(DestinationError::MissingStartup(missing.join("\n")));
        }
        if !catalog.discovery.is_empty()
            && names
                .iter()
                .any(|n| crate::RECIPE_TOOLS.contains(&n.as_str()))
        {
            return Err(DestinationError::DiscoveryConflict);
        }
        if matched != names.len() {
            return Err(DestinationError::Scope);
        }
        Ok(catalog)
    }

    /// Build all routes with the same resolver the operator uses for this
    /// project. If some optional reads still need setup, explicitly opt in
    /// with [HostReads::allow_unconfigured_optional] on the returned value.
    pub fn host_reads(
        &self,
        auth: Option<Arc<dyn McpAuthResolver>>,
    ) -> Result<HostReads, DestinationError> {
        let mut reads = self.discovery.iter().cloned().fold(
            HostReads::new(self.local.clone()),
            HostReads::with_hosted_discovery,
        );
        for HttpBinding { member, read } in self.routes.values() {
            let resolver = auth.as_ref().ok_or(DestinationError::MissingResolver)?;
            reads = reads.with_http_read(
                self.project.clone(),
                member.clone(),
                read.clone(),
                resolver.clone(),
            );
        }
        Ok(reads)
    }

    /// The project that supplies the MCP realm for this team.
    pub fn project(&self) -> &Id {
        &self.project
    }

    /// Host access to the same records installed on the members, for example
    /// to withdraw a record when it is no longer available.
    pub fn snapshots(&self) -> &Arc<SnapshotCatalog> {
        &self.local
    }

    /// Host-only mapping by MCP server name. Contains account identity.
    pub fn http_reads(&self) -> &BTreeMap<Id, HttpBinding> {
        &self.routes
    }

    pub fn hosted_recipes(&self) -> &[HostedSelection] {
        &self.hosted
    }

    pub fn hosted_discovery(&self) -> &BTreeSet<Id> {
        &self.discovery
    }

    /// Inventory only. This does not establish approval or account status.
    pub fn contains(&self, row: &ReadRequirement<'_>) -> bool {
        row.project == &self.project
            && (self.local.contains(row)
                || (row.operator_reviewed
                    && self.routes.values().any(|HttpBinding { member, read }| {
                        let request = read.request();
                        member == row.member
                            && request.access == *row.access
                            && request.purpose == *row.purpose
                    })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const BASE: &str = include_str!("../../examples/portable_team/launch-brief.history.json");
    const ADD: &str = include_str!("../../examples/portable_team/launch-brief.decision.json");

    #[test]
    fn ambiguous_destination_bytes_never_reach_the_member() {
        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        let parse = |base: &str, addition: &str| {
            DestinationReads::parse(
                &team,
                Some(base.as_bytes()),
                [addition.as_bytes()],
                |_, _| true,
            )
        };
        let ambiguous = |file: &str| {
            file.replace(
                r#""data": {"#,
                r#""data": {"nested":[{"date":"first","d\u0061te":"second"}],"#,
            )
        };
        assert!(parse(BASE, ADD).is_ok());
        for invalid in [
            parse(&ambiguous(BASE), ADD),
            parse(BASE, &ambiguous(ADD)),
            parse(r#"["launch-brief", [], [], []]"#, ADD),
            parse(
                BASE,
                r#"{"project":"launch-brief","snapshots":[["researcher:main","documents.read","project-documents","decision-context",true,"launch_decision","Read",{}]]}"#,
            ),
        ] {
            assert!(matches!(invalid, Err(DestinationError::Document)));
        }
    }
}
