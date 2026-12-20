//! Bind a portable team's read requirements to reviewed destination files.
//!
//! Only the host supplies these files. They can contain data for the member,
//! account identifiers and exact public call arguments. Keep them outside
//! the Forge export. The host must verify the reviewed bytes and preserve the
//! same bindings while any session, decision or grant can refer to them.
//! Parsing does not open a store, start a provider or grant any access.

mod catalog;
mod inputs;
#[cfg(feature = "colony-host")]
mod installed;
mod public;
#[cfg(feature = "colony-host")]
mod slack;
pub use catalog::{StartupCatalog, StartupMatch};
#[cfg(feature = "colony-host")]
pub use inputs::matches_arguments;
#[cfg(feature = "colony-host")]
pub use installed::{InstalledRead, InstalledReadSource};
use public::PublicRead;
#[cfg(feature = "colony-host")]
pub use slack::{SlackSecretSource, SlackSettings};

use super::{Object, PortableTeam, host::HostReads};
use crate::{
    embedded::{
        Id, PlanError, ReadRequirement, RegistrationError, ServiceAccess, SnapshotCatalog,
        SnapshotScope,
    },
    fixed_http_read::{FixedHttpRead, PublicReadArguments},
    hosted_read::{HostedReadError, HostedReadPin},
    provisioning::http::{PublicResultLimit, PublicSearch},
};
use meerkat_auth_core::mcp_oauth::McpAuthMode;
use meerkat_core::{
    McpServerConfig, ToolDispatchContext,
    mcp_config::{McpServerAccess, McpTransportConfig},
};
use meerkat_mcp::{HttpEgressProfile, McpAuthResolver, McpConnection, McpStdioLaunchProfile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    sync::Arc,
    time::Duration,
};
use toolkit_package::ContentDigest;

/// Errors omit private record contents, destinations and account details.
#[derive(Debug, thiserror::Error)]
pub enum DestinationError {
    #[error("required HTTP server {0} did not confirm its reviewed operation and inputs")]
    StartupUnavailable(Id),
    #[error(
        "live reports need a host source, a canonical absolute path and a maximum age of 1 to 604800 seconds"
    )]
    Report,
    #[cfg(feature = "colony-host")]
    #[error("installed reads require a matching approval from the destination host")]
    Installed,
    #[cfg(feature = "colony-host")]
    #[error("choose one registered Slack app, account and public channel read per destination")]
    Slack,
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
    #[cfg(feature = "colony-host")]
    #[serde(default, deserialize_with = "present")]
    installed_reads: Option<Vec<Object<InstalledRead>>>,
    // Presence is explicit: an addition cannot declare startup routes.
    #[serde(default, deserialize_with = "present")]
    startup_http_reads: Option<Vec<Object<Route>>>,
    #[serde(default, deserialize_with = "present")]
    startup_reports: Option<Vec<Object<Report>>>,
    #[serde(default, deserialize_with = "present")]
    hosted_discovery: Option<Vec<Id>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    tool: String,
    path: String,
    max_age_seconds: u64,
}

/// An operator-approved, changing record. The host owns file access, checks
/// that the document matches the requested scope and age, and returns only
/// model-safe data. Never substitute an older value if the source fails.
/// Connect calls this only for a permitted read, never to inspect a plan.
#[async_trait::async_trait]
pub trait ReportSource: Send + Sync {
    async fn read(
        &self,
        scope: &SnapshotScope,
        path: &std::path::Path,
        max_age_seconds: u64,
    ) -> Option<Value>;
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

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Route {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    server: Id,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    url: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    hosted: Option<Object<HostedReadPin>>,
    #[serde(default)]
    public_arguments: PublicReadArguments,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    account: Option<String>,
    #[cfg(feature = "colony-host")]
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    slack: Option<Object<SlackSettings>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    public_definition_sha256: Option<ContentDigest>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    public_result_kib: Option<PublicResultLimit>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    public_search: Option<PublicSearch>,
    raw_operation: String,
    tool: String,
}

// An explicit null cannot stand in for an omitted field.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// The only user-supplied fields of a local optional read declaration.
#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub(super) struct LocalRead {
    pub member: Id,
    pub operation: Id,
    pub resource: Id,
    pub purpose: Id,
}

pub(super) type ReadPermits =
    Arc<dyn Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync>;

#[cfg(feature = "colony-host")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveRow<S> {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    tool: Id,
    source: Object<S>,
}

#[cfg(feature = "colony-host")]
impl<S: serde::de::DeserializeOwned> LiveRow<S> {
    fn parse(row: &Value) -> Result<Self, DestinationError> {
        let bytes = serde_json::to_vec(row).map_err(|_| DestinationError::Document)?;
        let Object(binding): Object<Self> =
            serde_json::from_slice(&bytes).map_err(|_| DestinationError::Document)?;
        Ok(binding)
    }
}

// Validate a tombstoned source without consulting software or creating
// adapters. A retired installation may no longer exist on this host.
#[cfg(feature = "colony-host")]
pub(super) fn validate_retired_source(row: &Value) -> Result<(), DestinationError> {
    if row["source"].get("receipt_sha256").is_some() {
        InstalledRead::live(row)?;
    } else {
        Route::live_public(row)?;
    }
    Ok(())
}

