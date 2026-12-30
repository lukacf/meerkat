//! Host-selected optional reads for a running destination. Reserve the same
//! Core gates on every build. A durable binding can only fill an unused name.
//! Neither replay nor publication grants access to the member.

mod guidance;
mod store;

use store::Event;

use super::{
    PortableTeam,
    destination::{
        DestinationReads, HttpBinding, InstalledReadSource, ReadPermits, SlackSecretSource,
        live_account, live_adapter, validate_retired_source,
    },
    local::Result,
    selection::ContentDigest,
};
use crate::embedded::{
    Id, LiveCatalog, ReadIntent, ReadPlan, ReadResolver, ServiceAccess, SnapshotCatalog,
    SnapshotScope,
};
use crate::provisioning::slack::{SlackRegistration, requires_registration};
use meerkat_core::SessionId;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, RwLock},
};
use toolkit_store::SqliteStore;
use uuid::Uuid;

const INVALID: &str = "The live read does not match this member's available scope and tool.";
const CONFLICT: &str = "A reserved live read name conflicts with an existing tool or server.";
const UNCONFIRMED: &str = "Live read publication unconfirmed. Reopen the reviewed deployment.";

pub(super) fn names(member: &str) -> Vec<String> {
    let digest = ContentDigest::of_bytes(member.as_bytes());
    let prefix = &digest.as_str()[..24];
    (1..=16)
        .map(|i| format!("connect_live_{prefix}_{i:02}"))
        .collect()
}

// Server routes never occupy a tool slot. In particular, the alias must
// not be gated both as a local tool and as a server operation.
pub(super) fn account_names(member: &str) -> impl Iterator<Item = (String, String)> {
    names(member).into_iter().map(|name| {
        let suffix = &name["connect_live_".len()..];
        (
            format!("connect_account_{suffix}"),
            format!("connect_remote_{suffix}"),
        )
    })
}

type Registration = SlackRegistration<SlackSecretSource>;

struct Accounts {
    routes: BTreeMap<Id, Arc<HttpBinding>>,
    slack_reserved: bool,
    slack: Option<Registration>,
}

fn declaration(member: &str, access: &ServiceAccess, purpose: &Id) -> Value {
    json!({
        "member":member, "operation":access.operation, "resource":access.resource,
        "purpose":purpose, "role":"service_connector", "effect":"read", "review":"operator"
    })
}

struct Member {
    catalog: LiveCatalog,
    used: usize,
    bound: BTreeSet<ServiceAccess>,
    missing: BTreeMap<ServiceAccess, Id>,
    retired: BTreeMap<ServiceAccess, Id>,
    optional: Vec<Value>,
}

impl Member {
    fn next(&self, member: &str) -> Result<String> {
        names(member)
            .into_iter()
            .nth(self.used)
            .ok_or_else(|| "No unused live reads remain for this member.".into())
    }
}

struct CheckedScope {
    member: Id,
    tool: String,
    access: ServiceAccess,
    purpose: Id,
    declaration: Option<Value>,
}

struct Binding {
    scope: CheckedScope,
    route: Route,
}

enum Route {
    Local(Arc<SnapshotCatalog>),
    Account(Arc<HttpBinding>, Option<Registration>),
}

struct Registry {
    project: Id,
    write_operations: BTreeSet<Id>,
    permits: ReadPermits,
    installed_source: Option<Arc<dyn InstalledReadSource>>,
    members: BTreeMap<String, Member>,
    events: Vec<Event>,
    active: Vec<(Value, Binding)>,
    accounts: Option<Accounts>,
}

impl Registry {
    fn new(team: &PortableTeam, existing: &DestinationReads, accounts: bool) -> Result<Self> {
        let project = existing.project().clone();
        if team.definition.id.as_str() != project.as_str() {
            return Err(INVALID.into());
        }
        let mut reserved = BTreeSet::new();
        if accounts {
            reserved.insert(guidance::NAME.to_owned());
        }
        let mut members = BTreeMap::new();
        for spec in &team.roster {
            let member = spec.identity.as_str();
            let tools = names(member);
            if tools.iter().any(|name| !reserved.insert(name.clone())) {
                return Err(CONFLICT.into());
            }
            if accounts
                && account_names(member)
                    .any(|(server, tool)| !reserved.insert(server) || !reserved.insert(tool))
            {
                return Err(CONFLICT.into());
            }
            members.insert(
                member.to_owned(),
                Member {
                    catalog: LiveCatalog::new(tools)?,
                    used: 0,
                    bound: BTreeSet::new(),
                    missing: BTreeMap::new(),
                    retired: BTreeMap::new(),
                    optional: Vec::new(),
                },
            );
        }
        for (server, route) in existing.http_reads() {
            if reserved.contains(server.as_str()) || reserved.contains(&route.read.request().tool) {
                return Err(CONFLICT.into());
            }
        }
        for row in team.plan.requirements()? {
            let member = members.get_mut(row.member.as_str()).ok_or(INVALID)?;
            if let Some(tool) = existing.snapshots().tool_name(&row)
                && (reserved.contains(tool.as_str())
                    || existing.public_read(tool.as_str()).is_some_and(|route| {
                        route["server"]
                            .as_str()
                            .is_some_and(|server| reserved.contains(server))
                    }))
            {
                return Err(CONFLICT.into());
            }
            if row.operator_reviewed {
                member
                    .optional
                    .push(declaration(row.member.as_str(), row.access, row.purpose));
            }
            if existing.contains(&row) {
                member.bound.insert(row.access.clone());
            } else if row.operator_reviewed {
                member
                    .missing
                    .insert(row.access.clone(), row.purpose.clone());
            } else {
                return Err(INVALID.into());
            }
        }
        // The importer counts write proposals in the same optional bucket
        // before separating them from the read-only member adapters.
        for row in team.publication_requests() {
            let member = members.get_mut(row.member.as_str()).ok_or(INVALID)?;
            member.optional.push(json!({
                "member":row.member, "operation":"build.publish", "resource":row.resource,
                "purpose":row.purpose, "role":"service_connector", "effect":"write", "review":"operator"
            }));
        }
        let mut write_operations = BTreeSet::new();
        for row in team.write_requests() {
            write_operations.insert(row.operation.clone());
            let member = members.get_mut(row.member.as_str()).ok_or(INVALID)?;
            member.optional.push(json!({
                "member":row.member, "operation":row.operation, "resource":row.resource,
                "purpose":row.purpose, "role":"service_connector", "effect":"write", "review":"operator"
            }));
        }
        Ok(Self {
            project,
            write_operations,
            permits: existing.permits.clone(),
            installed_source: existing.installed_source.clone(),
            members,
            events: Vec::new(),
            active: Vec::new(),
            accounts: accounts.then(|| Accounts {
                routes: BTreeMap::new(),
                slack_reserved: existing
                    .http_reads()
                    .values()
                    .any(|r| requires_registration(r.read.identity().server_url())),
                slack: None,
            }),
        })
    }

