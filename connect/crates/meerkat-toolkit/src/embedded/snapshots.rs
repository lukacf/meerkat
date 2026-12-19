//! Read host-selected records without a provider process or a custom dispatcher.
//! The host supplies already excerpted, model-safe JSON. Never bind a whole
//! account export to a scope that should only expose a single record.

use super::{
    Id, Object, PreparedRead, ReadIntent, ReadRequirement, ReadResolver, RegistrationError,
    ServiceAccess, valid_tool_name,
};
use async_trait::async_trait;
use meerkat_core::{SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    future::Future,
    num::NonZeroU64,
    pin::Pin,
    sync::{Arc, Mutex},
};

/// A destination policy selection. Define it independently of the imported
/// team. A reviewed operation cannot be promoted to a startup prerequisite.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SnapshotScope {
    pub project: Id,
    pub member: Id,
    pub access: ServiceAccess,
    pub purpose: Id,
    pub operator_reviewed: bool,
}

impl SnapshotScope {
    fn key(row: &ReadRequirement<'_>) -> Self {
        Self {
            project: row.project.clone(),
            member: row.member.clone(),
            access: row.access.clone(),
            purpose: row.purpose.clone(),
            operator_reviewed: row.operator_reviewed,
        }
    }
}

type LoadFuture = Pin<Box<dyn Future<Output = Option<Value>> + Send>>;

enum Source {
    Fixed(Value),
    Live(Box<dyn Fn() -> LoadFuture + Send + Sync>),
    Choices {
        choices: Vec<String>,
        load: Box<dyn Fn(String) -> LoadFuture + Send + Sync>,
    },
}

#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Arguments {
    Empty {},
    Selected { choice: String },
}

struct Record {
    definition: ToolDef,
    revision: NonZeroU64,
    source: Mutex<Option<Arc<Source>>>,
    permits: Box<dyn Fn(&ToolDispatchContext) -> bool + Send + Sync>,
}

impl Record {
    fn live(&self) -> bool {
        self.source.lock().is_ok_and(|source| source.is_some())
    }
}

/// A read resolver for fixed snapshots and host-selected live sources.
/// The same record can serve multiple sessions. Core owns each session's grants.
#[derive(Default)]
pub struct SnapshotCatalog {
    records: BTreeMap<SnapshotScope, Arc<Record>>,
}