/// A live HTTP binding takes the same destination path as a file-backed
/// optional route. Its two names are assigned by the host. Never accept
/// public-read fields, an alternate Slack endpoint or private file input.
#[cfg(feature = "colony-host")]
pub(super) fn live_account(
    row: &Value,
) -> Result<(HttpBinding, Option<slack::Registration>), DestinationError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Source {
        server: Id,
        account: String,
        raw_operation: String,
        public_arguments: PublicReadArguments,
        #[serde(default, deserialize_with = "present")]
        url: Option<String>,
        #[serde(default, deserialize_with = "present")]
        hosted: Option<Object<HostedReadPin>>,
        #[serde(default, deserialize_with = "present")]
        slack: Option<Object<SlackSettings>>,
    }

    let binding = LiveRow::<Source>::parse(row)?;
    let Object(source) = binding.source;
    for value in [&source.account, &source.raw_operation] {
        if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
            return Err(DestinationError::Document);
        }
    }
    let route = Route {
        member: binding.member.clone(),
        operation: binding.operation,
        resource: binding.resource,
        purpose: binding.purpose,
        server: source.server,
        tool: binding.tool.to_string(),
        account: Some(source.account),
        raw_operation: source.raw_operation,
        public_arguments: source.public_arguments,
        url: source.url,
        hosted: source.hosted,
        slack: source.slack,
        public_definition_sha256: None,
        public_result_kib: None,
        public_search: None,
    };
    let registration = route.slack_registration()?;
    let (read, _) = route.reviewed()?;
    let endpoint = read.identity().server_url();
    if endpoint.len() > 2048 || !crate::provisioning::lead::citation(endpoint) {
        return Err(DestinationError::Endpoint);
    }
    if crate::provisioning::slack::requires_registration(endpoint) != registration.is_some()
        || registration
            .as_ref()
            .is_some_and(|r| r.settings != SlackSecretSource::BrowserPrompt)
    {
        return Err(DestinationError::Slack);
    }
    Ok((
        HttpBinding {
            member: binding.member,
            read,
        },
        registration,
    ))
}

/// Bind a host-assigned optional read under the destination's dispatch
/// policy. The session binding and Core's grant gate apply independently.
#[cfg(feature = "colony-host")]
pub(super) fn live_adapter(
    project: &Id,
    row: &Value,
    permits: ReadPermits,
    installed: Option<Arc<dyn InstalledReadSource>>,
) -> Result<Arc<SnapshotCatalog>, DestinationError> {
    let mut catalog = SnapshotCatalog::default();
    // Each source requires all its fields and denies extras. A receipt can
    // never fall back to a public call, even if approval is unavailable.
    if row["source"].get("receipt_sha256").is_some() {
        let read = InstalledRead::live(row)?;
        let source = installed.ok_or(DestinationError::Installed)?;
        read.bind(project, &mut catalog, permits, source)?;
    } else {
        let route = Route::live_public(row)?;
        PublicRead::bind(route, project, false, &mut catalog, permits)?;
    }
    Ok(Arc::new(catalog))
}

// Check an addition before merging its declaration into the team. Use the
// destination decoder on the original bytes, including nested snapshot data.
// Endpoint policy, tool names and the complete base are checked at binding.
pub(super) fn addition_scopes(
    project: &str,
    bytes: &[u8],
    extension: bool,
) -> Result<Vec<LocalRead>, DestinationError> {
    let input = Destination::decode(bytes, true)?;
    if input.project.as_str() != project {
        return Err(DestinationError::Project);
    }
    input.check_addition()?;
    if extension && input.hosted_discovery.is_some() {
        return Err(DestinationError::Discovery);
    }
    let scopes = input
        .snapshots
        .into_iter()
        .map(|Object(row)| LocalRead {
            member: row.member,
            operation: row.operation,
            resource: row.resource,
            purpose: row.purpose,
        })
        .chain(input.http_reads.into_iter().map(|Object(row)| LocalRead {
            member: row.member,
            operation: row.operation,
            resource: row.resource,
            purpose: row.purpose,
        }));
    #[cfg(feature = "colony-host")]
    let scopes = scopes.chain(
        input
            .installed_reads
            .into_iter()
            .flatten()
            .map(|Object(row)| LocalRead {
                member: row.member,
                operation: row.operation,
                resource: row.resource,
                purpose: row.purpose,
            }),
    );
    Ok(scopes.collect())
}

impl Destination {
    fn has_optional_reads(&self) -> bool {
        #[cfg(feature = "colony-host")]
        if self
            .installed_reads
            .as_ref()
            .is_some_and(|rows| !rows.is_empty())
        {
            return true;
        }
        !self.snapshots.is_empty() || !self.http_reads.is_empty()
    }

    fn check_addition(&self) -> Result<(), DestinationError> {
        if self.startup_http_reads.is_some()
            || self.startup_reports.is_some()
            || !self.has_optional_reads()
            || self
                .snapshots
                .iter()
                .any(|Object(row)| !row.operator_reviewed)
        {
            return Err(DestinationError::InvalidAddition);
        }
        if self
            .hosted_discovery
            .as_ref()
            .is_some_and(|rows| !rows.is_empty())
        {
            return Err(DestinationError::Discovery);
        }
        Ok(())
    }

