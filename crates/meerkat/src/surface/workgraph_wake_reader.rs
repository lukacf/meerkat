//! The stock read of a work item for a schedule's wake
//! ([`meerkat_schedule::ScheduleWakeReader`]): what the wake's target would
//! read with its own `workgraph_get`, and nothing the target could not read.

use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::fork_notice::ForkSeedSourceTools;
use meerkat_core::types::SessionId;
use meerkat_schedule::{ScheduleWakeRead, ScheduleWakeReader};
use meerkat_workgraph::{WorkGraphToolErrorCode, handle_unscoped_workgraph_tools_call};

use crate::{PersistentSessionService, SessionAgentBuilder, WorkGraphService};

/// The tool a session reads one work item with.
const WORK_ITEM_READ_TOOL: &str = "workgraph_get";

/// The tools a session can call now, as a host reads them without waiting
/// on a turn the session is running.
#[async_trait]
pub(super) trait WakeTargetTools: Send + Sync {
    async fn visible_tools(&self, target: &SessionId) -> ForkSeedSourceTools;
}

#[async_trait]
impl<B: SessionAgentBuilder + 'static> WakeTargetTools for PersistentSessionService<B> {
    async fn visible_tools(&self, target: &SessionId) -> ForkSeedSourceTools {
        self.fork_source_tools(target).await
    }
}

/// A runtime-backed host's wake reader over the WorkGraph service its
/// sessions' own tools read.
///
/// A read runs as the wake's target. The item is read only when the
/// target's own visible tools hold `workgraph_get` now, through the same
/// tool call that tool makes, on the copy of the service bound to the
/// target ([`WorkGraphService::for_session_caller`], as the tool surface
/// binds a session's call), so the turn is handed the text its own read
/// would show. What the host itself may read with the value it gave this
/// reader is never the target's: a grant the host set by hand is not
/// carried to the copy, and a membership source answers for the target. A
/// target that does not hold the tool is refused, and the item is not read
/// for it: a reference gives nobody a read their tools do not give them. A
/// target whose tools cannot be read now (it is not live in this process),
/// or that the service cannot be bound to, answers as unavailable.
pub(super) struct WorkGraphWakeReader<T: ?Sized> {
    workgraph: WorkGraphService,
    tools: Arc<T>,
}

impl<T: WakeTargetTools + ?Sized> WorkGraphWakeReader<T> {
    pub(super) fn new(workgraph: WorkGraphService, tools: Arc<T>) -> Self {
        Self { workgraph, tools }
    }
}