    fn check_scope(
        &self,
        member: &str,
        operation: &str,
        resource: &str,
        purpose: &str,
    ) -> Result<CheckedScope> {
        let id = |value: &str| Id::new(value).map_err(|_| INVALID);
        let member = id(member)?;
        let access = ServiceAccess {
            operation: id(operation)?,
            resource: id(resource)?,
        };
        let purpose = id(purpose)?;
        let target = self.members.get(member.as_str()).ok_or(INVALID)?;
        let tool = target.next(member.as_str())?;
        if target.bound.contains(&access)
            || access.operation.as_str() == "build.publish"
            || self.write_operations.contains(&access.operation)
            || target
                .retired
                .get(&access)
                .is_some_and(|old| old != &purpose)
        {
            return Err(INVALID.into());
        }
        let declaration = if let Some(expected) = target.missing.get(&access) {
            if expected != &purpose {
                return Err(INVALID.into());
            }
            None
        } else {
            // Use Forge's own vocabulary, scope and per-member limits.
            let request = declaration(member.as_str(), &access, &purpose);
            let mut optional = target.optional.clone();
            optional.push(request.clone());
            let plan = json!({
                "schema_version":1, "project":self.project, "needs":[], "may_request":optional
            });
            ReadPlan::parse(self.project.as_str(), &serde_json::to_vec(&plan)?)?;
            Some(request)
        };
        Ok(CheckedScope {
            member,
            tool,
            access,
            purpose,
            declaration,
        })
    }

    fn check(&self, row: &Value) -> Result<Binding> {
        let field = |key: &str| row[key].as_str().ok_or(INVALID);
        let mut scope = self.check_scope(
            field("member")?,
            field("operation")?,
            field("resource")?,
            field("purpose")?,
        )?;
        if row["source"].get("account").is_some() {
            let accounts = self.accounts.as_ref().ok_or(INVALID)?;
            let (server, tool) = self.next_account(scope.member.as_str())?;
            if field("tool")? != tool || row["source"]["server"].as_str() != Some(server.as_str()) {
                return Err(INVALID.into());
            }
            let (binding, registration) = live_account(row)?;
            if registration.is_some() && accounts.slack_reserved {
                return Err(CONFLICT.into());
            }
            scope.tool = tool;
            return Ok(Binding {
                scope,
                route: Route::Account(Arc::new(binding), registration),
            });
        }
        if field("tool")? != scope.tool {
            return Err(INVALID.into());
        }
        let adapter = live_adapter(
            &self.project,
            row,
            self.permits.clone(),
            self.installed_source.clone(),
        )?;
        Ok(Binding {
            scope,
            route: Route::Local(adapter),
        })
    }

    // A later stopped-file declaration may now fill the same scope. Check
    // historical names and sources without mounting them or requiring old
    // package approvals, and count only active reads against today's plan.
    fn restore_retired(&mut self, row: &Value) -> Result<()> {
        let field = |key: &str| row[key].as_str().ok_or(INVALID);
        let name = field("member")?;
        let member = self.members.get_mut(name).ok_or(INVALID)?;
        let tool = field("tool")?;
        let access = ServiceAccess {
            operation: Id::new(field("operation")?)?,
            resource: Id::new(field("resource")?)?,
        };
        let purpose = Id::new(field("purpose")?)?;
        if member.next(name)? != tool
            || access.operation.as_str() == "build.publish"
            || self.write_operations.contains(&access.operation)
            || member
                .retired
                .get(&access)
                .is_some_and(|old| old != &purpose)
            || member
                .missing
                .get(&access)
                .is_some_and(|expected| expected != &purpose)
        {
            return Err(INVALID.into());
        }
        let plan = json!({"schema_version":1, "project":self.project, "needs":[],
                          "may_request":[declaration(name, &access, &purpose)]});
        ReadPlan::parse(self.project.as_str(), &serde_json::to_vec(&plan)?)?;
        validate_retired_source(row)?;
        member.catalog.restore_retired(tool)?;
        member.retired.insert(access, purpose);
        member.used += 1;
        Ok(())
    }

