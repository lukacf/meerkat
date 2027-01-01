//! Acquire missing tools in an existing standalone agent. Discovery describes
//! software the host can provision, even when the runtime has no MCP servers.
//! The host reviews and retains software independently of Core's access grant.
//! Never reuse a server/tool pair for a different manifest while any decision
//! or grant for it survives. Grants apply to all arguments of a published tool.

#[cfg(all(
    feature = "remote-mcpb",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod acquisition;
#[cfg(all(
    feature = "remote-mcpb",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod download;
#[cfg(feature = "public-mcp")]
pub mod http;
#[cfg(all(
    feature = "agent-host",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod http_routes;
#[cfg(any(feature = "meta-host", feature = "connector-research"))]
pub mod lead;
#[cfg(all(
    feature = "local-live",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod live;
#[cfg(all(
    feature = "local-mcpb",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod mcpb;
#[cfg(all(
    feature = "remote-mcpb",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod npm;
#[cfg(feature = "connector-research")]
pub mod proposal;
#[cfg(all(
    feature = "remote-mcpb",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod recipe;
#[cfg(feature = "connector-research")]
pub mod research;
#[cfg(any(
    feature = "colony-host",
    all(
        feature = "agent-host",
        any(target_os = "linux", target_os = "macos", windows)
    )
))]
pub mod slack;
#[cfg(feature = "remote-mcpb")]
mod slack_endpoint;
#[cfg(all(
    feature = "remote-mcpb",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod workbook;
#[cfg(feature = "remote-mcpb")]
pub mod write;