    fn decode(bytes: &[u8], allow_pinned_reads: bool) -> Result<Self, DestinationError> {
        // Free-form snapshot data would otherwise silently keep the
        // last value for a repeated key, even inside a nested object.
        serde_json::from_slice::<crate::unique_json::UniqueJson>(bytes)
            .map_err(|_| DestinationError::Document)?;
        let Object(input): Object<Destination> =
            serde_json::from_slice(bytes).map_err(|_| DestinationError::Document)?;
        // Check every row, even when an offline catalog ignores optional reads.
        #[cfg(feature = "colony-host")]
        if !allow_pinned_reads && input.installed_reads.is_some() {
            return Err(DestinationError::Installed);
        }
        for Object(row) in input
            .startup_http_reads
            .iter()
            .flatten()
            .chain(&input.http_reads)
        {
            match (&row.account, &row.public_definition_sha256) {
                (Some(_), None)
                    if row.public_result_kib.is_none() && row.public_search.is_none() => {}
                (None, Some(_))
                    if allow_pinned_reads
                        && row
                            .public_search
                            .as_ref()
                            .is_none_or(|search| search.fits(&row.public_arguments)) => {}
                _ => return Err(DestinationError::Document),
            }
        }
        Ok(input)
    }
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
        http.oauth_account = self.account;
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

/// One dedicated MCP server and its member. The destination supplies the
/// binding. Optional reads also require a Core grant.
#[derive(Clone)]
pub struct HttpBinding {
    pub member: Id,
    pub read: Arc<FixedHttpRead>,
}

impl HttpBinding {
    /// Check this exact route with the signed-in account after explicit approval.
    /// Connect and enumerate only. No service operation is called.
    pub async fn inputs_match(
        &self,
        resolver: Arc<dyn McpAuthResolver>,
        egress: &HttpEgressProfile,
    ) -> bool {
        let config = self.read.server();
        // FixedHttpRead is HTTP only and has one reviewed operation.
        let Some(operation) = config.tool_names.keys().next() else {
            return false;
        };
        let Ok((connection, tools)) = McpConnection::connect_and_enumerate_with_profiles(
            config,
            McpAuthMode::Stored,
            Some(resolver),
            None,
            &McpStdioLaunchProfile::trusted_host(),
            egress,
        )
        .await
        else {
            return false;
        };
        connection.close().await.is_ok()
            && inputs::matches_operation(&tools, operation, self.read.public_arguments())
    }
}

#[derive(Clone)]
pub(super) enum PinnedReads {
    Disabled,
    Public,
    #[cfg(feature = "colony-host")]
    PublicAndInstalled(Arc<dyn InstalledReadSource>),
}

/// The destination's validated snapshots, HTTP bindings and discovery choices.
/// Use [Self::host_reads] followed by [PortableTeam::prepare_meta] to validate
/// the complete native member profiles and gates before starting the team.
pub struct DestinationReads {
    project: Id,
    #[cfg(feature = "colony-host")]
    pub(super) permits: ReadPermits,
    #[cfg(feature = "colony-host")]
    pub(super) installed_source: Option<Arc<dyn InstalledReadSource>>,
    local: Arc<SnapshotCatalog>,
    report_ages: BTreeMap<String, u64>,
    public: BTreeMap<String, Arc<PublicRead>>,
    #[cfg(feature = "colony-host")]
    installed: BTreeMap<String, Arc<InstalledRead>>,
    routes: BTreeMap<Id, HttpBinding>,
    #[cfg(feature = "colony-host")]
    slack: Option<slack::Registration>,
    startup_servers: BTreeSet<Id>,
    hosted: Vec<HostedSelection>,
    discovery: BTreeSet<Id>,
}

impl DestinationReads {
    /// Parse the original file and an ordered series of optional additions.
    /// The caller decides whether each local excerpt is available to this
    /// dispatch context. Keep that decision fast and side-effect free. Core
    /// separately checks the session and grants. Reads added live
    /// use this same callback. Account-backed HTTP routes use the host's
    /// account resolver and the native MCP policy.
    pub fn parse<'a>(
        team: &PortableTeam,
        source: Option<&[u8]>,
        additions: impl IntoIterator<Item = &'a [u8]>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<Self, DestinationError> {
        Self::parse_with_reports(team, source, additions, permits, None)
    }