#[async_trait]
impl<T: WakeTargetTools + ?Sized> ScheduleWakeReader for WorkGraphWakeReader<T> {
    async fn read_work_item(&self, target: &SessionId, id: &str) -> ScheduleWakeRead {
        match self.tools.visible_tools(target).await {
            ForkSeedSourceTools::Read { names } => {
                if !names
                    .iter()
                    .any(|name| name.as_str() == WORK_ITEM_READ_TOOL)
                {
                    return ScheduleWakeRead::Refused;
                }
            }
            ForkSeedSourceTools::NotRead { .. } => return ScheduleWakeRead::Unavailable,
        }
        // The target's own copy of the service: the item is read as the
        // target's tool call reads it, never as the host reads.
        let Ok(as_the_target) = self.workgraph.for_session_caller(target).await else {
            return ScheduleWakeRead::Unavailable;
        };
        match handle_unscoped_workgraph_tools_call(
            &as_the_target,
            WORK_ITEM_READ_TOOL,
            &serde_json::json!({ "id": id }),
        )
        .await
        {
            Ok(item) => ScheduleWakeRead::Current {
                text: item.to_string(),
            },
            // What the target's own read answers for an id that names no
            // item, or that cannot name one.
            Err(error) => match error.code {
                WorkGraphToolErrorCode::NotFound | WorkGraphToolErrorCode::InvalidArguments => {
                    ScheduleWakeRead::Missing
                }
                _ => ScheduleWakeRead::Unavailable,
            },
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use meerkat_core::fork_notice::ForkToolsNotComparedReason;
    use meerkat_core::types::ToolName;
    use meerkat_workgraph::{
        MemoryWorkGraphStore, WorkGraphStore, WorkNamespace, handle_unscoped_workgraph_tools_call,
    };
    use serde_json::{Value, json};

    use super::*;

    /// The tools of each session, as the row states them; a session the row
    /// states nothing of is not live.
    #[derive(Default)]
    struct StatedTools {
        of: Mutex<BTreeMap<String, Vec<&'static str>>>,
    }

    impl StatedTools {
        fn session_with(&self, tools: &[&'static str]) -> SessionId {
            let session_id = SessionId::new();
            self.of
                .lock()
                .expect("tools lock")
                .insert(session_id.to_string(), tools.to_vec());
            session_id
        }
    }

    #[async_trait]
    impl WakeTargetTools for StatedTools {
        async fn visible_tools(&self, target: &SessionId) -> ForkSeedSourceTools {
            match self.of.lock().expect("tools lock").get(&target.to_string()) {
                Some(names) => ForkSeedSourceTools::Read {
                    names: names.iter().map(|name| ToolName::new(*name)).collect(),
                },
                None => ForkSeedSourceTools::NotRead {
                    reason: ForkToolsNotComparedReason::SourceNotLive,
                },
            }
        }
    }

    struct Row {
        workgraph: WorkGraphService,
        tools: Arc<StatedTools>,
        reader: WorkGraphWakeReader<StatedTools>,
    }

    fn row() -> Row {
        let store = Arc::new(MemoryWorkGraphStore::new()) as Arc<dyn WorkGraphStore>;
        let workgraph = WorkGraphService::with_scope(
            store,
            "realm-a",
            WorkNamespace::new("default").expect("namespace"),
        );
        let tools = Arc::new(StatedTools::default());
        Row {
            reader: WorkGraphWakeReader::new(workgraph.clone(), Arc::clone(&tools)),
            workgraph,
            tools,
        }
    }

    impl Row {
        async fn tool(&self, name: &str, args: Value) -> Value {
            handle_unscoped_workgraph_tools_call(&self.workgraph, name, &args)
                .await
                .unwrap_or_else(|error| panic!("{name} through the tool surface: {error:?}"))
        }

        async fn open_item(&self, title: &str) -> Value {
            self.tool("workgraph_create", json!({ "title": title }))
                .await["item"]
                .clone()
        }
    }

    /// A target that holds `workgraph_get` is handed the item as its own
    /// read answers it now: the text is that tool's answer, also after the
    /// item changed.
    #[tokio::test]
    async fn a_target_that_holds_the_read_tool_is_handed_what_its_own_read_answers() {
        let row = row();
        let target = row.tools.session_with(&["workgraph_get", "workgraph_list"]);
        let item = row.open_item("the item a wake refers to").await;
        let id = item["id"].as_str().expect("the item's id");

        let own_read = row.tool("workgraph_get", json!({ "id": id })).await;
        assert_eq!(
            row.reader.read_work_item(&target, id).await,
            ScheduleWakeRead::Current {
                text: own_read.to_string()
            },
            "the wake reads what the target's own workgraph_get answers"
        );

        row.tool(
            "workgraph_add_evidence",
            json!({
                "id": id,
                "expected_revision": item["revision"],
                "evidence": { "kind": "finding", "id": "e1", "summary": "added after the first read" },
            }),
        )
        .await;
        let own_read_after = row.tool("workgraph_get", json!({ "id": id })).await;
        assert_ne!(own_read_after, own_read, "the item changed");
        assert_eq!(
            row.reader.read_work_item(&target, id).await,
            ScheduleWakeRead::Current {
                text: own_read_after.to_string()
            },
            "a later wake reads the item as it is then"
        );
    }

    /// A reference gives a target no read its own tools do not give it: a
    /// target without `workgraph_get` is refused, although the item is
    /// there and another target reads it.
    #[tokio::test]
    async fn a_target_without_the_read_tool_is_refused_an_item_that_exists() {
        let row = row();
        let without = row.tools.session_with(&["workgraph_list", "shell"]);
        let with = row.tools.session_with(&["workgraph_get"]);
        let item = row.open_item("an item only some may read").await;
        let id = item["id"].as_str().expect("the item's id");

        assert_eq!(
            row.reader.read_work_item(&without, id).await,
            ScheduleWakeRead::Refused
        );
        assert!(
            matches!(
                row.reader.read_work_item(&with, id).await,
                ScheduleWakeRead::Current { .. }
            ),
            "the item is there for a target that holds the tool"
        );
    }

    /// A target whose tools cannot be read now is told nothing of the item:
    /// unavailable, never missing and never the item.
    #[tokio::test]
    async fn a_target_whose_tools_cannot_be_read_now_answers_unavailable() {
        let row = row();
        let not_live = SessionId::new();
        let item = row.open_item("an item nobody can be shown now").await;
        let id = item["id"].as_str().expect("the item's id");

        assert_eq!(
            row.reader.read_work_item(&not_live, id).await,
            ScheduleWakeRead::Unavailable
        );
    }

    /// An id that names no item answers as missing for a target that holds
    /// the tool, as its own read would.
    #[tokio::test]
    async fn an_id_that_names_no_item_is_missing_for_a_target_that_holds_the_tool() {
        let row = row();
        let target = row.tools.session_with(&["workgraph_get"]);
        let item = row.open_item("the only item").await;
        let other_id = format!("{}-no-such-item", item["id"].as_str().expect("the id"));

        let own_read = handle_unscoped_workgraph_tools_call(
            &row.workgraph,
            "workgraph_get",
            &json!({ "id": other_id }),
        )
        .await;
        assert!(own_read.is_err(), "the target's own read finds no item");
        assert_eq!(
            row.reader.read_work_item(&target, &other_id).await,
            ScheduleWakeRead::Missing
        );
    }

    /// An item out of the target's sight (the same store holds it in
    /// another namespace) answers the word an id that names no item
    /// answers: a wake never tells a target that an item it cannot read is
    /// there.
    #[tokio::test]
    async fn an_item_out_of_the_targets_sight_is_missing_like_an_id_that_names_none() {
        let store = Arc::new(MemoryWorkGraphStore::new()) as Arc<dyn WorkGraphStore>;
        let in_sight = WorkGraphService::with_scope(
            Arc::clone(&store),
            "realm-a",
            WorkNamespace::new("default").expect("namespace"),
        );
        let elsewhere = WorkGraphService::with_scope(
            store,
            "realm-a",
            WorkNamespace::new("other").expect("namespace"),
        );
        let tools = Arc::new(StatedTools::default());
        let reader = WorkGraphWakeReader::new(in_sight, Arc::clone(&tools));
        let target = tools.session_with(&["workgraph_get"]);

        let hidden = handle_unscoped_workgraph_tools_call(
            &elsewhere,
            "workgraph_create",
            &json!({ "title": "an item of another namespace" }),
        )
        .await
        .expect("the item is created in the other namespace");
        let hidden_id = hidden["item"]["id"].as_str().expect("the item's id");
        assert!(
            handle_unscoped_workgraph_tools_call(
                &elsewhere,
                "workgraph_get",
                &json!({ "id": hidden_id }),
            )
            .await
            .is_ok(),
            "the item is there for a reader of its own namespace"
        );

        let out_of_sight = reader.read_work_item(&target, hidden_id).await;
        let names_none = reader
            .read_work_item(&target, &format!("{hidden_id}-no-such-item"))
            .await;
        assert_eq!(out_of_sight, ScheduleWakeRead::Missing);
        assert_eq!(
            out_of_sight, names_none,
            "an item out of sight and an id that names none answer one word"
        );
    }

    /// The members of one audience, as a host's membership source says them.
    struct MembersOf {
        audience: meerkat_workgraph::WorkAudience,
        members: Vec<meerkat_workgraph::WorkOwnerKey>,
    }

    #[async_trait]
    impl meerkat_workgraph::WorkGraphAudienceMembership for MembersOf {
        async fn grant_for(
            &self,
            caller: &meerkat_workgraph::WorkOwnerKey,
        ) -> Result<meerkat_workgraph::WorkGraphAudienceGrant, meerkat_workgraph::WorkGraphError>
        {
            Ok(if self.members.contains(caller) {
                meerkat_workgraph::WorkGraphAudienceGrant::member_of([self.audience.clone()])
            } else {
                meerkat_workgraph::WorkGraphAudienceGrant::outside_every_audience()
            })
        }
    }

    /// A wake reads as its target, whatever the host itself may read with
    /// the service value it gave the reader. On a value the host reads
    /// every audience with, an item of an audience is not handed to a
    /// target: its own `workgraph_get` is not given the item, and the wake
    /// answers the word an id that names no item answers. On a value with a
    /// membership source, the item is handed to a target the source says
    /// belongs to its audience and to no other target. An item with no
    /// audience is handed in every case.
    #[tokio::test]
    async fn a_wake_reads_an_item_of_an_audience_as_its_target_and_not_as_the_host() {
        let store = Arc::new(MemoryWorkGraphStore::new()) as Arc<dyn WorkGraphStore>;
        let finance = meerkat_workgraph::WorkAudience::new("finance").expect("an audience name");
        let host = WorkGraphService::with_scope(
            Arc::clone(&store),
            "realm-a",
            WorkNamespace::new("default").expect("namespace"),
        )
        .with_audience_grant(
            meerkat_workgraph::WorkGraphAudienceGrant::host().assigning([finance.clone()]),
        );
        host.store()
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let of_finance = host
            .create_with_audience(
                meerkat_workgraph::CreateWorkItemRequest {
                    title: "an item of one audience".to_string(),
                    ..Default::default()
                },
                finance.clone(),
            )
            .await
            .expect("an item with an audience");
        let of_finance = of_finance.id.as_str();
        let open = handle_unscoped_workgraph_tools_call(
            &host,
            "workgraph_create",
            &json!({ "title": "an item with no audience" }),
        )
        .await
        .expect("an item with no audience");
        let open = open["item"]["id"].as_str().expect("the item's id");
        assert!(
            handle_unscoped_workgraph_tools_call(
                &host,
                "workgraph_get",
                &json!({ "id": of_finance })
            )
            .await
            .is_ok(),
            "the host itself reads the item of the audience"
        );

        // The host's own reach: a grant set by hand on the reader's value.
        let tools = Arc::new(StatedTools::default());
        let reader = WorkGraphWakeReader::new(host.clone(), Arc::clone(&tools));
        let target = tools.session_with(&["workgraph_get"]);
        let own = host
            .for_session_caller(&target)
            .await
            .expect("the target's own copy of the service");
        assert!(
            handle_unscoped_workgraph_tools_call(
                &own,
                "workgraph_get",
                &json!({ "id": of_finance })
            )
            .await
            .is_err(),
            "the target's own read is not given the item of the audience"
        );
        assert_eq!(
            reader.read_work_item(&target, of_finance).await,
            ScheduleWakeRead::Missing,
            "the wake hands the target nothing its own read is not given"
        );
        assert!(
            matches!(
                reader.read_work_item(&target, open).await,
                ScheduleWakeRead::Current { .. }
            ),
            "an item with no audience is handed"
        );

        // A membership source: the source's answer for the target.
        let member = tools.session_with(&["workgraph_get"]);
        let outsider = tools.session_with(&["workgraph_get"]);
        let with_source = host.clone().with_audience_membership(Arc::new(MembersOf {
            audience: finance,
            members: vec![
                meerkat_workgraph::WorkOwnerKey::session(member.to_string())
                    .expect("the member's key"),
            ],
        }));
        let reader = WorkGraphWakeReader::new(with_source, Arc::clone(&tools));
        assert!(
            matches!(
                reader.read_work_item(&member, of_finance).await,
                ScheduleWakeRead::Current { .. }
            ),
            "a target of the audience is handed its item"
        );
        assert_eq!(
            reader.read_work_item(&outsider, of_finance).await,
            ScheduleWakeRead::Missing,
            "a target outside the audience is not"
        );
        assert!(
            matches!(
                reader.read_work_item(&outsider, open).await,
                ScheduleWakeRead::Current { .. }
            ),
            "an item with no audience is handed"
        );
    }
}