/// Raw operation names shared by live public discovery and research proposals.
#[cfg(any(
    feature = "public-mcp",
    feature = "meta-host",
    feature = "connector-research"
))]
fn valid_public_operation(name: &str) -> bool {
    name.len() <= 128
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

use crate::embedded::{ConnectorNeed, ReadPlan};
use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, SessionId, SessionRuntimeBindings, ToolCallView, ToolCatalogCapabilities,
    ToolDef, ToolDispatchContext, ToolDispatchOutcome, ToolError, ToolMutationClass, ToolResult,
    approval::review::ReviewEntrySupport,
    tool_grant::{
        REQUEST_TOOL_GRANT_TOOL, SessionToolGrants, ToolGrantAgentRequest,
        ToolGrantAgentRequestRefusal, ToolGrantTarget,
    },
    tool_scope::GeneratedToolVisibilityOwner,
    types::ToolName,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
pub use toolkit_package::{ContentDigest, DeclaredEffect, Id};

const FIND: &str = "find_connector";
const REQUEST: &str = "request_connector";
const SUGGEST_PUBLIC_SERVER: &str = "suggest_public_server";
pub const RECOMMEND_REGISTRY_SERVER: &str = "recommend_registry_server";
pub const RECOMMEND_REGISTRY_PACKAGE: &str = "recommend_registry_package";
pub const RECOMMEND_REGISTRY_NPM: &str = "recommend_registry_npm";

/// Reserved even before a host enables recommendations on the session.
pub fn is_registry_recommendation_tool(name: &str) -> bool {
    matches!(
        name,
        RECOMMEND_REGISTRY_SERVER | RECOMMEND_REGISTRY_PACKAGE | RECOMMEND_REGISTRY_NPM
    )
}

fn argument_limit(name: &str) -> usize {
    match name {
        // Allow room for the JSON-encoded input schema of one suggested tool.
        #[cfg(feature = "connector-research")]
        proposal::NAME => 32 * 1024,
        name if is_registry_recommendation_tool(name) => 8192,
        _ => 4096,
    }
}

/// A trusted host's public description of one provisionable operation.
/// `manifest` pins the complete validated activation, including the package,
/// software, policy and configuration digests. A package's self-declared
/// effect alone cannot establish the host's classification.
#[derive(Clone, Debug, Serialize)]
pub struct Connector {
    pub manifest: ContentDigest,
    pub server: Id,
    /// Raw MCP operation, before Core publishes the host's chosen name.
    pub operation: Id,
    pub tool: String,
    pub effect: DeclaredEffect,
    pub description: String,
    pub duration_ms: u64,
}

impl Connector {
    pub fn id(&self) -> ContentDigest {
        ContentDigest::of_bytes(
            &toolkit_package::canonical_json(self).expect("serializable connector"),
        )
    }
    pub fn target(&self) -> ToolGrantTarget {
        ToolGrantTarget::McpServer {
            server: self.server.to_string(),
            tools: Some(BTreeSet::from([ToolName::from(self.tool.as_str())])),
        }
    }
    pub fn reason(&self) -> String {
        format!(
            "Connect {:?} {} via {} [{}]",
            self.effect,
            self.operation,
            self.server,
            self.id()
        )
    }
    fn matches(&self, need: &str) -> bool {
        let haystack = format!(
            "{} {} {} {}",
            self.server, self.operation, self.tool, self.description
        )
        .to_lowercase();
        need.split_whitespace()
            .all(|term| haystack.contains(&term.to_lowercase()))
    }
}

/// Immutable host snapshot for one discovery or request. Hosts can publish
/// newly reviewed software without rebuilding an agent. Resolve against the
/// current snapshot on every request, never the model's copy of a search hit.
#[derive(Clone, Debug, Default)]
pub struct Catalog(Arc<[Connector]>);

impl Catalog {
    const MAX_DESCRIPTION_BYTES: usize = 512;

    fn valid_metadata(description: &str, tool: &str) -> bool {
        !(description.trim().is_empty()
            || description.len() > Self::MAX_DESCRIPTION_BYTES
            || description.chars().any(char::is_control)
            || !(1..=64).contains(&tool.len())
            || !tool
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || is_registry_recommendation_tool(tool)
            || matches!(
                tool,
                FIND | REQUEST
                    | REQUEST_TOOL_GRANT_TOOL
                    | "request_connected_read"
                    | "propose_connector"
                    | SUGGEST_PUBLIC_SERVER
                    | meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME
                    | meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME
            ))
    }

    pub fn new(entries: Vec<Connector>) -> Result<Self, &'static str> {
        let mut names = BTreeSet::new();
        let mut servers = std::collections::BTreeMap::new();
        for entry in &entries {
            if !Self::valid_metadata(&entry.description, &entry.tool)
                || entry.duration_ms == 0
                || !names.insert(&entry.tool)
                || servers
                    .insert(&entry.server, &entry.manifest)
                    .is_some_and(|old| old != &entry.manifest)
            {
                return Err("Invalid or ambiguous connector declaration");
            }
        }
        Ok(Self(entries.into()))
    }
    // A cursor identifies the exact last offer, never an offset into a
    // potentially changed catalog. Replacements must be rediscovered.
    fn page(&self, need: &str, after: Option<&ContentDigest>) -> Option<(Vec<&Connector>, bool)> {
        let mut matches = self.0.iter().filter(|entry| entry.matches(need));
        if let Some(id) = after {
            matches.find(|entry| entry.id() == *id)?;
        }
        let entries = matches.by_ref().take(10).collect();
        Some((entries, matches.next().is_some()))
    }

    // On a multi-word miss, suggest only terms from the original query.
    // A partial match never returns an offer or a requestable candidate ID.
    fn refinements<'a>(&self, need: &'a str, extra: impl Fn(&str) -> bool) -> Vec<&'a str> {
        if need.split_whitespace().nth(1).is_none() {
            return Vec::new();
        }
        let mut terms = Vec::new();
        for term in need
            .split_whitespace()
            .filter(|term| term.chars().count() >= 3)
        {
            if !terms.contains(&term)
                && (self.0.iter().any(|entry| entry.matches(term)) || extra(term))
            {
                terms.push(term);
                if terms.len() == 4 {
                    break;
                }
            }
        }
        terms
    }

    /// Match a reviewed team's requirements using the same candidate IDs
    /// as agent discovery. The host maps the complete project, member,
    /// operation, resource and purpose. A missing, withdrawn or differently
    /// classified candidate stays unresolved. Even a match proves no grant,
    /// installation or live readiness. Never call an installer in `select`.
    pub fn plan<'a>(
        &'a self,
        plan: &'a ReadPlan,
        mut select: impl FnMut(ConnectorNeed<'a>) -> Option<ContentDigest> + 'a,
    ) -> impl Iterator<Item = (ConnectorNeed<'a>, Option<&'a Connector>)> + 'a {
        plan.connector_needs().map(move |need| {
            let candidate = select(need)
                .and_then(|id| self.get(&id))
                .filter(|entry| &entry.effect == need.effect);
            (need, candidate)
        })
    }

    pub fn get(&self, id: &ContentDigest) -> Option<&Connector> {
        self.0.iter().find(|entry| entry.id() == *id)
    }
}