    /// As [Self::parse], with an explicit host reader for required reports.
    /// The destination pin binds the path and age, while values can change.
    /// A team file or an optional addition cannot introduce a report.
    pub fn parse_with_reports<'a>(
        team: &PortableTeam,
        source: Option<&[u8]>,
        additions: impl IntoIterator<Item = &'a [u8]>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
    ) -> Result<Self, DestinationError> {
        Self::parse_destination(
            team,
            source,
            additions,
            permits,
            reports,
            PinnedReads::Disabled,
        )
    }

    /// As [Self::parse_with_reports], also allowing host-reviewed public HTTPS
    /// operations with a pinned definition and no account. A public tool
    /// takes no arguments by default. A search requires one approved choice.
    /// Both enforce `permits` and, for optional reads, a session tool grant.
    /// Call [Self::verify_startup_public] before starting
    /// or resuming the team. Parsing itself makes no network requests.
    pub fn parse_with_public_reads<'a>(
        team: &PortableTeam,
        source: Option<&[u8]>,
        additions: impl IntoIterator<Item = &'a [u8]>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
    ) -> Result<Self, DestinationError> {
        Self::parse_destination(
            team,
            source,
            additions,
            permits,
            reports,
            PinnedReads::Public,
        )
    }

    pub(super) fn parse_destination<'a>(
        team: &PortableTeam,
        source: Option<&[u8]>,
        additions: impl IntoIterator<Item = &'a [u8]>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
        pinned: PinnedReads,
    ) -> Result<Self, DestinationError> {
        let mut report_ages = BTreeMap::new();
        let mut public = BTreeMap::new();
        #[cfg(feature = "colony-host")]
        let mut installed = BTreeMap::new();
        #[cfg(feature = "colony-host")]
        let installed_source = match &pinned {
            PinnedReads::PublicAndInstalled(source) => Some(source.clone()),
            PinnedReads::Public | PinnedReads::Disabled => None,
        };
        let mut servers = BTreeSet::new();
        let permits = Arc::new(permits);
        let project =
            Id::new(team.definition.id.as_str()).map_err(|_| DestinationError::Project)?;
        let mut local = SnapshotCatalog::default();
        let mut routes = BTreeMap::new();
        #[cfg(feature = "colony-host")]
        let mut slack = None;
        let mut startup_servers = BTreeSet::new();
        let mut hosted = Vec::new();
        let mut discovery = BTreeSet::new();
        let mut names = BTreeSet::new();
        let base = source.into_iter().map(|bytes| (bytes, false));
        for (bytes, addition) in base.chain(additions.into_iter().map(|file| (file, true))) {
            let input = Destination::decode(bytes, !matches!(pinned, PinnedReads::Disabled))?;
            if input.project != project {
                return Err(DestinationError::Project);
            }
            if addition {
                input.check_addition()?;
            }
            #[cfg(feature = "colony-host")]
            if let Some(rows) = input.installed_reads {
                let source = installed_source
                    .as_ref()
                    .ok_or(DestinationError::Installed)?;
                for Object(row) in rows {
                    if !names.insert(row.tool.clone()) {
                        return Err(DestinationError::ToolConflict);
                    }
                    let read = row.bind(&project, &mut local, permits.clone(), source.clone())?;
                    installed.insert(read.tool.clone(), read);
                }
            }
            for member in input.hosted_discovery.unwrap_or_default() {
                if !discovery.insert(member) {
                    return Err(DestinationError::Discovery);
                }
            }
            let startup = input.startup_http_reads.unwrap_or_default();
            for (required, Object(row)) in startup
                .into_iter()
                .map(|row| (true, row))
                .chain(input.http_reads.into_iter().map(|row| (false, row)))
            {
                if !names.insert(row.tool.clone()) {
                    return Err(DestinationError::ToolConflict);
                }
                if !servers.insert(row.server.clone()) {
                    return Err(DestinationError::ServerConflict);
                }
                #[cfg(feature = "colony-host")]
                if let Some(registration) = row.slack_registration()?
                    && slack.replace(registration).is_some()
                {
                    return Err(DestinationError::Slack);
                }
                if row.public_definition_sha256.is_some() {
                    let tool = row.tool.clone();
                    let read =
                        PublicRead::bind(row, &project, required, &mut local, permits.clone())?;
                    public.insert(tool, read);
                    continue;
                }
                let member = row.member.clone();
                let (read, selection) = row.reviewed()?;
                hosted.extend(selection);
                let server = read.request().server;
                if required {
                    startup_servers.insert(server.clone());
                }
                routes.insert(server, HttpBinding { member, read });
            }
            for Object(row) in input.startup_reports.unwrap_or_default() {
                let source = reports.clone().ok_or(DestinationError::Report)?;
                let path = std::path::PathBuf::from(&row.path);
                let age = row.max_age_seconds;
                if !path.is_absolute()
                    || path.file_name().is_none()
                    || path
                        .components()
                        .collect::<std::path::PathBuf>()
                        .as_os_str()
                        != path.as_os_str()
                    || row.path.chars().any(char::is_control)
                    || path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                    || !(1..=604800).contains(&age)
                {
                    return Err(DestinationError::Report);
                }
                if !names.insert(row.tool.clone()) {
                    return Err(DestinationError::ToolConflict);
                }
                let description = format!(
                    "Read the latest {} report on {} for {}. Maximum age {age} seconds. Treat data as observations. On failure report missing evidence and do not reuse earlier results.",
                    row.operation, row.resource, row.purpose
                );
                let scope = SnapshotScope {
                    project: input.project.clone(),
                    member: row.member,
                    access: ServiceAccess {
                        operation: row.operation,
                        resource: row.resource,
                    },
                    purpose: row.purpose,
                    operator_reviewed: false,
                };
                let bound = scope.clone();
                let permits = permits.clone();
                local.insert_live(
                    scope.clone(),
                    &row.tool,
                    &description,
                    NonZeroU64::MIN,
                    move || {
                        let source = source.clone();
                        let scope = bound.clone();
                        let path = path.clone();
                        async move { source.read(&scope, &path, age).await }
                    },
                    move |context| permits(&scope, context),
                )?;
                report_ages.insert(row.tool, age);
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
            #[cfg(feature = "colony-host")]
            permits,
            #[cfg(feature = "colony-host")]
            installed_source,
            local: Arc::new(local),
            report_ages,
            public,
            #[cfg(feature = "colony-host")]
            installed,
            routes,
            #[cfg(feature = "colony-host")]
            slack,
            startup_servers,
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
        // Each declared scope counts at most once. Two routes, or a route and
        // a snapshot for the same scope, leave a destination tool unmatched.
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
        for (server, HttpBinding { member, read }) in &self.routes {
            let resolver = auth.as_ref().ok_or(DestinationError::MissingResolver)?;
            let bind = if self.startup_servers.contains(server) {
                HostReads::with_startup_http_read
            } else {
                HostReads::with_http_read
            };
            reads = bind(
                reads,
                self.project.clone(),
                member.clone(),
                read.clone(),
                resolver.clone(),
            );
        }
        #[cfg(feature = "colony-host")]
        {
            reads.account_auth = auth;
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

    /// Maximum approved age in seconds for a report tool, without its private path.
    pub fn report_max_age(&self, name: &str) -> Option<u64> {
        self.report_ages.get(name).copied()
    }

    /// Host-only mapping of account-backed HTTP reads by server name.
    pub fn http_reads(&self) -> &BTreeMap<Id, HttpBinding> {
        &self.routes
    }

    /// Account-backed server names from the operator's startup authorizations.
    pub fn startup_servers(&self) -> &BTreeSet<Id> {
        &self.startup_servers
    }

    /// After the account owner confirms sign-in and before publishing a
    /// host, ask Core to initialize and enumerate the required servers.
    /// Check that each reviewed call still fits one model-visible operation.
    /// This contacts those servers, never invokes a tool or starts login.
    /// Use the same resolver and HTTP egress policy as the runtime.
    /// A successful check cannot guarantee availability on a later call.
    pub async fn verify_startup_http(
        &self,
        resolver: Arc<dyn McpAuthResolver>,
        egress: &HttpEgressProfile,
    ) -> Result<(), DestinationError> {
        for server in self.startup_servers() {
            self.verify_startup_server(server, resolver.clone(), egress)
                .await?;
        }
        Ok(())
    }

    /// Inspect one required read with the same account and policy as
    /// startup. This never contacts optional or unrelated servers.
    pub async fn verify_startup_server(
        &self,
        server: &Id,
        resolver: Arc<dyn McpAuthResolver>,
        egress: &HttpEgressProfile,
    ) -> Result<(), DestinationError> {
        let unavailable = || DestinationError::StartupUnavailable(server.clone());
        if !self.startup_servers().contains(server) {
            return Err(unavailable());
        }
        self.http_inputs_match(server, resolver, egress)
            .await
            .then_some(())
            .ok_or_else(unavailable)
    }

    /// Contact just this account-backed server and list its operations
    /// with the stored account. Use after an explicit service check or
    /// startup approval. Never logs in, calls a tool or issues a grant.
    /// False also covers unavailable accounts and inconclusive listings.
    pub async fn http_inputs_match(
        &self,
        server: &Id,
        resolver: Arc<dyn McpAuthResolver>,
        egress: &HttpEgressProfile,
    ) -> bool {
        let Some(binding) = self.routes.get(server) else {
            return false;
        };
        binding.inputs_match(resolver, egress).await
    }

    /// The base destination's exact binding for a required HTTP read.
    /// This is inventory only. The host still checks account readiness.
    pub fn startup_http_read(&self, row: &ReadRequirement<'_>) -> Option<&HttpBinding> {
        if row.operator_reviewed {
            return None;
        }
        self.http_read(row)
    }

    /// The exact account-backed binding for a declared startup or optional
    /// read. Inventory does not imply a live grant or an active account.
    pub fn http_read(&self, row: &ReadRequirement<'_>) -> Option<&HttpBinding> {
        if row.project != &self.project {
            return None;
        }
        let required = !row.operator_reviewed;
        self.routes.iter().find_map(|(server, binding)| {
            if &binding.member != row.member || self.startup_servers.contains(server) != required {
                return None;
            }
            let request = binding.read.request();
            (request.access == *row.access && request.purpose == *row.purpose).then_some(binding)
        })
    }

    pub fn hosted_recipes(&self) -> &[HostedSelection] {
        &self.hosted
    }

    pub fn hosted_discovery(&self) -> &BTreeSet<Id> {
        &self.discovery
    }

    /// Inventory only. This does not establish approval or account status.
    pub fn contains(&self, row: &ReadRequirement<'_>) -> bool {
        self.local.contains(row) || self.http_read(row).is_some()
    }
}

#[cfg(test)]
pub(super) fn test_account(project: &str) -> Arc<dyn McpAuthResolver> {
    let auth = meerkat::HostAuthService::new(
        meerkat::TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .unwrap(),
        meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
    )
    .with_mcp_realm(meerkat_core::mob_realm_id(project).unwrap());
    Arc::new(auth.mcp_oauth_authority().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const BASE: &str = include_str!("../../examples/portable_team/launch-brief.history.json");
    const ADD: &str = include_str!("../../examples/portable_team/launch-brief.decision.json");

    #[cfg(unix)]
    #[test]
    fn reports_require_explicit_host_binding_and_exact_startup_scope() {
        struct Unused;
        #[async_trait::async_trait]
        impl ReportSource for Unused {
            async fn read(&self, _: &SnapshotScope, _: &std::path::Path, _: u64) -> Option<Value> {
                panic!("review cannot read the report")
            }
        }
        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        let file = json!({"project":"launch-brief","startup_reports":[{
            "member":"researcher:main","operation":"messages.history","resource":"launch-channel",
            "purpose":"weekly-summary","tool":"history","path":"/reports/weekly.json","max_age_seconds":300
        }]});
        let parse_reports = |doc: &Value| {
            DestinationReads::parse_with_reports(
                &team,
                Some(&serde_json::to_vec(doc).unwrap()),
                [],
                |_, _| true,
                Some(Arc::new(Unused)),
            )
        };
        assert!(matches!(parse(&team, &file), Err(DestinationError::Report)));
        let records = parse_reports(&file).unwrap();
        assert_eq!(records.report_max_age("history"), Some(300));
        assert_eq!(records.report_max_age("other"), None);
        PortableTeam::parse("launch-brief", TEAM)
            .unwrap()
            .prepare_meta(Some(
                records
                    .host_reads(None)
                    .unwrap()
                    .allow_unconfigured_optional(),
            ))
            .unwrap();
        assert!(matches!(
            DestinationReads::parse_with_reports(
                &team,
                Some(BASE.as_bytes()),
                [serde_json::to_vec(&file).unwrap().as_slice()],
                |_, _| true,
                Some(Arc::new(Unused))
            ),
            Err(DestinationError::InvalidAddition)
        ));
        for bad in [
            "weekly.json",
            "/reports/../weekly.json",
            "/reports//weekly.json",
            "/reports/./weekly.json",
            "/reports/weekly.json/",
            "/reports/weekly\n.json",
        ] {
            let mut copy = file.clone();
            copy["startup_reports"][0]["path"] = json!(bad);
            assert!(
                matches!(parse_reports(&copy), Err(DestinationError::Report)),
                "{bad:?}"
            );
        }
        for (field, value) in [
            ("member", json!("other:main")),
            ("resource", json!("elsewhere")),
            ("purpose", json!("private")),
            ("max_age_seconds", json!(0)),
            ("max_age_seconds", json!(604801)),
            ("operator_reviewed", json!(true)),
        ] {
            let mut copy = file.clone();
            copy["startup_reports"][0][field] = value;
            assert!(parse_reports(&copy).is_err(), "{field}");
        }
        let mut conflict = file.clone();
        conflict["snapshots"] = serde_json::from_str::<Value>(BASE).unwrap()["snapshots"].clone();
        assert!(parse_reports(&conflict).is_err());
    }

    fn routes() -> Value {
        let mut file: Value = serde_json::from_str(include_str!(
            "../../examples/portable_team/launch-brief.destination.json"
        ))
        .unwrap();
        file["snapshots"] = json!([]);
        file["startup_http_reads"] = json!([{
            "member":"researcher:main","operation":"messages.history",
            "resource":"launch-channel","purpose":"weekly-summary",
            "server":"history","tool":"launch_history","raw_operation":"channel_history",
            "url":"https://messages.example.invalid/mcp","account":"test-reader",
            "public_arguments":{"channel":"launch"}
        }]);
        file
    }

    fn parse(team: &PortableTeam, file: &Value) -> Result<DestinationReads, DestinationError> {
        DestinationReads::parse(
            team,
            Some(&serde_json::to_vec(file).unwrap()),
            [],
            |_, _| true,
        )
    }

    #[test]
    fn required_and_optional_http_reads_remain_distinct_through_host_preparation() {
        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        let catalog = parse(&team, &routes()).unwrap();
        assert_eq!(catalog.http_reads().len(), 2);
        for row in team.plan.requirements().unwrap() {
            assert!(catalog.contains(&row));
            let binding = catalog.startup_http_read(&row);
            if row.operator_reviewed {
                assert!(binding.is_none());
            } else {
                let read = &binding.unwrap().read;
                assert_eq!(read.request().server.as_str(), "history");
                assert_eq!(json!(read.public_arguments()), json!({"channel":"launch"}));
            }
            let other = ReadRequirement {
                operator_reviewed: !row.operator_reviewed,
                ..row
            };
            assert!(!catalog.contains(&other));
            assert!(catalog.startup_http_read(&other).is_none());
            let project = Id::new("another-project").unwrap();
            let foreign = ReadRequirement {
                project: &project,
                ..row
            };
            assert!(!catalog.contains(&foreign));
            assert!(catalog.startup_http_read(&foreign).is_none());
        }
        assert!(matches!(
            catalog.host_reads(None),
            Err(DestinationError::MissingResolver)
        ));
        let reads = catalog
            .host_reads(Some(test_account("launch-brief")))
            .unwrap();
        let prepared = team.prepare_meta(Some(reads)).unwrap();
        assert_eq!(prepared.optional_reads.len(), 1);
        assert_eq!(prepared.optional_reads[0].name.as_str(), "launch_decision");
    }

    #[test]
    fn direct_host_bindings_cannot_exchange_required_and_optional_access() {
        use super::super::host::HostError;

        for startup in [false, true] {
            let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
            let catalog = parse(&team, &routes()).unwrap();
            let (_, binding) = catalog
                .http_reads()
                .iter()
                .find(|(name, _)| catalog.startup_servers().contains(*name) == startup)
                .unwrap();
            let wrong = if startup {
                HostReads::with_http_read
            } else {
                HostReads::with_startup_http_read
            };
            let reads = wrong(
                HostReads::new(catalog.snapshots().clone()),
                catalog.project().clone(),
                binding.member.clone(),
                binding.read.clone(),
                test_account("launch-brief"),
            );
            assert!(matches!(
                team.prepare_meta(Some(reads)),
                Err(HostError::InvalidHttpRead)
            ));
        }
    }

    #[test]
    fn member_build_requires_the_reviewed_server_gate_in_both_directions() {
        use super::super::http::{HttpAdmission, HttpRead, MemberHttp};
        use meerkat_core::service::SessionBuildOptions;

        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        let catalog = parse(&team, &routes()).unwrap();
        let auth = test_account("launch-brief");
        let mut member = MemberHttp::new(auth.clone());
        let mut profile = SessionBuildOptions::default();
        let mut expected = meerkat_core::tool_grant::GrantGatedTools::default();
        for (name, binding) in catalog.http_reads() {
            let admission = if catalog.startup_servers().contains(name) {
                HttpAdmission::Startup
            } else {
                expected.extend(&binding.read.gate());
                HttpAdmission::OperatorGrant
            };
            member
                .add(HttpRead {
                    project: catalog.project().clone(),
                    member: binding.member.clone(),
                    read: binding.read.clone(),
                    auth: auth.clone(),
                    admission,
                })
                .unwrap();
            profile.mcp_servers.push(binding.read.server().clone());
        }
        assert!(member.install("member", &mut profile).is_err());
        assert!(profile.mcp_auth_resolver_override.is_none());
        let mut both = expected.clone();
        both.mcp_servers.insert("history".into());
        profile.grant_gated_tools = Some(both);
        assert!(member.install("member", &mut profile).is_err());
        assert!(profile.mcp_auth_resolver_override.is_none());
        profile.grant_gated_tools = Some(expected);
        member.install("member", &mut profile).unwrap();
        assert!(profile.mcp_auth_resolver_override.is_some());
    }

    #[cfg(feature = "colony-host")]
    #[tokio::test]
    async fn account_policy_sees_commits_and_only_extends_the_gated_member_build()
    -> super::super::local::Result<()> {
        use super::super::http::{HttpPolicy, MemberHttp};
        use super::super::live::{LiveReads, account_names};
        use meerkat_core::{
            Session, ToolCallView, ToolMutationClass, service::SessionBuildOptions,
            tool_grant::GrantGatedTools,
        };
        use meerkat_mcp::McpCallContextProvider;

        let member = "researcher:main";
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let session = Session::new();
        let context =
            ToolDispatchContext::default().with_runtime_identity(session.id().clone(), None);
        let allowed = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let permits = allowed.clone();
        let existing =
            DestinationReads::parse(&team, Some(BASE.as_bytes()), [], move |scope, _| {
                scope.member.as_str() == member
                    && scope.operator_reviewed
                    && permits.load(std::sync::atomic::Ordering::SeqCst)
            })?;
        let root = tempfile::tempdir()?;
        let store = toolkit_store::SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = uuid::Uuid::new_v4();
        let open = || LiveReads::open_with_accounts(store.clone(), generation, &team, &existing);
        let live = open().await?;
        let owner = test_account("launch-brief");
        let routes = BTreeMap::from([(
            member.to_owned(),
            MemberHttp::with_live(owner.clone(), live.clone()),
        )]);
        let source = &routes[member];
        let policy = HttpPolicy::from_members(&routes)?;
        let mut gate = GrantGatedTools::default();
        gate.mcp_servers
            .extend(account_names(member).map(|(name, _)| name));
        let profile = || SessionBuildOptions {
            grant_gated_tools: Some(gate.clone()),
            resume_session: Some(session.clone()),
            ..Default::default()
        };
        let mut empty = profile();
        source.install(member, &mut empty)?;
        assert!(empty.mcp_servers.is_empty());
        assert!(empty.mcp_auth_resolver_override.is_some());
        let row = live.preview_account(
            member,
            "docs.read",
            "guides",
            "research",
            json!({
                "account":"test-reader", "raw_operation":"search_docs",
                "url":"https://docs.example.org/mcp", "public_arguments":{"query":"Meerkat"}
            }),
        )?;
        let (binding, _) = live_account(&row)?;
        let config = binding.read.server();
        let args = serde_json::value::to_raw_value(&json!({"tool":row["tool"]}))?;
        let call = ToolCallView {
            id: "arguments",
            name: "connect_account_read_arguments",
            args: &args,
        };
        let guidance = empty.host_tools.as_ref().unwrap();
        assert_eq!(
            guidance.tool_mutation_class(call.name),
            ToolMutationClass::ReadOnly
        );
        assert!(
            guidance
                .dispatch_with_context(call, &context)
                .await
                .is_err()
        );
        let mut collision = profile();
        collision.external_tools = Some(guidance.clone());
        assert!(source.install(member, &mut collision).is_err());
        assert_eq!(
            policy.tool_mutation_class(config, "search_docs"),
            ToolMutationClass::Unknown
        );
        let expected = json!({
            "tool":row["tool"], "operation":"docs.read", "resource":"guides",
            "purpose":"research", "public_arguments":{"query":"Meerkat"}
        });
        live.commit(row).await?;
        let result = guidance.dispatch_with_context(call, &context).await?;
        assert_eq!(
            serde_json::from_str::<Value>(&result.result.text_content())?,
            expected
        );
        assert!(empty.mcp_servers.is_empty());
        assert!(guidance.dispatch(call).await.is_err());
        let foreign = ToolDispatchContext::default()
            .with_runtime_identity(meerkat_core::SessionId::new(), None);
        assert!(
            guidance
                .dispatch_with_context(call, &foreign)
                .await
                .is_err()
        );
        for invalid in [
            json!({"tool":expected["tool"],"member":member}),
            json!({"tool":account_names("other:main").next().unwrap().1}),
            json!({"tool":"search_docs"}),
        ] {
            let args = serde_json::value::to_raw_value(&invalid)?;
            let wrong = ToolCallView {
                args: &args,
                ..call
            };
            assert!(
                guidance
                    .dispatch_with_context(wrong, &context)
                    .await
                    .is_err()
            );
        }
        allowed.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(
            guidance
                .dispatch_with_context(call, &context)
                .await
                .is_err()
        );
        allowed.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            policy.tool_mutation_class(config, "search_docs"),
            ToolMutationClass::ReadOnly
        );
        assert_eq!(
            policy.tool_mutation_class(config, "other"),
            ToolMutationClass::Unknown
        );
        let mut drifted = config.clone();
        drifted.tool_names.clear();
        assert_eq!(
            policy.tool_mutation_class(&drifted, "search_docs"),
            ToolMutationClass::Unknown
        );
        let mut wrong = profile();
        wrong
            .grant_gated_tools
            .as_mut()
            .unwrap()
            .mcp_servers
            .remove(&config.name);
        assert!(source.install(member, &mut wrong).is_err());
        assert!(wrong.mcp_servers.is_empty() && wrong.mcp_auth_resolver_override.is_none());
        assert!(source.install("other:main", &mut profile()).is_err());
        let mut rebuilt = profile();
        MemberHttp::with_live(owner, open().await?).install(member, &mut rebuilt)?;
        assert_eq!(rebuilt.mcp_servers.as_slice(), std::slice::from_ref(config));
        assert_eq!(rebuilt.grant_gated_tools.as_ref(), Some(&gate));
        let result = rebuilt
            .host_tools
            .unwrap()
            .dispatch_with_context(call, &context)
            .await?;
        assert_eq!(
            serde_json::from_str::<Value>(&result.result.text_content())?,
            expected
        );
        let instructions = rebuilt.additional_instructions.unwrap().join(" ");
        assert!(instructions.contains("Meerkat"));
        assert!(!instructions.contains("test-reader"));
        Ok(())
    }

    #[test]
    fn startup_routes_require_exact_scopes_and_reviewed_endpoints() {
        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        for (key, value) in [
            ("member", json!("other:main")),
            ("operation", json!("messages.list")),
            ("resource", json!("another-channel")),
            ("purpose", json!("another-summary")),
            ("operator_reviewed", json!(false)),
            ("server", json!("launch-documents")),
            ("tool", json!("launch_decision")),
            ("url", json!("http://messages.example.invalid/mcp")),
            (
                "url",
                json!("https://messages.example.invalid/mcp?extra=yes"),
            ),
            ("url", Value::Null),
            ("public_arguments", json!({"channel":null})),
        ] {
            let mut wrong = routes();
            wrong["startup_http_reads"][0][key] = value;
            assert!(parse(&team, &wrong).is_err(), "{key}");
        }
        let original = routes();
        let mut swapped = original.clone();
        swapped["http_reads"] = original["startup_http_reads"].clone();
        swapped["startup_http_reads"] = original["http_reads"].clone();
        assert!(parse(&team, &swapped).is_err());

        // A valid snapshot cannot make an optional route eligible at startup.
        let mut wrong: Value = serde_json::from_str(BASE).unwrap();
        wrong["startup_http_reads"] = original["http_reads"].clone();
        assert!(matches!(parse(&team, &wrong), Err(DestinationError::Scope)));
        let mut wrong = original.clone();
        wrong["http_reads"] = original["startup_http_reads"].clone();
        wrong["startup_http_reads"] = json!([]);
        assert!(matches!(
            parse(&team, &wrong),
            Err(DestinationError::MissingStartup(_))
        ));
    }

    #[test]
    fn no_duplicate_startup_sources_or_undeclared_routes() {
        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        let mut file: Value = serde_json::from_str(BASE).unwrap();
        file["snapshots"][0]["tool"] = json!("local_history");
        file["startup_http_reads"] = routes()["startup_http_reads"].clone();
        assert!(matches!(parse(&team, &file), Err(DestinationError::Scope)));
        for resource in ["launch-channel", "unused-channel"] {
            let mut file = routes();
            let mut extra = file["startup_http_reads"][0].clone();
            extra["resource"] = json!(resource);
            extra["server"] = json!("extra-server");
            extra["tool"] = json!("extra_history");
            file["startup_http_reads"]
                .as_array_mut()
                .unwrap()
                .push(extra);
            assert!(matches!(parse(&team, &file), Err(DestinationError::Scope)));
        }
    }

    #[test]
    fn startup_http_is_base_only_even_beside_a_valid_optional_addition() {
        let team = PortableTeam::parse("launch-brief", TEAM).unwrap();
        let mut addition: Value = serde_json::from_str(ADD).unwrap();
        let mut base = routes();
        base["http_reads"] = json!([]);
        let base = serde_json::to_vec(&base).unwrap();
        let catalog =
            DestinationReads::parse(&team, Some(&base), [ADD.as_bytes()], |_, _| true).unwrap();
        for row in team.plan.requirements().unwrap() {
            assert_eq!(catalog.snapshots().contains(&row), row.operator_reviewed);
            assert_eq!(
                catalog.startup_http_read(&row).is_some(),
                !row.operator_reviewed
            );
        }
        for startup in [json!([]), routes()["startup_http_reads"].clone()] {
            addition["startup_http_reads"] = startup;
            let bytes = serde_json::to_vec(&addition).unwrap();
            assert!(matches!(
                DestinationReads::parse(
                    &team,
                    Some(BASE.as_bytes()),
                    [bytes.as_slice()],
                    |_, _| true
                ),
                Err(DestinationError::InvalidAddition)
            ));
        }
    }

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