    fn next_account(&self, member: &str) -> Result<(String, String)> {
        let used = self.members.get(member).ok_or(INVALID)?.used;
        account_names(member)
            .nth(used)
            .ok_or_else(|| INVALID.into())
    }

    fn publish(&mut self, row: Value, mut binding: Binding) -> Result<()> {
        let scope = &binding.scope;
        let member = self.members.get_mut(scope.member.as_str()).ok_or(INVALID)?;
        match &mut binding.route {
            Route::Local(adapter) => {
                let project = self.project.clone();
                let identity = scope.member.clone();
                let access = scope.access.clone();
                let purpose = scope.purpose.clone();
                let adapter = adapter.clone();
                let resolve = Arc::new(move |session: &SessionId| {
                    adapter.operator_reviewed(ReadIntent {
                        project: &project,
                        member: &identity,
                        session,
                        access: &access,
                        purpose: &purpose,
                    })
                });
                member
                    .catalog
                    .append(&scope.tool, scope.access.clone(), resolve)?;
            }
            Route::Account(route, registration) => {
                let accounts = self.accounts.as_mut().ok_or(INVALID)?;
                let server = route.read.request().server;
                if accounts.routes.contains_key(&server) {
                    return Err(CONFLICT.into());
                }
                if let Some(registration) = registration.take() {
                    accounts.slack_reserved = true;
                    accounts.slack = Some(registration);
                }
                accounts.routes.insert(server, route.clone());
            }
        }
        member.bound.insert(scope.access.clone());
        member.used += 1;
        if let Some(request) = &scope.declaration {
            member.optional.push(request.clone());
        }
        self.active.push((row, binding));
        Ok(())
    }

    fn withdraw(&mut self, index: usize) -> Result<()> {
        let (_, binding) = self.active.get(index).ok_or(INVALID)?;
        let Route::Local(adapter) = &binding.route else {
            return Err(INVALID.into());
        };
        let scope = &binding.scope;
        let member = self.members.get_mut(scope.member.as_str()).ok_or(INVALID)?;
        let snapshot = SnapshotScope {
            project: self.project.clone(),
            member: scope.member.clone(),
            access: scope.access.clone(),
            purpose: scope.purpose.clone(),
            operator_reviewed: true,
        };
        member
            .catalog
            .retire(&scope.tool, &scope.access, || adapter.revoke(&snapshot))?;
        member.bound.remove(&scope.access);
        member
            .retired
            .insert(scope.access.clone(), scope.purpose.clone());
        if let Some(request) = &scope.declaration {
            member.optional.retain(|other| other != request);
        }
        self.active.remove(index);
        Ok(())
    }
}

struct Inner {
    store: SqliteStore,
    generation: Uuid,
    registry: RwLock<Registry>,
}

/// One running generation's shared live read catalogs. Keep the generation
/// claim for their entire lifetime, including all in-flight commits.
#[derive(Clone)]
pub struct LiveReads(Arc<Inner>);

impl LiveReads {
    /// Reconstruct every reviewed adapter under the current destination's
    /// dispatch policy before serving any session. The store holds no grants.
    pub async fn open(
        store: SqliteStore,
        generation: Uuid,
        team: &PortableTeam,
        existing: &DestinationReads,
    ) -> Result<Self> {
        Self::restore(store, generation, team, existing, false).await
    }

    /// Open the account-capable generation. Only select this mode when
    /// the complete reviewed profile includes the reserved MCP gates.
    pub async fn open_with_accounts(
        store: SqliteStore,
        generation: Uuid,
        team: &PortableTeam,
        existing: &DestinationReads,
    ) -> Result<Self> {
        Self::restore(store, generation, team, existing, true).await
    }

    async fn restore(
        store: SqliteStore,
        generation: Uuid,
        team: &PortableTeam,
        existing: &DestinationReads,
        accounts: bool,
    ) -> Result<Self> {
        let mut registry = Registry::new(team, existing, accounts)?;
        let events = store::load(&store, generation).await?;
        // Store validation has already paired each retirement with exactly
        // one earlier binding and proved that no name was used twice.
        let retired = events
            .iter()
            .filter_map(|event| match event {
                Event::Retire { tool, .. } => Some(tool.as_str()),
                Event::Add(_) => None,
            })
            .collect::<BTreeSet<_>>();
        for event in &events {
            let Event::Add(row) = event else { continue };
            if retired.contains(row["tool"].as_str().ok_or(INVALID)?) {
                registry.restore_retired(row)?;
            } else {
                let binding = registry.check(row)?;
                registry.publish(row.clone(), binding)?;
            }
        }
        registry.events = events;
        Ok(Self(Arc::new(Inner {
            store,
            generation,
            registry: RwLock::new(registry),
        })))
    }

    /// Only generations with separately reserved MCP server gates support accounts.
    pub fn supports_accounts(&self) -> bool {
        self.0.registry.read().is_ok_and(|r| r.accounts.is_some())
    }

    /// An immutable route selected by its destination-assigned server name.
    pub fn http_read(&self, server: &Id) -> Option<Arc<HttpBinding>> {
        self.0
            .registry
            .read()
            .ok()?
            .accounts
            .as_ref()?
            .routes
            .get(server)
            .cloned()
    }

