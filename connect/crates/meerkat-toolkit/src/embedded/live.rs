//! Append reviewed reads to the existing dispatcher of one member.
//! Core remains the authority for opening each reserved grant gate.

use super::*;
use std::sync::{Mutex, Weak};

type Resolve = dyn Fn(&SessionId) -> Option<Arc<dyn PreparedRead>> + Send + Sync;

struct Binding {
    access: ServiceAccess,
    resolve: Arc<Resolve>,
}

impl Binding {
    fn entry(&self, name: &str, session: &SessionId) -> Result<Entry, RegistrationError> {
        let owner = (self.resolve)(session).ok_or(RegistrationError::UnavailableRead)?;
        let entry = Entry::new(owner)?;
        if entry.definition.name.as_str() != name {
            return Err(RegistrationError::ReviewedNameMismatch);
        }
        Ok(entry)
    }
}

#[derive(Default)]
struct Registry {
    bindings: BTreeMap<String, Binding>,
    sessions: Vec<Weak<Reads>>,
}

/// One member's predeclared optional tool names. Share the catalog across
/// builds of that member only. The host retains the durable, immutable
/// binding of each name to one reviewed scope and replays it on restart.
/// An append makes the read available to Core. It issues no grant.
#[derive(Clone)]
pub struct LiveCatalog {
    names: Arc<BTreeMap<String, Arc<ToolDef>>>,
    registry: Arc<Mutex<Registry>>,
}

impl LiveCatalog {
    /// Reserve a nonempty set of distinct names before the first build.
    pub fn new(names: Vec<String>) -> Result<Self, RegistrationError> {
        let mut reserved = BTreeMap::new();
        for name in names {
            if !valid_tool_name(&name) || reserved.contains_key(&name) {
                return Err(RegistrationError::InvalidCatalog);
            }
            let pending = ToolDef::new(
                name.as_str(),
                "Awaiting read setup",
                json!({"type":"object","additionalProperties":false}),
            );
            reserved.insert(name, Arc::new(pending));
        }
        if reserved.is_empty() {
            return Err(RegistrationError::InvalidCatalog);
        }
        Ok(Self {
            names: Arc::new(reserved),
            registry: Arc::default(),
        })
    }