impl SnapshotCatalog {
    /// Register one already scoped record. Use a new catalog and a fresh
    /// revision for replacement, including after restart. The local caller
    /// check must be fast, side-effect free and valid for this revision.
    /// Withdraw the record when the host can no longer supply it.
    pub fn insert(
        &mut self,
        scope: SnapshotScope,
        name: &str,
        description: &str,
        revision: NonZeroU64,
        data: Value,
        permits: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<(), RegistrationError> {
        self.register(
            scope,
            name,
            description,
            revision,
            Source::Fixed(data),
            permits,
        )
    }

    /// Fetch a fresh, scoped snapshot on each permitted read. The revision
    /// identifies the source, account and scope, even as the contents change.
    /// To replace that binding, revoke it and use a new catalog and revision.
    /// The host must keep the loader bound to that source and return only
    /// model-safe JSON. Returning `None` denies this read. Nothing is cached.
    /// The local caller check runs both before and after loading.
    pub fn insert_live<Fut>(
        &mut self,
        scope: SnapshotScope,
        name: &str,
        description: &str,
        revision: NonZeroU64,
        load: impl Fn() -> Fut + Send + Sync + 'static,
        permits: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<(), RegistrationError>
    where
        Fut: Future<Output = Option<Value>> + Send + 'static,
    {
        self.register(
            scope,
            name,
            description,
            revision,
            Source::Live(Box::new(move || Box::pin(load()))),
            permits,
        )
    }

    /// Like [`Self::insert_live`], with one required selection from one to
    /// eight distinct, nonblank, operator-approved strings. The choices are
    /// visible to the model and part of the revision. Match them exactly
    /// and pass the host's value to the loader, never a free-form argument.
    pub fn insert_live_choices<Fut>(
        &mut self,
        scope: SnapshotScope,
        name: &str,
        description: &str,
        revision: NonZeroU64,
        (choices, load): (Vec<String>, impl Fn(String) -> Fut + Send + Sync + 'static),
        permits: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<(), RegistrationError>
    where
        Fut: Future<Output = Option<Value>> + Send + 'static,
    {
        if !(1..=8).contains(&choices.len())
            || choices
                .iter()
                .enumerate()
                .any(|(i, choice)| choice.trim().is_empty() || choices[..i].contains(choice))
        {
            return Err(RegistrationError::InvalidCatalog);
        }
        self.register(
            scope,
            name,
            description,
            revision,
            Source::Choices {
                choices,
                load: Box::new(move |choice| Box::pin(load(choice))),
            },
            permits,
        )
    }

    fn register(
        &mut self,
        scope: SnapshotScope,
        name: &str,
        description: &str,
        revision: NonZeroU64,
        source: Source,
        permits: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<(), RegistrationError> {
        if !valid_tool_name(name) {
            return Err(RegistrationError::InvalidCatalog);
        }
        let Entry::Vacant(slot) = self.records.entry(scope) else {
            return Err(RegistrationError::InvalidCatalog);
        };
        let schema = match &source {
            Source::Choices { choices, .. } => json!({
                "type": "object",
                "properties": {"choice": {"type": "string", "enum": choices}},
                "required": ["choice"],
                "additionalProperties": false
            }),
            Source::Fixed(_) | Source::Live(_) => {
                json!({"type":"object","properties":{},"additionalProperties":false})
            }
        };
        slot.insert(Arc::new(Record {
            definition: ToolDef::new(name, description, schema),
            revision,
            source: Mutex::new(Some(Arc::new(source))),
            permits: Box::new(permits),
        }));
        Ok(())
    }

    /// Inventory only. Does not test caller access, submit a proposal or
    /// guarantee the tool name will be available in the final catalog.
    pub fn contains(&self, row: &ReadRequirement<'_>) -> bool {
        self.tool_name(row).is_some()
    }

    /// The local tool name for a live record in a destination review.
    /// The name alone says nothing about a session's ability to call it.
    pub fn tool_name(&self, row: &ReadRequirement<'_>) -> Option<&meerkat_core::types::ToolName> {
        let record = self.records.get(&SnapshotScope::key(row))?;
        record.live().then_some(&record.definition.name)
    }

    /// Permanently withdraw the record across all builds using this catalog.
    /// A live read still loading discards its result. Already acquired
    /// snapshots and transcript entries remain available to their recipients.
    pub fn revoke(&self, scope: &SnapshotScope) -> bool {
        self.records
            .get(scope)
            .and_then(|record| record.source.lock().ok()?.take())
            .is_some()
    }

    fn resolve(
        &self,
        intent: ReadIntent<'_>,
        operator_reviewed: bool,
    ) -> Option<Arc<dyn PreparedRead>> {
        let key = SnapshotScope::key(&ReadRequirement {
            project: intent.project,
            member: intent.member,
            access: intent.access,
            purpose: intent.purpose,
            operator_reviewed,
        });
        let record = self.records.get(&key)?;
        record.live().then(|| {
            Arc::new(SessionRead {
                session: intent.session.clone(),
                record: record.clone(),
            }) as Arc<dyn PreparedRead>
        })
    }
}

impl ReadResolver for SnapshotCatalog {
    fn reviewed_tool_name(
        &self,
        row: ReadRequirement<'_>,
    ) -> Option<meerkat_core::types::ToolName> {
        if !row.operator_reviewed {
            return None;
        }
        self.tool_name(&row).cloned()
    }

    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        self.resolve(intent, false)
    }

    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        self.resolve(intent, true)
    }
}

struct SessionRead {
    session: SessionId,
    record: Arc<Record>,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PreparedRead for SessionRead {
    fn definition(&self) -> ToolDef {
        self.record.definition.clone()
    }

    fn current_revision(&self) -> Option<u64> {
        self.record.live().then_some(self.record.revision.get())
    }

    fn permits(&self, context: &ToolDispatchContext) -> bool {
        context.origin_session_id() == Some(&self.session)
            && (self.record.permits)(context)
            && self.record.live()
    }

    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        let denied = || ToolError::access_denied(call.name);
        if call.name != self.record.definition.name.as_str()
            || revision != self.record.revision.get()
            || !self.permits(context)
        {
            return Err(denied());
        }
        // Decode the raw object directly so duplicate fields cannot collapse.
        let args = call.parse_args::<Object<Arguments>>();
        // Pin this exact source, releasing the lock before calling host code.
        let source = self
            .record
            .source
            .lock()
            .map_err(|_| denied())?
            .clone()
            .ok_or_else(denied)?;
        let pending = match (source.as_ref(), args) {
            (Source::Fixed(data), Ok(Object(Arguments::Empty {}))) => return Ok(data.clone()),
            (Source::Live(load), Ok(Object(Arguments::Empty {}))) => load(),
            (Source::Choices { choices, load }, args) => {
                let invalid =
                    || ToolError::invalid_arguments(call.name, "expected an approved choice");
                let Ok(Object(Arguments::Selected { choice })) = args else {
                    return Err(invalid());
                };
                let approved = choices
                    .iter()
                    .find(|item| **item == choice)
                    .ok_or_else(invalid)?;
                load(approved.clone())
            }
            _ => {
                return Err(ToolError::invalid_arguments(
                    call.name,
                    "expected an empty object",
                ));
            }
        };
        let data = pending.await.ok_or_else(denied)?;
        // The record cannot be rebound. Withdrawal or a changed
        // caller policy during the fetch must suppress the result.
        if !self.permits(context) {
            return Err(denied());
        }
        Ok(data)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn scope() -> SnapshotScope {
        SnapshotScope {
            project: Id::new("brief").unwrap(),
            member: Id::new("reader:main").unwrap(),
            access: ServiceAccess {
                operation: Id::new("tickets.read").unwrap(),
                resource: Id::new("launch").unwrap(),
            },
            purpose: Id::new("summary").unwrap(),
            operator_reviewed: false,
        }
    }

    fn bind(catalog: &SnapshotCatalog) -> (Arc<dyn PreparedRead>, ToolDispatchContext) {
        let row = scope();
        let session = SessionId::new();
        let read = catalog
            .required(ReadIntent {
                project: &row.project,
                member: &row.member,
                session: &session,
                access: &row.access,
                purpose: &row.purpose,
            })
            .unwrap();
        (
            read,
            ToolDispatchContext::default().with_runtime_identity(session, None),
        )
    }

    #[tokio::test]
    async fn live_reads_load_only_after_validation_and_never_reuse_a_result() {
        let mut catalog = SnapshotCatalog::default();
        let loads = AtomicUsize::new(0);
        catalog
            .insert_live(
                scope(),
                "tickets",
                "Read tickets",
                NonZeroU64::MIN,
                move || {
                    let n = loads.fetch_add(1, Ordering::SeqCst);
                    std::future::ready((n != 1).then_some(json!(n)))
                },
                |_| true,
            )
            .unwrap();
        let (read, context) = bind(&catalog);
        let args = serde_json::value::to_raw_value(&json!({})).unwrap();
        let call = ToolCallView {
            id: "read",
            name: "tickets",
            args: &args,
        };
        let bad = serde_json::value::to_raw_value(&json!({"resource":"other"})).unwrap();
        assert!(
            read.read(1, ToolCallView { args: &bad, ..call }, &context)
                .await
                .is_err()
        );
        assert!(read.read(2, call, &context).await.is_err());
        assert!(
            read.read(1, call, &ToolDispatchContext::default())
                .await
                .is_err()
        );
        assert_eq!(read.read(1, call, &context).await.unwrap(), json!(0));
        assert!(matches!(
            read.read(1, call, &context).await,
            Err(ToolError::AccessDenied { .. })
        ));
        assert_eq!(read.read(1, call, &context).await.unwrap(), json!(2));
        assert_eq!(read.current_revision(), Some(1));
    }

    #[test]
    fn choices_must_be_distinct_nonblank_and_bounded() {
        let mut catalog = SnapshotCatalog::default();
        let mut register = |choices| {
            catalog.insert_live_choices(
                scope(),
                "tickets",
                "Read tickets",
                NonZeroU64::MIN,
                (choices, |_| std::future::ready(None)),
                |_| true,
            )
        };
        for choices in [
            vec![],
            vec![String::new()],
            vec!["a".into(), " \t".into()],
            vec!["a".into(), "b".into(), "a".into()],
            (0..9).map(|i| i.to_string()).collect(),
        ] {
            assert!(matches!(
                register(choices),
                Err(RegistrationError::InvalidCatalog)
            ));
        }
        register((0..8).map(|i| i.to_string()).collect()).unwrap();
    }

    #[tokio::test]
    async fn choice_reads_accept_exactly_one_approved_string_after_authorization() {
        let mut catalog = SnapshotCatalog::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let loads = calls.clone();
        catalog
            .insert_live_choices(
                scope(),
                "tickets",
                "Read tickets",
                NonZeroU64::MIN,
                (vec!["launch".into(), "Open issues".into()], move |choice| {
                    loads.fetch_add(1, Ordering::SeqCst);
                    std::future::ready(Some(json!(choice)))
                }),
                |_| true,
            )
            .unwrap();
        let (read, context) = bind(&catalog);
        assert_eq!(
            read.definition().input_schema,
            json!({
                "type": "object",
                "properties": {"choice": {"type": "string", "enum": ["launch", "Open issues"]}},
                "required": ["choice"],
                "additionalProperties": false
            })
        );
        let call = ToolCallView {
            id: "read",
            name: "tickets",
            args: serde_json::from_str(r#"{"choice":"Open issues"}"#).unwrap(),
        };
        for raw in [
            r#"{}"#,
            r#"["launch"]"#,
            r#"{"choice":null}"#,
            r#"{"choice":1}"#,
            r#"{"choice":"other"}"#,
            r#"{"choice":"launch "}"#,
            r#"{"choice":"open issues"}"#,
            r#"{"choice":"launch","resource":"other"}"#,
            r#"{"choice":"other","choice":"launch"}"#,
            r#"{"choice":"launch","\u0063hoice":"launch"}"#,
        ] {
            let args = serde_json::from_str(raw).unwrap();
            assert!(
                matches!(
                    read.read(1, ToolCallView { args, ..call }, &context).await,
                    Err(ToolError::InvalidArguments { .. })
                ),
                "{raw}"
            );
        }
        assert!(read.read(2, call, &context).await.is_err());
        assert!(
            read.read(1, call, &ToolDispatchContext::default())
                .await
                .is_err()
        );
        assert!(
            read.read(
                1,
                ToolCallView {
                    name: "other",
                    ..call
                },
                &context
            )
            .await
            .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            read.read(1, call, &context).await.unwrap(),
            json!("Open issues")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_pending_read_discards_results_after_policy_or_record_withdrawal() {
        check_withdrawal(false).await;
        check_withdrawal(true).await;
    }

    async fn check_withdrawal(with_choices: bool) {
        let mut catalog = SnapshotCatalog::default();
        let allowed = Arc::new(AtomicBool::new(true));
        let policy = allowed.clone();
        let ready = Arc::new(Notify::new());
        let release = ready.clone();
        let load = move || {
            let release = release.clone();
            async move {
                release.notified().await;
                Some(json!("held"))
            }
        };
        let permits = move |_: &ToolDispatchContext| policy.load(Ordering::SeqCst);
        let args = if with_choices {
            catalog
                .insert_live_choices(
                    scope(),
                    "tickets",
                    "Read tickets",
                    NonZeroU64::MIN,
                    (vec!["launch".into()], move |_| load()),
                    permits,
                )
                .unwrap();
            json!({"choice":"launch"})
        } else {
            catalog
                .insert_live(
                    scope(),
                    "tickets",
                    "Read tickets",
                    NonZeroU64::MIN,
                    load,
                    permits,
                )
                .unwrap();
            json!({})
        };
        let (read, context) = bind(&catalog);
        let args = serde_json::value::to_raw_value(&args).unwrap();
        let call = ToolCallView {
            id: "read",
            name: "tickets",
            args: &args,
        };
        for revoke in [false, true] {
            allowed.store(true, Ordering::SeqCst);
            let mut pending = read.read(1, call, &context);
            assert!(
                pending
                    .as_mut()
                    .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                    .is_pending()
            );
            if revoke {
                assert!(catalog.revoke(&scope()));
            } else {
                allowed.store(false, Ordering::SeqCst);
            }
            ready.notify_one();
            assert!(matches!(pending.await, Err(ToolError::AccessDenied { .. })));
        }
        assert_eq!(read.current_revision(), None);
    }
}