    pub(super) fn member_http(&self, member: &str) -> Option<Vec<Arc<HttpBinding>>> {
        let registry = self.0.registry.read().ok()?;
        registry.members.get(member)?;
        Some(
            registry
                .accounts
                .as_ref()?
                .routes
                .values()
                .filter(|route| route.member.as_str() == member)
                .cloned()
                .collect(),
        )
    }

    /// A base route, including a legacy Slack route, owns this slot.
    pub fn slack_available(&self) -> bool {
        self.0.registry.read().is_ok_and(|registry| {
            registry
                .accounts
                .as_ref()
                .is_some_and(|accounts| !accounts.slack_reserved)
        })
    }

    /// A reviewed live Slack app only. A base registration remains with
    /// the original destination owner and prevents a live replacement.
    pub fn slack_registration(&self) -> Option<SlackRegistration<SlackSecretSource>> {
        let registry = self.0.registry.read().ok()?;
        let registration = registry.accounts.as_ref()?.slack.as_ref()?;
        Some(SlackRegistration {
            profile: registration.profile.clone(),
            settings: registration.settings.clone(),
        })
    }

    /// Select a fresh server and published alias for one account-backed
    /// operation. No account is contacted or registered by this preview.
    pub fn preview_account(
        &self,
        member: &str,
        operation: &str,
        resource: &str,
        purpose: &str,
        mut source: Value,
    ) -> Result<Value> {
        let registry = self.0.registry.read().map_err(|_| UNCONFIRMED)?;
        let (server, tool) = registry.next_account(member)?;
        if !source.is_object() || source.get("server").is_some() || source.get("account").is_none()
        {
            return Err(INVALID.into());
        }
        source["server"] = json!(server);
        let row = json!({
            "member":member, "operation":operation, "resource":resource,
            "purpose":purpose, "tool":tool, "source":source
        });
        registry.check(&row)?;
        Ok(row)
    }

    pub(crate) fn catalog(&self, member: &str) -> Option<LiveCatalog> {
        self.0
            .registry
            .read()
            .ok()?
            .members
            .get(member)
            .map(|m| m.catalog.clone())
    }

    /// One revision per durable change, including retirements.
    pub fn revision(&self) -> usize {
        self.0
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .events
            .len()
    }

    /// Active operator inventory in approval order, including reviewed call arguments.
    pub fn rows(&self) -> Vec<Value> {
        self.0
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .iter()
            .map(|(row, _)| row.clone())
            .collect()
    }

    /// Check the scope and return its next available name for host review.
    /// This neither reserves the name nor looks up an installed approval.
    /// Preview and commit recheck the selection against the current registry.
    pub fn next_tool(
        &self,
        member: &str,
        operation: &str,
        resource: &str,
        purpose: &str,
    ) -> Result<String> {
        let registry = self.0.registry.read().map_err(|_| UNCONFIRMED)?;
        Ok(registry
            .check_scope(member, operation, resource, purpose)?
            .tool)
    }

    /// Assign the next name and validate a public or installed read.
    /// The host must present this whole row for explicit operator review.
    pub fn preview(
        &self,
        member: &str,
        operation: &str,
        resource: &str,
        purpose: &str,
        source: Value,
    ) -> Result<Value> {
        let registry = self.0.registry.read().map_err(|_| UNCONFIRMED)?;
        let tool = registry.members.get(member).ok_or(INVALID)?.next(member)?;
        let row = json!({
            "member":member, "operation":operation, "resource":resource,
            "purpose":purpose, "tool":tool, "source":source
        });
        registry.check(&row)?;
        Ok(row)
    }

    /// Commit the exact approved row before publishing it to existing builds.
    /// A crash in between is recovered by replay at open. Never retry an
    /// uncertain write by allocating another name.
    pub async fn commit(&self, row: Value) -> Result<()> {
        let (previous, binding) = {
            let registry = self.0.registry.read().map_err(|_| UNCONFIRMED)?;
            (registry.events.clone(), registry.check(&row)?)
        };
        self.change(previous, Event::Add(row.clone()), move |registry| {
            registry.publish(row, binding)
        })
        .await
    }

    /// Permanently withdraw a public or installed read across all sessions.
    /// An MCP account route cannot be withdrawn through the local catalog.
    /// The old name remains occupied. A subsequent read requires a new
    /// review and a fresh gate. The host handles grant reviews separately.
    pub async fn retire(&self, row: Value) -> Result<()> {
        let (previous, index) = {
            let registry = self.0.registry.read().map_err(|_| UNCONFIRMED)?;
            let index = registry
                .active
                .iter()
                .position(|(active, binding)| {
                    active == &row && matches!(&binding.route, Route::Local(_))
                })
                .ok_or(INVALID)?;
            (registry.events.clone(), index)
        };
        self.change(previous, Event::retirement(&row)?, move |registry| {
            registry.withdraw(index)
        })
        .await
    }

    async fn change(
        &self,
        previous: Vec<Event>,
        event: Event,
        publish: impl FnOnce(&mut Registry) -> Result<()>,
    ) -> Result<()> {
        store::append(&self.0.store, self.0.generation, &previous, event.clone()).await?;
        let mut registry = self.0.registry.write().map_err(|_| UNCONFIRMED)?;
        if registry.events != previous {
            return Err(UNCONFIRMED.into());
        }
        publish(&mut registry).map_err(|_| UNCONFIRMED)?;
        registry.events.push(event);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::service::SessionBuildOptions;

    const MEMBER: &str = "researcher:main";
    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const BASE: &[u8] = include_bytes!("../../examples/portable_team/launch-brief.history.json");

    fn setup() -> Result<(PortableTeam, DestinationReads)> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let existing = DestinationReads::parse(&team, Some(BASE), [], |_, _| true)?;
        Ok((team, existing))
    }

