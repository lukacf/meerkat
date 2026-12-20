//! Host-selected optional reads for a running destination. Reserve the same
//! Core gates on every build. A durable binding can only fill an unused name.
//! Neither replay nor publication grants access to the member.

mod store;

use super::{
    PortableTeam,
    destination::{DestinationReads, InstalledReadSource, ReadPermits, live_adapter},
    local::Result,
    selection::ContentDigest,
};
use crate::embedded::{
    Id, LiveCatalog, PreparedRead, ReadIntent, ReadPlan, ReadResolver, ServiceAccess,
};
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

type Resolve = dyn Fn(&SessionId) -> Option<Arc<dyn PreparedRead>> + Send + Sync;

struct CheckedScope {
    member: Id,
    tool: String,
    access: ServiceAccess,
    purpose: Id,
    declaration: Option<Value>,
}

struct Binding {
    scope: CheckedScope,
    resolve: Arc<Resolve>,
}

struct Registry {
    project: Id,
    permits: ReadPermits,
    installed_source: Option<Arc<dyn InstalledReadSource>>,
    members: BTreeMap<String, Member>,
    rows: Vec<Value>,
}

impl Registry {
    fn new(team: &PortableTeam, existing: &DestinationReads) -> Result<Self> {
        let project = existing.project().clone();
        if team.definition.id.as_str() != project.as_str() {
            return Err(INVALID.into());
        }
        let mut reserved = BTreeSet::new();
        let mut members = BTreeMap::new();
        for spec in &team.roster {
            let member = spec.identity.as_str();
            let tools = names(member);
            if tools.iter().any(|name| !reserved.insert(name.clone())) {
                return Err(CONFLICT.into());
            }
            members.insert(
                member.to_owned(),
                Member {
                    catalog: LiveCatalog::new(tools)?,
                    used: 0,
                    bound: BTreeSet::new(),
                    missing: BTreeMap::new(),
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
        Ok(Self {
            project,
            permits: existing.permits.clone(),
            installed_source: existing.installed_source.clone(),
            members,
            rows: Vec::new(),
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
        if target.bound.contains(&access) || access.operation.as_str() == "build.publish" {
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
        let scope = self.check_scope(
            field("member")?,
            field("operation")?,
            field("resource")?,
            field("purpose")?,
        )?;
        if field("tool")? != scope.tool {
            return Err(INVALID.into());
        }
        let adapter = live_adapter(
            &self.project,
            row,
            self.permits.clone(),
            self.installed_source.clone(),
        )?;
        let project = self.project.clone();
        let identity = scope.member.clone();
        let access = scope.access.clone();
        let purpose = scope.purpose.clone();
        let resolve = Arc::new(move |session: &SessionId| {
            adapter.operator_reviewed(ReadIntent {
                project: &project,
                member: &identity,
                session,
                access: &access,
                purpose: &purpose,
            })
        });
        Ok(Binding { scope, resolve })
    }

    fn publish(&mut self, row: Value, binding: Binding) -> Result<()> {
        let Binding { scope, resolve } = binding;
        let member = self.members.get_mut(scope.member.as_str()).ok_or(INVALID)?;
        member
            .catalog
            .append(&scope.tool, scope.access.clone(), resolve)?;
        member.bound.insert(scope.access);
        member.used += 1;
        if let Some(request) = scope.declaration {
            member.optional.push(request);
        }
        self.rows.push(row);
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
        let mut registry = Registry::new(team, existing)?;
        for row in store::load(&store, generation).await? {
            let binding = registry.check(&row)?;
            registry.publish(row, binding)?;
        }
        Ok(Self(Arc::new(Inner {
            store,
            generation,
            registry: RwLock::new(registry),
        })))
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

    /// Ordered operator inventory. These rows contain reviewed call arguments.
    pub fn rows(&self) -> Vec<Value> {
        self.0
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .rows
            .clone()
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

    /// Assign the next name and validate a fixed public or installed read.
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
            (registry.rows.clone(), registry.check(&row)?)
        };
        store::append(&self.0.store, self.0.generation, &previous, row.clone()).await?;
        let mut registry = self.0.registry.write().map_err(|_| UNCONFIRMED)?;
        if registry.rows != previous {
            return Err(UNCONFIRMED.into());
        }
        registry
            .publish(row, binding)
            .map_err(|_| UNCONFIRMED.into())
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
        for bad in ["tool", "source", "member"] {
            let generation = Uuid::new_v4();
            let live = LiveReads::open(store.clone(), generation, &team, &existing).await?;
            let mut row = live.preview(MEMBER, "docs.read", "guides", "research", source())?;
            match bad {
                "tool" => row["tool"] = json!(names(MEMBER)[1]),
                "source" => row["source"]["account"] = json!("unexpected"),
                _ => row["member"] = json!("unknown:main"),
            }
            store::append(&store, generation, &[], row).await?;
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
        store::append(&store, generation, &[], winner.clone()).await?;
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