/// Mount on the original session alongside its grant-gated MCP router.
/// The catalog callback reads only local reviewed metadata. An optional
/// research executor can be added explicitly for public search misses.
pub struct ConnectorTools {
    session: SessionId,
    visibility: GeneratedToolVisibilityOwner,
    grants: Arc<dyn SessionToolGrants>,
    catalog: Box<dyn Fn() -> Result<Catalog, &'static str> + Send + Sync>,
    definitions: Arc<[Arc<ToolDef>]>,
    #[cfg(feature = "connector-research")]
    search: Option<Arc<dyn meerkat_llm_core::WebSearchExecutor>>,
    #[cfg(feature = "remote-mcpb")]
    registry: Option<Arc<research::registry::Registry>>,
    #[cfg(feature = "remote-mcpb")]
    recommendations: Option<Arc<dyn research::registry::RegistryRecommendationSink>>,
    #[cfg(feature = "connector-research")]
    proposals: Option<Arc<dyn proposal::ProposalSink>>,
    #[cfg(feature = "agent-host")]
    servers: Option<Arc<dyn proposal::PublicServerSink>>,
    #[cfg(feature = "connector-research")]
    publisher: Option<Arc<research::publisher::PublisherReference>>,
    #[cfg(feature = "connector-research")]
    setups: Vec<proposal::LocalSetup>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    need: String,
    #[serde(default)]
    public_search: bool,
    #[cfg(feature = "remote-mcpb")]
    #[serde(default)]
    registry_search: bool,
    #[cfg(feature = "remote-mcpb")]
    #[serde(default, deserialize_with = "research::registry::registry_after")]
    registry_after: Option<ContentDigest>,
    after: Option<ContentDigest>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: ContentDigest,
}

// Provider-native web search is a separate tool. Advertising a catalog
// search switch without an executor misdirects models away from that tool.
fn find_definition(public_search: bool, registry_search: bool) -> Arc<ToolDef> {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "need": {"type":"string","minLength":1,"maxLength":256},
            "after": {"type":"string","pattern":"^[a-f0-9]{64}$"}
        },
        "required": ["need"],
        "additionalProperties": false
    });
    let mut description = String::from(
        "Find reviewed integrations by one short service name or keyword. All words must match. Try a single suggested local term on a miss. Pass next_after as after with the same need for more. Candidates require a separate access request.",
    );
    if public_search {
        schema["properties"]["public_search"] = json!({"type":"boolean"});
        description.push_str(" Set public_search only for a public query without private details and when external search is allowed. Search evidence cannot be installed directly.");
    }
    if registry_search {
        schema["properties"]["registry_search"] = json!({"type":"boolean"});
        schema["properties"]["registry_after"] =
            json!({"type":"string","pattern":"^[a-f0-9]{64}$"});
        description.push_str(" Set registry_search=true on a separate call for hosted MCP directory leads and unverified MCPB and npm packages. Use a short public service keyword as need (2–80 ASCII letters, digits, dots, dashes or underscores). For more directory results pass registry.next_after as registry_after with registry_search=true and the same need. Never send private details. Listing a server grants no access.");
    }
    Arc::new(ToolDef::new(FIND, description, schema))
}