    fn source() -> Value {
        json!({
            "url":"https://docs.example.org/mcp", "raw_operation":"search_docs",
            "public_arguments":{"query":"Meerkat"}, "public_definition_sha256":"a".repeat(64),
            "public_result_kib":16
        })
    }

    #[test]
    fn a_declared_write_cannot_be_added_as_a_read_for_any_member() -> Result<()> {
        let mut data: Value = serde_json::from_slice(include_bytes!(
            "../../tests/fixtures/portable/briefing.json"
        ))?;
        data["schema_version"] = json!(3);
        data["requirements"]["needs"] = json!([]);
        data["requirements"]["may_request"] = json!([{
            "member":"editor:main", "operation":"issues.create", "resource":"tracker",
            "purpose":"record-bug", "role":"service_connector", "effect":"write", "review":"operator"
        }]);
        let team = PortableTeam::parse("launch-desk", &serde_json::to_vec(&data)?)?;
        let existing = DestinationReads::parse(&team, None, [], |_, _| true)?;
        let registry = Registry::new(&team, &existing, false)?;
        for member in ["editor:main", "research:main"] {
            assert!(
                registry
                    .check_scope(member, "issues.create", "other", "other")
                    .is_err()
            );
            assert!(
                registry
                    .check_scope(member, "issues.read", "tracker", "research")
                    .is_ok()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn hosted_routes_share_the_append_order_and_require_the_original_pin_and_server()
    -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let pin = crate::hosted_read::candidates()?
            .into_iter()
            .find(|pin| pin.resolve().is_ok_and(|url| !requires_registration(&url)))
            .ok_or(INVALID)?;
        let account = json!({
            "hosted":pin, "raw_operation":"search_docs",
            "account":"test-reader", "public_arguments":{"query":"Meerkat"}
        });
        let preview = |live: &LiveReads| {
            live.preview_account(MEMBER, "docs.read", "guides", "research", account.clone())
        };
        let legacy = LiveReads::open(store.clone(), generation, &team, &existing).await?;
        assert!(!legacy.supports_accounts() && !legacy.slack_available());
        assert!(preview(&legacy).is_err());
        let live =
            LiveReads::open_with_accounts(store.clone(), generation, &team, &existing).await?;
        let stale = preview(&live)?;
        let mut search = source();
        search["public_arguments"] = json!({"locale":"en"});
        search["public_search"] =
            json!({"parameter":"query","phrases":["Release notes", "Setup guide"]});
        let public = live.preview(
            MEMBER,
            "documents.read",
            "project-documents",
            "decision-context",
            search.clone(),
        )?;
        live.commit(public.clone()).await?;
        assert!(live.commit(stale).await.is_err());
        let route = preview(&live)?;
        let (server, alias) = account_names(MEMBER).nth(1).ok_or(INVALID)?;
        let server = Id::new(server)?;
        assert_eq!(route["source"]["server"], json!(server));
        assert_eq!(route["tool"], alias);
        assert!(live.http_read(&server).is_none());
        for key in ["server", "tool", "library_digest"] {
            let mut bad = route.clone();
            match key {
                "server" => bad["source"]["server"] = json!("different"),
                "tool" => bad["tool"] = json!(names(MEMBER)[1]),
                _ => bad["source"]["hosted"]["library_digest"] = json!("0".repeat(64)),
            }
            assert!(live.commit(bad.clone()).await.is_err());
            let other = Uuid::new_v4();
            let original = Event::Add(public.clone());
            store::append(&store, other, &[], original.clone()).await?;
            store::append(&store, other, &[original], Event::Add(bad)).await?;
            assert!(
                LiveReads::open_with_accounts(store.clone(), other, &team, &existing)
                    .await
                    .is_err()
            );
        }
        live.commit(route.clone()).await?;
        assert!(preview(&live).is_err());
        assert!(live.retire(route.clone()).await.is_err());
        assert_eq!(live.revision(), 2);
        assert_eq!(store::load(&store, generation).await?.len(), 2);
        live.retire(public).await?;
        let next = live.preview(MEMBER, "docs.read", "other", "research", search)?;
        assert_eq!(next["tool"], names(MEMBER)[2]);
        live.commit(next.clone()).await?;
        assert!(
            LiveReads::open(store.clone(), generation, &team, &existing)
                .await
                .is_err()
        );
        let restored =
            LiveReads::open_with_accounts(store.clone(), generation, &team, &existing).await?;
        assert_eq!(restored.revision(), 4);
        assert_eq!(restored.rows(), vec![route.clone(), next]);
        assert!(restored.retire(route.clone()).await.is_err());
        let binding = restored.http_read(&server).ok_or(INVALID)?;
        assert_eq!(binding.member.as_str(), MEMBER);
        assert_eq!(binding.read.identity().server_url(), pin.resolve()?);
        assert_eq!(binding.read.server().tool_names["search_docs"], alias);
        assert_eq!(
            json!(binding.read.public_arguments()),
            account["public_arguments"]
        );
        // A valid event checksum alone cannot retire an account binding.
        let prior = store::load(&store, generation).await?;
        store::append(&store, generation, &prior, Event::retirement(&route)?).await?;
        assert!(
            LiveReads::open_with_accounts(store, generation, &team, &existing)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn slack_registration_is_single_browser_only_and_published_after_commit() -> Result<()> {
        use crate::provisioning::slack::{ENDPOINT, OPERATION};
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let live =
            LiveReads::open_with_accounts(store.clone(), generation, &team, &existing).await?;
        let source = json!({
            "url":ENDPOINT,"account":"T1:U2","raw_operation":OPERATION,
            "public_arguments":{"channel_id":"C1","limit":10},
            "slack":{"app_id":"A1","client_id":"12.34","callback_port":3118,"browser_prompt":true}
        });
        let preview = |source| {
            live.preview_account(
                MEMBER,
                "messages.history",
                "project-channel",
                "research",
                source,
            )
        };
        for key in [
            "server",
            "missing",
            "file",
            "extra",
            "operation",
            "url",
            "arguments",
        ] {
            let mut bad = source.clone();
            match key {
                "server" => bad["server"] = json!("client-choice"),
                "missing" => {
                    bad.as_object_mut().unwrap().remove("slack");
                }
                "file" => {
                    bad["slack"]
                        .as_object_mut()
                        .unwrap()
                        .remove("browser_prompt");
                    bad["slack"]["secret_file"] = json!("/private/input");
                }
                "extra" => bad["public_result_kib"] = json!(16),
                "operation" => bad["raw_operation"] = json!("other"),
                "url" => bad["url"] = json!("https://mcp.slack.com/other"),
                _ => bad["public_arguments"]["limit"] = json!(101),
            }
            assert!(preview(bad).is_err(), "{key}");
        }
        let row = preview(source.clone())?;
        assert!(live.slack_available());
        assert!(live.slack_registration().is_none());
        live.commit(row.clone()).await?;
        let restored = LiveReads::open_with_accounts(store, generation, &team, &existing).await?;
        for current in [live, restored] {
            assert!(!current.slack_available());
            let registration = current.slack_registration().ok_or(INVALID)?;
            assert_eq!(registration.settings, SlackSecretSource::BrowserPrompt);
            assert_eq!(
                json!(registration.profile.setup().server),
                row["source"]["server"]
            );
            assert!(
                current
                    .preview_account(
                        MEMBER,
                        "messages.history",
                        "second-channel",
                        "research",
                        source.clone()
                    )
                    .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn live_dispatch_obeys_the_current_host_refusal_on_commit_and_replay() -> Result<()> {
        use meerkat_core::{ToolCallView, ToolDispatchContext, ToolError};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let root = tempfile::tempdir()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let args = serde_json::value::to_raw_value(&json!({}))?;
        let slots = names(MEMBER);
        for replay in [false, true] {
            // Each open receives a fresh policy and session. The persisted
            // binding cannot substitute for the new host's decision.
            let session = SessionId::new();
            let expected = session.clone();
            let calls = Arc::new(AtomicUsize::new(0));
            let checks = calls.clone();
            let existing =
                DestinationReads::parse(&team, Some(BASE), [], move |scope, context| {
                    assert_eq!(context.origin_session_id(), Some(&expected));
                    assert_eq!(scope.project.as_str(), "launch-brief");
                    assert_eq!(scope.member.as_str(), MEMBER);
                    assert_eq!(scope.access.operation.as_str(), "docs.read");
                    assert_eq!(scope.access.resource.as_str(), "guides");
                    assert_eq!(scope.purpose.as_str(), "research");
                    assert!(scope.operator_reviewed);
                    checks.fetch_add(1, Ordering::SeqCst);
                    false
                })?;
            let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
            let mut build = SessionBuildOptions::default();
            live.catalog(MEMBER)
                .ok_or(INVALID)?
                .install(session.clone(), &mut build)?;
            if !replay {
                let row = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
                live.commit(row).await?;
            }
            let tools = build.host_tools.ok_or(INVALID)?;
            assert_eq!(tools.tools()[0].name.as_str(), slots[0]);
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            let context = ToolDispatchContext::default().with_runtime_identity(session, None);
            let call = ToolCallView {
                id: "test",
                name: &slots[0],
                args: &args,
            };
            assert!(matches!(
                tools.dispatch_with_context(call, &context).await,
                Err(ToolError::AccessDenied { .. })
            ));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        Ok(())
    }

    #[tokio::test]
    async fn live_search_keeps_exact_choices_and_gate_on_commit_and_replay() -> Result<()> {
        use meerkat_core::{ToolCallView, ToolDispatchContext, ToolError};

        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let tool = &names(MEMBER)[0];
        let phrases = json!(["Release notes", "Setup guide"]);
        let mut approved = source();
        approved["public_arguments"] = json!({"locale":"en"});
        approved["public_search"] = json!({"parameter":"query","phrases":phrases});
        for replay in [false, true] {
            let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
            let session = SessionId::new();
            let mut build = SessionBuildOptions::default();
            live.catalog(MEMBER)
                .ok_or(INVALID)?
                .install(session.clone(), &mut build)?;
            assert!(
                build
                    .grant_gated_tools
                    .ok_or(INVALID)?
                    .tools
                    .contains(tool.as_str())
            );
            if !replay {
                let row =
                    live.preview(MEMBER, "docs.read", "guides", "research", approved.clone())?;
                live.commit(row).await?;
            }
            assert_eq!(live.rows()[0]["source"], approved);
            let dispatch = build.host_tools.ok_or(INVALID)?;
            let tools = dispatch.tools();
            assert_eq!(tools[0].name.as_str(), tool);
            assert_eq!(
                tools[0].input_schema,
                json!({
                    "type":"object","properties":{"choice":{"type":"string","enum":phrases}},
                    "required":["choice"],"additionalProperties":false
                })
            );
            let context = ToolDispatchContext::default().with_runtime_identity(session, None);
            for invalid in [
                json!({}),
                json!({"choice":"setup guide"}),
                json!({"query":"Setup guide"}),
                json!({"choice":"Setup guide","locale":"fr"}),
            ] {
                let args = serde_json::value::to_raw_value(&invalid)?;
                let call = ToolCallView {
                    id: "test",
                    name: tool,
                    args: &args,
                };
                assert!(matches!(
                    dispatch.dispatch_with_context(call, &context).await,
                    Err(ToolError::InvalidArguments { .. })
                ));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn commit_reaches_an_existing_catalog_and_recovers_the_same_bindings() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
        let mut build = SessionBuildOptions::default();
        live.catalog(MEMBER)
            .ok_or(INVALID)?
            .install(SessionId::new(), &mut build)?;
        let tools = build.host_tools.ok_or(INVALID)?;
        let gates = build.grant_gated_tools.ok_or(INVALID)?;
        let slots = names(MEMBER);
        assert_eq!(slots.len(), 16);
        assert!(slots.iter().all(|slot| gates.tools.contains(slot)));
        let first = live.preview(
            MEMBER,
            "documents.read",
            "project-documents",
            "decision-context",
            source(),
        )?;
        let stale = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
        assert!(live.rows().is_empty());
        assert!(tools.tools().is_empty());
        live.clone().commit(first.clone()).await?;
        assert_eq!(tools.tools().len(), 1);
        assert_eq!(tools.tools()[0].name.as_str(), slots[0]);
        assert!(live.commit(stale).await.is_err());
        let second = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
        assert_eq!(second["tool"], slots[1]);
        live.commit(second.clone()).await?;
        assert_eq!(tools.tools().len(), 2);
        drop(live);
        let restored = LiveReads::open(store, generation, &team, &existing).await?;
        assert_eq!(restored.rows(), [first, second]);
        let mut rebuilt = SessionBuildOptions::default();
        restored
            .catalog(MEMBER)
            .ok_or(INVALID)?
            .install(SessionId::new(), &mut rebuilt)?;
        let replay = rebuilt.host_tools.ok_or(INVALID)?;
        assert_eq!(replay.tools().len(), 2);
        assert_eq!(replay.tools()[1].name.as_str(), slots[1]);
        assert!(
            restored
                .preview(MEMBER, "docs.read", "guides", "other", source())
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn live_review_rejects_conflicts_and_invalid_scopes_before_writing() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
        for (member, operation, resource, purpose) in [
            ("other:main", "docs.read", "guides", "research"),
            (
                MEMBER,
                "messages.history",
                "launch-channel",
                "weekly-summary",
            ),
            (MEMBER, "documents.read", "project-documents", "alternate"),
            (MEMBER, "docs", "guides", "research"),
            (MEMBER, "docs.read", "private/path", "research"),
            (MEMBER, "docs.read", "guides", "Title"),
            (MEMBER, "build.publish", "guides", "research"),
        ] {
            assert!(
                live.next_tool(member, operation, resource, purpose)
                    .is_err()
            );
            assert!(
                live.preview(member, operation, resource, purpose, source())
                    .is_err()
            );
        }
        let mut changed = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
        changed["tool"] = json!(names(MEMBER)[1]);
        assert!(live.commit(changed).await.is_err());
        assert!(store::load(&store, generation).await?.is_empty());
        let mut base: Value = serde_json::from_slice(BASE)?;
        base["snapshots"][0]["tool"] = json!(names(MEMBER)[15]);
        let bytes = serde_json::to_vec(&base)?;
        let colliding = DestinationReads::parse(&team, Some(&bytes), [], |_, _| true)?;
        assert!(
            LiveReads::open(store, generation, &team, &colliding)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn replay_rechecks_names_and_sources_despite_valid_checksums() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        for bad in ["tool", "source", "member", "collision", "null"] {
            let generation = Uuid::new_v4();
            let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
            let mut row = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
            match bad {
                "tool" => row["tool"] = json!(names(MEMBER)[1]),
                "source" => row["source"]["account"] = json!("unexpected"),
                "collision" => {
                    row["source"]["public_search"] =
                        json!({"parameter":"query","phrases":["Override"]})
                }
                "null" => row["source"]["public_search"] = Value::Null,
                _ => row["member"] = json!("unknown:main"),
            }
            store::append(&store, generation, &[], Event::Add(row)).await?;
            assert!(
                LiveReads::open(store.clone(), generation, &team, &existing)
                    .await
                    .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_losing_append_cannot_publish_and_replay_recovers_only_the_winner() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
        let mut build = SessionBuildOptions::default();
        live.catalog(MEMBER)
            .ok_or(INVALID)?
            .install(SessionId::new(), &mut build)?;
        let tools = build.host_tools.ok_or(INVALID)?;
        let winner = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
        let other = live.preview(MEMBER, "docs.read", "notes", "research", source())?;
        // Simulate an interrupted commit after SQLite accepted the row.
        store::append(&store, generation, &[], Event::Add(winner.clone())).await?;
        assert!(live.commit(other).await.is_err());
        assert!(live.rows().is_empty());
        assert!(tools.tools().is_empty());
        drop(live);
        let recovered = LiveReads::open(store, generation, &team, &existing).await?;
        assert_eq!(recovered.rows(), [winner]);
        Ok(())
    }

    #[tokio::test]
    async fn filling_a_declared_scope_does_not_consume_a_second_request() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut document: Value = serde_json::from_slice(TEAM)?;
        let requests = document["requirements"]["may_request"]
            .as_array_mut()
            .ok_or(INVALID)?;
        for index in 1..128 {
            let mut request = requests[0].clone();
            request["resource"] = json!(format!("project-{index}"));
            requests.push(request);
        }
        let team = PortableTeam::parse("launch-brief", &serde_json::to_vec(&document)?)?;
        let existing = DestinationReads::parse(&team, Some(BASE), [], |_, _| true)?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let live = LiveReads::open(store, Uuid::new_v4(), &team, &existing).await?;
        assert!(
            live.next_tool(MEMBER, "docs.read", "guides", "research")
                .is_err()
        );
        assert!(
            live.preview(MEMBER, "docs.read", "guides", "research", source())
                .is_err()
        );
        let existing = live.preview(
            MEMBER,
            "documents.read",
            "project-documents",
            "decision-context",
            source(),
        )?;
        live.commit(existing).await?;
        Ok(())
    }

    #[tokio::test]
    async fn retire_and_review_a_fresh_read_on_the_same_build() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
        let mut build = SessionBuildOptions::default();
        live.catalog(MEMBER)
            .ok_or(INVALID)?
            .install(SessionId::new(), &mut build)?;
        let tools = build.host_tools.ok_or(INVALID)?;
        let slots = names(MEMBER);
        let first = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
        live.commit(first.clone()).await?;
        let other = live.preview(MEMBER, "docs.read", "notes", "research", source())?;
        live.commit(other.clone()).await?;
        let mut changed = first.clone();
        changed["source"]["public_arguments"]["query"] = json!("other");
        assert!(live.retire(changed.clone()).await.is_err());
        assert_eq!(live.revision(), 2);
        assert_eq!(tools.tools().len(), 2);
        live.retire(first.clone()).await?;
        assert_eq!(live.revision(), 3);
        assert_eq!(live.rows(), std::slice::from_ref(&other));
        assert_eq!(tools.tools().len(), 1);
        assert_eq!(tools.tools()[0].name.as_str(), slots[1]);
        assert_eq!(tools.execution_binding_epoch(&slots[0]), 0);
        assert!(live.retire(first.clone()).await.is_err());
        assert!(live.commit(first.clone()).await.is_err());
        assert!(live.commit(changed.clone()).await.is_err());
        assert!(
            live.next_tool(MEMBER, "docs.read", "guides", "other")
                .is_err()
        );

        let second = live.preview(
            MEMBER,
            "docs.read",
            "guides",
            "research",
            changed["source"].clone(),
        )?;
        assert_eq!(second["tool"], slots[2]);
        live.commit(second.clone()).await?;
        assert!(live.retire(first).await.is_err());
        assert_eq!(tools.tools().len(), 2);
        assert_eq!(tools.tools()[1].name.as_str(), slots[2]);
        assert_eq!(live.revision(), 4);
        drop(live);

        let restored = LiveReads::open(store, generation, &team, &existing).await?;
        assert_eq!(restored.revision(), 4);
        assert_eq!(restored.rows(), [other, second]);
        let mut rebuilt = SessionBuildOptions::default();
        restored
            .catalog(MEMBER)
            .ok_or(INVALID)?
            .install(SessionId::new(), &mut rebuilt)?;
        let tools = rebuilt.host_tools.ok_or(INVALID)?;
        assert_eq!(tools.tools().len(), 2);
        assert_eq!(tools.tools()[0].name.as_str(), slots[1]);
        assert_eq!(tools.tools()[1].name.as_str(), slots[2]);
        assert_eq!(
            restored.next_tool(MEMBER, "docs.read", "more", "research")?,
            slots[3]
        );
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_retirement_recovers_without_publishing_the_old_source() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
        let first = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
        live.commit(first.clone()).await?;
        let prior = store::load(&store, generation).await?;
        store::append(&store, generation, &prior, Event::retirement(&first)?).await?;
        assert!(live.retire(first.clone()).await.is_err());
        drop(live);
        let live = LiveReads::open(store, generation, &team, &existing).await?;
        assert_eq!(live.revision(), 2);
        assert!(live.rows().is_empty());
        assert_eq!(
            live.next_tool(MEMBER, "docs.read", "guides", "research")?,
            names(MEMBER)[1]
        );
        assert!(live.commit(first).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn full_catalog_never_recycles_a_tool_name() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (team, existing) = setup()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let live = LiveReads::open(store, Uuid::new_v4(), &team, &existing).await?;
        for (i, tool) in names(MEMBER).iter().enumerate() {
            assert_eq!(
                &live.next_tool(MEMBER, "docs.read", &format!("guide-{i}"), "research")?,
                tool
            );
            let row = live.preview(
                MEMBER,
                "docs.read",
                &format!("guide-{i}"),
                "research",
                source(),
            )?;
            assert_eq!(row["tool"].as_str(), Some(tool.as_str()));
            live.commit(row).await?;
        }
        assert!(
            live.next_tool(MEMBER, "docs.read", "extra", "research")
                .is_err()
        );
        assert!(
            live.preview(MEMBER, "docs.read", "extra", "research", source())
                .is_err()
        );
        Ok(())
    }
}