    /// Install through the ordinary collision checks and native grant gate.
    /// Rebuilt sessions resolve fresh adapters even after all names are bound.
    pub fn install(
        &self,
        session: SessionId,
        build: &mut SessionBuildOptions,
    ) -> Result<(), RegistrationError> {
        if build
            .resume_session
            .as_ref()
            .is_some_and(|carrier| carrier.id() != &session)
        {
            return Err(RegistrationError::InvalidScope);
        }
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| RegistrationError::UnavailableRead)?;
        let mut entries = BTreeMap::new();
        let mut gated = GrantGatedTools::default();
        for (name, pending) in self.names.iter() {
            let entry = match registry.bindings.get(name) {
                Some(binding) => OnceLock::from(binding.entry(name, &session)?),
                None => OnceLock::new(),
            };
            entries.insert(
                name.clone(),
                Slot::Reserved {
                    pending: pending.clone(),
                    entry,
                },
            );
            gated.tools.insert(name.as_str());
        }
        let reads = Arc::new(Reads { session, entries });
        let attached = Arc::downgrade(&reads);
        EmbeddedConnect { reads, gated }.install(build)?;
        registry
            .sessions
            .retain(|session| session.strong_count() != 0);
        registry.sessions.push(attached);
        Ok(())
    }

    /// Bind one unused name and scope. Resolve each attached session before
    /// publishing any entry. With no live session, resolution happens at build.
    /// The local, synchronous resolver must not reenter this catalog.
    pub fn append(
        &self,
        name: &str,
        access: ServiceAccess,
        resolve: Arc<Resolve>,
    ) -> Result<(), RegistrationError> {
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| RegistrationError::UnavailableRead)?;
        if !self.names.contains_key(name)
            || registry.bindings.contains_key(name)
            || registry
                .bindings
                .values()
                .any(|binding| binding.access == access)
        {
            return Err(RegistrationError::InvalidCatalog);
        }
        let binding = Binding { access, resolve };
        let sessions: Vec<_> = registry.sessions.iter().filter_map(Weak::upgrade).collect();
        let mut ready = Vec::with_capacity(sessions.len());
        for reads in &sessions {
            let Some(Slot::Reserved { entry, .. }) = reads.entries.get(name) else {
                return Err(RegistrationError::InvalidCatalog);
            };
            ready.push((entry, binding.entry(name, &reads.session)?));
        }
        // Install and append serialize on the registry. Dispatch never takes
        // this lock or sees a resolver, and a withdrawn name stays occupied.
        registry.bindings.insert(name.to_owned(), binding);
        for (slot, entry) in ready {
            slot.set(entry)
                .map_err(|_| RegistrationError::InvalidCatalog)?;
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::{
        num::NonZeroU64,
        sync::atomic::{AtomicBool, Ordering},
    };

    fn scope(resource: &str) -> SnapshotScope {
        SnapshotScope {
            project: Id::new("project").unwrap(),
            member: Id::new("reader:main").unwrap(),
            access: ServiceAccess {
                operation: Id::new("history").unwrap(),
                resource: Id::new(resource).unwrap(),
            },
            purpose: Id::new("summary").unwrap(),
            operator_reviewed: true,
        }
    }

    fn source(name: &str, permit: Arc<AtomicBool>) -> (Arc<SnapshotCatalog>, Arc<Resolve>) {
        let mut snapshots = SnapshotCatalog::default();
        let row = scope("launch");
        snapshots
            .insert(
                row.clone(),
                name,
                "Launch history",
                NonZeroU64::new(7).unwrap(),
                json!({"count": 42}),
                move |_| permit.load(Ordering::SeqCst),
            )
            .unwrap();
        let snapshots = Arc::new(snapshots);
        let owner = snapshots.clone();
        let resolve = Arc::new(move |session: &SessionId| {
            owner.operator_reviewed(ReadIntent {
                project: &row.project,
                member: &row.member,
                session,
                access: &row.access,
                purpose: &row.purpose,
            })
        });
        (snapshots, resolve)
    }

    fn install(catalog: &LiveCatalog, session: &SessionId) -> Arc<dyn AgentToolDispatcher> {
        let mut build = SessionBuildOptions::default();
        catalog.install(session.clone(), &mut build).unwrap();
        assert!(build.grant_gated_tools.unwrap().tools.contains("history"));
        build.host_tools.unwrap()
    }

    #[test]
    fn all_reserved_names_require_a_member_gate_and_own_the_name_before_binding() {
        for names in [
            vec![],
            vec!["history".into(), "history".into()],
            vec!["".into()],
            vec![REQUEST_TOOL_GRANT_TOOL.into()],
        ] {
            assert!(LiveCatalog::new(names).is_err());
        }
        let catalog = LiveCatalog::new(vec!["history".into(), "news".into()]).unwrap();
        let session = SessionId::new();
        let mut build = SessionBuildOptions {
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: "project".into(),
                role: "reader".into(),
                member: "main".into(),
            }),
            grant_gated_tools: Some(GrantGatedTools::default().with_tool("history")),
            ..Default::default()
        };
        assert!(matches!(
            catalog.install(session.clone(), &mut build),
            Err(RegistrationError::MissingMemberGate)
        ));
        assert!(build.host_tools.is_none());
        build.grant_gated_tools_where_mounted = Some(GrantGatedTools::default().with_tool("news"));
        let mut server =
            meerkat_core::McpServerConfig::stdio("example", "example", vec![], Default::default());
        server.tool_names.insert("operation".into(), "news".into());
        build.mcp_servers.push(server);
        assert!(matches!(
            catalog.install(session.clone(), &mut build),
            Err(RegistrationError::InvalidCatalog)
        ));
        build.mcp_servers.clear();
        catalog.install(session.clone(), &mut build).unwrap();
        let original = build.host_tools.clone().unwrap();
        assert!(matches!(
            catalog.install(session, &mut build),
            Err(RegistrationError::InvalidCatalog)
        ));
        assert!(Arc::ptr_eq(&original, build.host_tools.as_ref().unwrap()));
        assert!(original.tools().is_empty());
    }

    #[tokio::test]
    async fn existing_and_new_sessions_share_a_binding_but_never_the_callers_context() {
        let catalog = LiveCatalog::new(vec!["history".into()]).unwrap();
        let first = SessionId::new();
        let second = SessionId::new();
        let live = install(&catalog, &first);
        let before = live.tool_catalog();
        assert_eq!(before.len(), 1);
        assert!(!before[0].currently_callable());
        assert!(live.tools().is_empty());
        assert!(live.pending_catalog_sources().is_empty());
        let first_context = ToolDispatchContext::default().with_runtime_identity(first, None);
        let args = serde_json::value::to_raw_value(&json!({})).unwrap();
        let call = ToolCallView {
            id: "test",
            name: "history",
            args: &args,
        };
        assert!(
            live.dispatch_with_context(call, &first_context)
                .await
                .is_err()
        );
        let permit = Arc::new(AtomicBool::new(true));
        let (owner, resolve) = source("history", permit.clone());
        catalog
            .clone()
            .append("history", scope("launch").access, resolve)
            .unwrap();
        let rebuilt = install(&catalog, &second);
        let second_context = ToolDispatchContext::default().with_runtime_identity(second, None);
        assert!(!before[0].currently_callable());
        for (tools, context, unrelated) in [
            (&live, &first_context, &second_context),
            (&rebuilt, &second_context, &first_context),
        ] {
            assert!(tools.tool_catalog_capabilities().exact_catalog);
            assert!(tools.pending_catalog_sources().is_empty());
            assert!(tools.tool_catalog()[0].currently_callable());
            assert_eq!(tools.tools()[0].name, "history");
            assert_eq!(tools.execution_binding_epoch("history"), 7);
            assert_eq!(
                tools.review_entry_support("history"),
                ReviewEntrySupport::ConsumesAtEntry
            );
            assert_eq!(
                tools.tool_mutation_class("history"),
                ToolMutationClass::ReadOnly
            );
            assert!(tools.dispatch(call).await.is_err());
            assert!(tools.dispatch_with_context(call, unrelated).await.is_err());
            let output = tools.dispatch_with_context(call, context).await.unwrap();
            assert_eq!(output.result.text_content(), r#"{"count":42}"#);
        }
        permit.store(false, Ordering::SeqCst);
        assert!(
            live.dispatch_with_context(call, &first_context)
                .await
                .is_err()
        );
        permit.store(true, Ordering::SeqCst);
        assert!(owner.revoke(&scope("launch")));
        assert!(live.tools().is_empty());
        assert!(!rebuilt.tool_catalog()[0].currently_callable());
        assert_eq!(live.execution_binding_epoch("history"), 0);
        assert!(
            live.dispatch_with_context(call, &first_context)
                .await
                .is_err()
        );
        assert!(
            catalog
                .append("history", scope("other").access, Arc::new(|_| None))
                .is_err()
        );
    }

    #[test]
    fn reject_name_or_scope_reuse_and_resolve_all_sessions_before_publishing() {
        let catalog = LiveCatalog::new(vec!["history".into(), "news".into()]).unwrap();
        let first = install(&catalog, &SessionId::new());
        let other_id = SessionId::new();
        let second = install(&catalog, &other_id);
        let (_, resolve) = source("history", Arc::new(true.into()));
        let (_, wrong) = source("news", Arc::new(true.into()));
        let one_bad_session: Arc<Resolve> = {
            let valid = resolve.clone();
            Arc::new(move |session| {
                if session == &other_id {
                    wrong(session)
                } else {
                    valid(session)
                }
            })
        };
        assert!(matches!(
            catalog.append("history", scope("launch").access, one_bad_session),
            Err(RegistrationError::ReviewedNameMismatch)
        ));
        assert!(first.tools().is_empty() && second.tools().is_empty());
        assert!(
            catalog
                .append("other", scope("launch").access, resolve.clone())
                .is_err()
        );
        catalog
            .append("history", scope("launch").access, resolve.clone())
            .unwrap();
        assert_eq!(first.tools().len(), 1);
        assert_eq!(second.tools().len(), 1);
        assert!(first.pending_catalog_sources().is_empty());
        assert!(matches!(
            catalog.append("news", scope("launch").access, resolve),
            Err(RegistrationError::InvalidCatalog)
        ));
    }

    #[test]
    fn a_dormant_member_checks_the_exact_name_at_its_first_build() {
        let catalog = LiveCatalog::new(vec!["history".into()]).unwrap();
        let (_, wrong) = source("other", Arc::new(true.into()));
        catalog
            .append("history", scope("launch").access, wrong)
            .unwrap();
        let mut build = SessionBuildOptions::default();
        assert!(matches!(
            catalog.install(SessionId::new(), &mut build),
            Err(RegistrationError::ReviewedNameMismatch)
        ));
        assert!(build.host_tools.is_none() && build.grant_gated_tools.is_none());
    }
}