impl ConnectorTools {
    pub fn new(
        runtime: &SessionRuntimeBindings,
        catalog: impl Fn() -> Result<Catalog, &'static str> + Send + Sync + 'static,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            session: runtime.session_id().clone(),
            grants: runtime
                .tool_grants()
                .cloned()
                .ok_or("Session needs a native grant host")?,
            visibility: runtime.tool_visibility_owner().clone(),
            catalog: Box::new(catalog),
            definitions: Arc::from([
                find_definition(false, false),
                Arc::new(ToolDef::new(
                    REQUEST,
                    "Request access to one connector by its exact candidate id. Ask for every tool needed. Wait for the host to provision it and the tool to appear before using it.",
                    json!({"type":"object","properties":{"id":{"type":"string","pattern":"^[a-f0-9]{64}$"}},"required":["id"],"additionalProperties":false}),
                )),
            ]),
            #[cfg(feature = "connector-research")]
            search: None,
            #[cfg(feature = "remote-mcpb")]
            registry: None,
            #[cfg(feature = "remote-mcpb")]
            recommendations: None,
            #[cfg(feature = "connector-research")]
            proposals: None,
            #[cfg(feature = "agent-host")]
            servers: None,
            #[cfg(feature = "connector-research")]
            publisher: None,
            #[cfg(feature = "connector-research")]
            setups: Vec::new(),
        })
    }

    #[cfg(feature = "connector-research")]
    pub fn with_public_search(
        mut self,
        search: Arc<dyn meerkat_llm_core::WebSearchExecutor>,
    ) -> Self {
        self.search = Some(search);
        self.refresh_find();
        self
    }

    /// Enable public directory research for an ungoverned session. Use a
    /// fresh registry per session and close it before revealing private data.
    #[cfg(feature = "remote-mcpb")]
    pub fn with_registry_search(mut self, registry: Arc<research::registry::Registry>) -> Self {
        self.registry = Some(registry);
        self.refresh_find();
        self.mount_registry_recommendations();
        self
    }

    /// Let the agent recommend observed servers and packages for inspection.
    /// The tools stay disabled until [Self::with_registry_search] supplies
    /// this session's registry. Neither a recommendation nor the registry
    /// evidence authorizes contact, installation, launch or access.
    #[cfg(feature = "remote-mcpb")]
    pub fn with_registry_recommendations(
        mut self,
        sink: Arc<dyn research::registry::RegistryRecommendationSink>,
    ) -> Self {
        self.recommendations = Some(sink);
        self.mount_registry_recommendations();
        self
    }

    #[cfg(feature = "remote-mcpb")]
    fn mount_registry_recommendations(&mut self) {
        if self.registry.is_some()
            && self.recommendations.is_some()
            && !self
                .definitions
                .iter()
                .any(|tool| is_registry_recommendation_tool(tool.name.as_str()))
        {
            let mut definitions = self.definitions.to_vec();
            definitions.extend(research::registry::recommend::definitions());
            self.definitions = definitions.into();
        }
    }

    #[cfg(feature = "connector-research")]
    fn refresh_find(&mut self) {
        #[cfg(feature = "remote-mcpb")]
        let mounted = self.registry.is_some();
        #[cfg(not(feature = "remote-mcpb"))]
        let mounted = false;
        let find = Arc::make_mut(&mut self.definitions)
            .iter_mut()
            .find(|tool| tool.name.as_str() == FIND)
            .expect("ConnectorTools always defines find_connector");
        *find = find_definition(self.search.is_some(), mounted);
    }

    /// Enable software suggestions. Only the host can promote a suggestion
    /// to a reviewed candidate through its catalog.
    #[cfg(feature = "connector-research")]
    pub fn with_proposals(mut self, sink: Arc<dyn proposal::ProposalSink>) -> Self {
        if self.proposals.is_none() {
            let mut definitions = self.definitions.to_vec();
            definitions.push(proposal::definition());
            self.definitions = definitions.into();
        }
        self.proposals = Some(sink);
        self
    }

    /// Accept unverified public addresses for separate operator review.
    /// This does not enable search or authorize a connection.
    #[cfg(feature = "agent-host")]
    pub fn with_public_server_suggestions(
        mut self,
        sink: Arc<dyn proposal::PublicServerSink>,
    ) -> Self {
        if self.servers.is_none() {
            let mut definitions = self.definitions.to_vec();
            definitions.push(proposal::server::definition());
            self.definitions = definitions.into();
        }
        self.servers = Some(sink);
        self
    }

    /// Supply independently checked public documents before adding a
    /// registration lead. No model query is sent to the publisher.
    #[cfg(feature = "connector-research")]
    pub fn with_publisher_reference(
        mut self,
        reference: Arc<research::publisher::PublisherReference>,
    ) -> Result<Self, &'static str> {
        if self.publisher.is_some() {
            return Err("A publisher reference is already configured");
        }
        self.publisher = Some(reference);
        Ok(self)
    }

    /// Advertise a host setup option on a local miss. Register the proposal
    /// sink first. Actual catalog entries always take precedence.
    #[cfg(feature = "connector-research")]
    pub fn with_local_setup(mut self, setup: proposal::LocalSetup) -> Result<Self, &'static str> {
        if self.proposals.is_none()
            || (setup.requires_registration
                && self.search.is_none()
                && !self
                    .publisher
                    .as_ref()
                    .is_some_and(|p| p.supports(&setup.source, setup.operation.as_str())))
            || self.setups.len() >= 10
            || !lead::valid(
                setup.server.as_str(),
                setup.provider.as_str(),
                &setup.source,
                setup.operation.as_str(),
                &setup.description,
            )
            || self.setups.iter().any(|other| {
                other.server == setup.server
                    || other.tool == setup.tool
                    || (other.source == setup.source && other.operation == setup.operation)
            })
        {
            return Err(
                "Expected distinct local software with public metadata and a proposal host",
            );
        }
        self.setups.push(setup);
        Ok(self)
    }

    async fn find(
        &self,
        call: ToolCallView<'_>,
        _context: &ToolDispatchContext,
        catalog: &Catalog,
    ) -> Result<Value, ToolError> {
        let invalid = || {
            ToolError::invalid_arguments(FIND, "Expected a short service name or public keywords")
        };
        let Find {
            need,
            public_search,
            #[cfg(feature = "remote-mcpb")]
            registry_search,
            #[cfg(feature = "remote-mcpb")]
            registry_after,
            after,
        } = call.parse_args().map_err(|_| invalid())?;
        #[cfg(feature = "remote-mcpb")]
        if (registry_search && (public_search || after.is_some() || self.registry.is_none()))
            || (registry_after.is_some() && !registry_search)
        {
            return Err(ToolError::invalid_arguments(
                FIND,
                "Registry pages require registry_search=true on an enabled host without public_search or local after",
            ));
        }
        if need.trim().is_empty() || need.len() > 256 || need.chars().any(char::is_control) {
            return Err(invalid());
        }
        let (entries, more) = catalog.page(&need, after.as_ref()).ok_or_else(|| {
            ToolError::invalid_arguments(
                FIND,
                "The catalog or search changed. Repeat the search without after.",
            )
        })?;
        let candidates: Vec<_> = entries
            .iter()
            .map(|entry| {
                json!({
                    "id":entry.id(),"description":entry.description, "operation":entry.operation,
                    "effect":entry.effect,"tool":entry.tool,"duration_ms":entry.duration_ms
                })
            })
            .collect();
        let mut response = json!({"candidates":candidates,"more":more});
        if more {
            response["next_after"] =
                candidates.last().expect("nonempty connector page")["id"].clone();
        }
        if entries.is_empty() && after.is_none() {
            #[cfg(feature = "remote-mcpb")]
            if registry_search {
                let registry = self.registry.as_ref().ok_or_else(invalid)?;
                response["registry"] = registry
                    .search(&need, registry_after.as_ref(), call, _context)
                    .await?;
                return Ok(response);
            }
            if !public_search {
                #[cfg(feature = "connector-research")]
                if proposal::LocalSetup::suggest(
                    &self.setups,
                    catalog,
                    &need,
                    self.publisher.as_deref(),
                    &mut response,
                ) {
                    return Ok(response);
                }
                let terms = catalog.refinements(&need, |_term| {
                    #[cfg(feature = "connector-research")]
                    {
                        self.setups.iter().any(|s| s.matches(catalog, _term))
                    }
                    #[cfg(not(feature = "connector-research"))]
                    {
                        false
                    }
                });
                if !terms.is_empty() {
                    response["local_terms"] = json!(terms);
                    response["next"] = json!(
                        "No exact match. Search the local catalog again with a single term from local_terms. Check that the returned operation actually fits the task before requesting access."
                    );
                    return Ok(response);
                }
            }
            response["next"] = json!(
                "Research public MCP providers and submit evidence to the host for software review. Retry discovery when a reviewed candidate is available."
            );
            if public_search {
                #[cfg(feature = "connector-research")]
                if let Some(search) = &self.search {
                    response["research"] =
                        research::research_for_tool(search.as_ref(), &need, call, _context)
                            .await
                            .map_err(ToolError::execution_failed)?;
                    return Ok(response);
                }
                response["public_search"] = json!("unavailable");
            }
        }
        Ok(response)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for ConnectorTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.definitions.clone()
    }
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }
    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        match name {
            FIND => ToolMutationClass::ReadOnly,
            REQUEST => ToolMutationClass::Mutating,
            #[cfg(feature = "remote-mcpb")]
            name if is_registry_recommendation_tool(name)
                && self.registry.is_some()
                && self.recommendations.is_some() =>
            {
                ToolMutationClass::Mutating
            }
            #[cfg(feature = "connector-research")]
            proposal::NAME if self.proposals.is_some() => ToolMutationClass::Mutating,
            #[cfg(feature = "agent-host")]
            SUGGEST_PUBLIC_SERVER if self.servers.is_some() => ToolMutationClass::Mutating,
            _ => ToolMutationClass::Unknown,
        }
    }
    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if self.tool_mutation_class(name) == ToolMutationClass::Mutating {
            ReviewEntrySupport::ConsumesAtEntry
        } else {
            ReviewEntrySupport::Unsupported
        }
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::access_denied(call.name))
    }
    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let denied = || ToolError::access_denied(call.name);
        if !self
            .definitions
            .iter()
            .any(|tool| tool.name.as_str() == call.name)
        {
            return Err(ToolError::not_found(call.name));
        }
        if context.origin_session_id() != Some(&self.session)
            || call.id.trim().is_empty()
            || call.id.len() > 512
            || call.args.get().len() > argument_limit(call.name)
        {
            return Err(denied());
        }
        let run_id = context.run_id().ok_or_else(denied)?;
        #[cfg(feature = "remote-mcpb")]
        if is_registry_recommendation_tool(call.name) {
            let result = research::registry::recommend::dispatch(
                self.registry.as_deref().ok_or_else(denied)?,
                self.recommendations.as_deref().ok_or_else(denied)?,
                &self.session,
                run_id,
                call,
                context,
            )
            .await?;
            return Ok(ToolResult::new(call.id.into(), result.to_string(), false).into());
        }
        if !call.args.get().trim_start().starts_with('{') {
            return Err(denied());
        }
        #[cfg(feature = "connector-research")]
        if call.name == proposal::NAME {
            let sink = self.proposals.as_deref().ok_or_else(denied)?;
            let result = proposal::dispatch(sink, call, context).await?;
            return Ok(ToolResult::new(call.id.into(), result.to_string(), false).into());
        }
        #[cfg(feature = "agent-host")]
        if call.name == SUGGEST_PUBLIC_SERVER {
            let sink = self.servers.as_deref().ok_or_else(denied)?;
            let result = proposal::server::dispatch(sink, call, context).await?;
            return Ok(ToolResult::new(call.id.into(), result.to_string(), false).into());
        }
        let catalog = (self.catalog)()
            .map_err(|_| ToolError::execution_failed("Connector catalog unavailable"))?;
        let value = if call.name == FIND {
            self.find(call, context, &catalog).await?
        } else {
            let Request { id } = call.parse_args().map_err(|_| {
                ToolError::invalid_arguments(REQUEST, "Expected only the candidate id")
            })?;
            let offer = catalog.get(&id).ok_or_else(denied)?;
            if !self
                .visibility
                .visibility_state()
                .is_ok_and(|state| state.tool_grant_gates_server(offer.server.as_str()))
            {
                return Err(denied());
            }
            let target = offer.target();
            let reason = offer.reason();
            let _entered = context.enter_reviewed_effect(call, None)?;
            let receipt = self
                .grants
                .request_grant(ToolGrantAgentRequest {
                    target: &target,
                    duration: Duration::from_millis(offer.duration_ms),
                    reason: Some(&reason),
                    run_id,
                    call_id: call.id,
                })
                .await
                .map_err(|e| match e {
                    ToolGrantAgentRequestRefusal::NotTaken
                    | ToolGrantAgentRequestRefusal::Invalid(_) => denied(),
                    _ => ToolError::execution_failed(
                        "Request outcome uncertain. Check with the host.",
                    ),
                })?;
            json!({"phase":receipt.phase.as_str(),"request_id":receipt.decision_id.as_str(),
                "joined":receipt.joined,"tool":offer.tool,"duration_ms":receipt.duration_ms})
        };
        Ok(ToolResult::new(call.id.into(), value.to_string(), false).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_executor_backed_catalog_advertises_public_search() {
        for enabled in [false, true] {
            let tool = find_definition(enabled, false);
            assert_eq!(
                tool.input_schema["properties"]
                    .get("public_search")
                    .is_some(),
                enabled
            );
            assert_eq!(tool.description.contains("public_search"), enabled);
        }
    }

    #[test]
    fn directory_and_public_search_are_independent_opt_ins() {
        for registry in [false, true] {
            for web in [false, true] {
                let definition = find_definition(web, registry);
                let properties = &definition.input_schema["properties"];
                assert_eq!(properties.get("public_search").is_some(), web);
                assert_eq!(properties.get("registry_search").is_some(), registry);
                assert_eq!(properties.get("registry_after").is_some(), registry);
                assert_eq!(definition.description.contains("registry_search"), registry);
            }
        }
    }

    fn entry() -> Connector {
        Connector {
            server: Id::new("workbooks").unwrap(),
            operation: Id::new("create").unwrap(),
            tool: "excel_create".into(),
            manifest: ContentDigest::of_bytes(b"v1"),
            duration_ms: 600_000,
            description: "Create an Excel workbook in the output folder".into(),
            effect: DeclaredEffect::Write,
        }
    }

    #[test]
    fn suggested_terms_do_not_turn_a_partial_match_into_a_candidate() {
        let catalog = Catalog::new(vec![entry()]).unwrap();
        assert!(catalog.page("Excel delete", None).unwrap().0.is_empty());
        assert_eq!(
            catalog.refinements("Excel delete Excel", |_| false),
            ["Excel"]
        );
        assert_eq!(catalog.page("Excel", None).unwrap().0.len(), 1);
        assert!(catalog.refinements("other", |_| false).is_empty());
        assert!(catalog.refinements("unknown service", |_| false).is_empty());
        assert!(catalog.refinements("in an", |_| false).is_empty());
        assert!(
            Catalog::default()
                .refinements("Excel workbook", |_| false)
                .is_empty()
        );
    }

    #[test]
    fn a_search_after_ten_matches_reaches_the_last_candidate() {
        let catalog = Catalog::new(
            (0..11)
                .map(|index| Connector {
                    tool: format!("excel_{index}"),
                    ..entry()
                })
                .collect(),
        )
        .unwrap();
        let (first, more) = catalog.page("excel", None).unwrap();
        assert!(more);
        assert_eq!(first.len(), 10);
        let cursor = first[9].id();
        let (second, more) = catalog.page("excel", Some(&cursor)).unwrap();
        assert!(!more);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].tool, "excel_10");
        assert!(catalog.page("slack", Some(&cursor)).is_none());
        assert!(Catalog::default().page("excel", Some(&cursor)).is_none());
    }

    #[test]
    fn studio_plan_matches_exact_members_without_enabling_writes() {
        let plan = ReadPlan::parse(
            "daily-arcade",
            include_bytes!("../tests/provisioning/studio.json"),
        )
        .unwrap();
        assert!(plan.validate_reads().is_err());
        let issues = Connector {
            server: Id::new("issues").unwrap(),
            operation: Id::new("list").unwrap(),
            tool: "read_issues".into(),
            effect: DeclaredEffect::Read,
            description: "Read this studio's game ideas".into(),
            ..entry()
        };
        let publish = Connector {
            server: Id::new("releases").unwrap(),
            operation: Id::new("upload").unwrap(),
            tool: "publish_build".into(),
            effect: DeclaredEffect::Write,
            description: "Upload this studio's game".into(),
            ..entry()
        };
        let catalog = Catalog::new(vec![issues.clone(), publish.clone()]).unwrap();
        let matches: Vec<_> = catalog
            .plan(&plan, |need| {
                assert_eq!(need.project.as_str(), "daily-arcade");
                assert_eq!(need.member.as_str(), "producer:main");
                match (
                    need.access.operation.as_str(),
                    need.access.resource.as_str(),
                    need.purpose.as_str(),
                    need.optional,
                ) {
                    ("issues.read", "studio-ideas", "game-design", false) => Some(issues.id()),
                    ("build.publish", "studio-daily", "game-release", true) => Some(publish.id()),
                    _ => panic!("unexpected scope"),
                }
            })
            .collect();
        assert_eq!(matches.len(), 2);
        assert!(
            matches
                .iter()
                .all(|(need, candidate)| candidate.unwrap().effect == *need.effect)
        );
        // A stale ID or wrong effect remains unresolved, even on an exact name.
        assert!(
            catalog
                .plan(&plan, |need| if need.optional {
                    Some(issues.id())
                } else {
                    Some(entry().id())
                })
                .all(|(_, candidate)| candidate.is_none())
        );
        assert!(plan.validate_reads().is_err());
    }

    #[test]
    fn a_candidate_pins_access_as_well_as_software() {
        let offer = entry();
        assert!(offer.matches("excel workbook"));
        assert!(!offer.matches("excel delete"));
        let id = offer.id();
        let catalog = Catalog::new(vec![offer.clone()]).unwrap();
        assert_eq!(catalog.get(&id).unwrap().target(), offer.target());
        for changed in [
            Connector {
                duration_ms: 120_000,
                ..entry()
            },
            Connector {
                effect: DeclaredEffect::Read,
                ..entry()
            },
            Connector {
                description: "Use a different folder".into(),
                ..entry()
            },
            Connector {
                manifest: ContentDigest::of_bytes(b"v2"),
                ..entry()
            },
            Connector {
                operation: Id::new("delete").unwrap(),
                ..entry()
            },
            Connector {
                tool: "excel_other".into(),
                ..entry()
            },
        ] {
            assert_ne!(offer.reason(), changed.reason());
            assert!(Catalog::new(vec![changed]).unwrap().get(&id).is_none());
        }
    }

    #[test]
    fn refuse_ambiguous_or_reserved_routes_before_discovery() {
        assert!(Catalog::new(vec![entry(), entry()]).is_err());
        assert!(
            Catalog::new(vec![
                entry(),
                Connector {
                    tool: "excel_other".into(),
                    manifest: ContentDigest::of_bytes(b"v2"),
                    ..entry()
                }
            ])
            .is_err()
        );
        for tool in [
            FIND,
            REQUEST,
            "propose_connector",
            "suggest_public_server",
            RECOMMEND_REGISTRY_SERVER,
            RECOMMEND_REGISTRY_PACKAGE,
            RECOMMEND_REGISTRY_NPM,
            REQUEST_TOOL_GRANT_TOOL,
            "",
        ] {
            assert!(
                Catalog::new(vec![Connector {
                    tool: tool.to_owned(),
                    ..entry()
                }])
                .is_err()
            );
        }
    }
}
