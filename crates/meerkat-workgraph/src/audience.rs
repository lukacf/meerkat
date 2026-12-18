//! Named audiences: a work item can be confidential to one named audience.
//!
//! Two facts decide whether a reader is given an item, and they have
//! different owners:
//!
//! - The item's audience is typed state of the item, in its owning machine
//!   (`WorkGraphLifecycleMachineState::audience`). It is a name and nothing
//!   else. An item with none of its own reads its parents': it is readable
//!   only where every parent is.
//! - Who belongs to an audience is a fact of the host. The host gives a
//!   reader's service value a [`WorkGraphAudienceGrant`]; nothing a caller
//!   types, and nothing stored on an item, makes a reader a member.
//!
//! A reader outside an item's audience is given no row, no event and no
//! snapshot entry for it, and the answers it gets count nothing of it: every
//! total, cut and cursor is computed over the rows the reader may read. An
//! item whose audience cannot be decided (an edge to a parent the
//! observation does not hold, a cycle) is not readable; that closes that
//! item only.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;

use serde::{Deserialize, Serialize};

use crate::error::WorkGraphError;
use crate::machines::workgraph_lifecycle as wg_dsl;
use crate::types::{
    WorkEdge, WorkEdgeKind, WorkGraphEvent, WorkGraphEventKind, WorkGraphFact, WorkItem,
    WorkItemId, WorkOwnerKey,
};

/// The name of an audience. A name is not a permission: it restricts who is
/// given the item, and only a host's grant says who that is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
pub struct WorkAudience(String);

/// The longest audience name, in bytes.
pub const WORK_AUDIENCE_MAX_BYTES: usize = 128;

impl WorkAudience {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        let value = value.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(WorkGraphError::InvalidInput(
                "an audience name must not be empty".to_string(),
            ));
        }
        if trimmed.len() > WORK_AUDIENCE_MAX_BYTES {
            return Err(WorkGraphError::InvalidInput(format!(
                "an audience name is at most {WORK_AUDIENCE_MAX_BYTES} bytes"
            )));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(WorkGraphError::InvalidInput(
                "an audience name must not hold control characters".to_string(),
            ));
        }
        Ok(Self(trimmed.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn to_machine(&self) -> wg_dsl::WorkAudienceRef {
        wg_dsl::WorkAudienceRef(self.0.clone())
    }
}

impl TryFrom<String> for WorkAudience {
    type Error = WorkGraphError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<WorkAudience> for String {
    fn from(value: WorkAudience) -> Self {
        value.0
    }
}

impl std::fmt::Display for WorkAudience {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which audiences a reader belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkAudienceReach {
    /// The audiences named, and no other. With none named the reader is
    /// given the items that have no audience, and nothing confidential.
    Named(BTreeSet<WorkAudience>),
    /// Every audience: the host's own reads (its start steps, its attention
    /// passes, its operator), which no audience hides anything from. A host
    /// says so for its own service value; no reader has it by default.
    Every,
}

impl Default for WorkAudienceReach {
    fn default() -> Self {
        Self::Named(BTreeSet::new())
    }
}

/// What a host grants one reader of a namespace about audiences: the
/// audiences it belongs to and the audiences it may set on an item.
///
/// A service value made without one belongs to no audience and assigns
/// none: it is given the items that have no audience and nothing
/// confidential. A host gives its own service value
/// [`WorkGraphAudienceGrant::host`], and hands a member, or a person, a copy
/// of its service with that reader's grant
/// ([`crate::WorkGraphService::with_audience_grant`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkGraphAudienceGrant {
    reach: WorkAudienceReach,
    assignable: BTreeSet<WorkAudience>,
}

impl WorkGraphAudienceGrant {
    /// A reader that belongs to exactly `audiences` and may assign none.
    pub fn member_of(audiences: impl IntoIterator<Item = WorkAudience>) -> Self {
        Self {
            reach: WorkAudienceReach::Named(audiences.into_iter().collect()),
            assignable: BTreeSet::new(),
        }
    }

    /// A reader that belongs to no audience and may assign none.
    pub fn outside_every_audience() -> Self {
        Self::default()
    }

    /// The host's own reach: every audience, assigning none.
    pub fn host() -> Self {
        Self {
            reach: WorkAudienceReach::Every,
            assignable: BTreeSet::new(),
        }
    }

    /// The same reader, authorized by the host to set each of `audiences`
    /// on an item, and to clear an item's audience when it is one of them.
    #[must_use]
    pub fn assigning(mut self, audiences: impl IntoIterator<Item = WorkAudience>) -> Self {
        self.assignable.extend(audiences);
        self
    }

    pub fn reach(&self) -> &WorkAudienceReach {
        &self.reach
    }

    /// Whether the reader belongs to `audience`.
    pub fn includes(&self, audience: &WorkAudience) -> bool {
        match &self.reach {
            WorkAudienceReach::Every => true,
            WorkAudienceReach::Named(audiences) => audiences.contains(audience),
        }
    }

    /// Whether the host authorized the reader to set or clear `audience`.
    pub fn may_assign(&self, audience: &WorkAudience) -> bool {
        self.assignable.contains(audience)
    }

    /// Checklist-wide facts require every audience unless the store keeps
    /// none. An unknown capability leaves the decision unknown for a limited
    /// reader. A reader of every audience need not consult the store.
    pub(crate) fn reads_checklist_waits(
        &self,
        keeping: impl FnOnce() -> crate::WorkGraphAudienceKeeping,
    ) -> Option<bool> {
        use crate::WorkGraphAudienceKeeping::{Kept, NotKept, NotKnown};
        if self.reads_every_audience() {
            return Some(true);
        }
        match keeping() {
            Kept => Some(false),
            NotKept => Some(true),
            NotKnown => None,
        }
    }

    /// Whether no audience hides anything from this reader.
    pub(crate) fn reads_every_audience(&self) -> bool {
        matches!(self.reach, WorkAudienceReach::Every)
    }
}

/// The reach of a reader that belongs to no audience and sets none.
pub(crate) static NO_AUDIENCE: WorkGraphAudienceGrant = WorkGraphAudienceGrant {
    reach: WorkAudienceReach::Named(BTreeSet::new()),
    assignable: BTreeSet::new(),
};

/// The member a tool answer carries for a caller whose audience membership
/// the host could not read.
pub const WORK_AUDIENCE_MEMBERSHIP_MEMBER: &str = "audience_membership";

/// What an answer says about its caller's audience membership when it is
/// not simply known. Present only then; an answer without the member was
/// made for a reader whose membership the host knew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkAudienceMembershipMarker {
    /// The host's membership source could not be read for this caller: the
    /// answer holds the items that have no audience and nothing of any
    /// other, so the caller's view may be incomplete.
    Unreadable,
}

/// The host's answer to what it grants a caller about audiences.
///
/// A host that binds callers to its service
/// ([`crate::WorkGraphService::for_caller`]) installs one with
/// [`crate::WorkGraphService::with_audience_membership`]. It is asked once
/// for every bound copy, with the host's own key of the caller, and its
/// answer is the copy's grant. It is the one place where a caller becomes a
/// member of an audience: nothing a caller types reaches it. Without one, a
/// bound caller belongs to no audience. An error refuses the call the copy
/// was made for.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait WorkGraphAudienceMembership: Send + Sync {
    async fn grant_for(
        &self,
        caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError>;
}

impl WorkItem {
    /// The audience the item is confidential to, as its machine holds it:
    /// `None` when the item has no audience of its own (it then reads its
    /// parents'). An audience name the machine holds and this crate refuses
    /// as a name is an error: the item's audience is then not known.
    pub fn audience(&self) -> Result<Option<WorkAudience>, WorkGraphError> {
        self.machine_state
            .audience
            .as_ref()
            .map(|audience| WorkAudience::new(audience.0.clone()))
            .transpose()
    }
}

/// The items and parent edges a reader is judged over: one observation of
/// the namespace where the store gives one, and otherwise the store's item
/// list and edge list, which every store has. An item the edge list names
/// and the item list does not hold is not readable, so two reads close
/// what they cannot decide and open nothing.
pub(crate) async fn reader_graph<S: crate::store::WorkGraphStore + ?Sized>(
    store: &S,
    realm_id: &str,
    namespace: &crate::types::WorkNamespace,
) -> Result<(Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
    match store.read_namespace_graph(realm_id, namespace).await {
        Ok((_, items, edges)) => Ok((items, edges)),
        Err(WorkGraphError::UnsupportedBackend(_)) => {
            let items = store
                .list_items(crate::types::WorkItemFilter {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    include_terminal: true,
                    ..crate::types::WorkItemFilter::default()
                })
                .await?;
            let edges = store.list_edges(realm_id, namespace).await?;
            Ok((items, edges))
        }
        Err(error) => Err(error),
    }
}

/// What one observation of a namespace holds of an item's own audience.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnAudience {
    /// The observation holds no such item.
    Absent,
    /// The item's audience cannot be read as a name.
    Unreadable,
    /// The item has no audience of its own: it reads its parents'.
    Inherited,
    /// The item is confidential to this audience.
    Named(WorkAudience),
}

impl OwnAudience {
    pub(crate) fn of(item: Option<&WorkItem>) -> Self {
        match item.map(WorkItem::audience) {
            None => Self::Absent,
            Some(Ok(None)) => Self::Inherited,
            Some(Ok(Some(audience))) => Self::Named(audience),
            Some(Err(_)) => Self::Unreadable,
        }
    }
}

/// One observation of a namespace, as a reader's judgment reads it: an
/// item's own audience and the ids of its parents. A store that holds its
/// rows by key answers both from the rows the judgment names, so a judgment
/// costs what it names and not the namespace.
pub(crate) trait AudienceObservation {
    type Error;

    fn own_audience(&self, id: &WorkItemId) -> Result<OwnAudience, Self::Error>;

    /// The items `id` has a parent edge to.
    fn parents(&self, id: &WorkItemId) -> Result<Vec<WorkItemId>, Self::Error>;
}

/// One reader's judgment over one observation of a namespace.
///
/// An item is readable when it has an audience of its own that the reader
/// belongs to, or has none and every parent is readable (an item with no
/// audience and no parent is readable to every reader). Whatever cannot be
/// decided is not readable. An item is decided once for the observation.
pub(crate) struct ReaderJudgment<'a, O> {
    grant: &'a WorkGraphAudienceGrant,
    observation: O,
    decided: RefCell<BTreeMap<WorkItemId, bool>>,
}

impl<'a, O: AudienceObservation> ReaderJudgment<'a, O> {
    pub(crate) fn new(grant: &'a WorkGraphAudienceGrant, observation: O) -> Self {
        Self {
            grant,
            observation,
            decided: RefCell::new(BTreeMap::new()),
        }
    }

    /// Whether the reader is given the item `id` of this observation. An id
    /// the observation does not hold is not readable.
    pub(crate) fn reads(&self, id: &WorkItemId) -> Result<bool, O::Error> {
        if self.grant.reads_every_audience() {
            return Ok(self.observation.own_audience(id)? != OwnAudience::Absent);
        }
        self.decide(id, &mut BTreeSet::new())
    }

    fn decide(
        &self,
        id: &WorkItemId,
        walking: &mut BTreeSet<WorkItemId>,
    ) -> Result<bool, O::Error> {
        if let Some(&decided) = self.decided.borrow().get(id) {
            return Ok(decided);
        }
        let readable = match self.observation.own_audience(id)? {
            OwnAudience::Absent | OwnAudience::Unreadable => false,
            OwnAudience::Named(audience) => self.grant.includes(&audience),
            OwnAudience::Inherited => {
                // A parent edge that loops back on the walk cannot be
                // decided, and what cannot be decided is not readable: every
                // item of such a loop has no audience of its own, so each
                // of them is decided the same wherever the walk began.
                if !walking.insert(id.clone()) {
                    return Ok(false);
                }
                let mut readable = true;
                for parent in self.observation.parents(id)? {
                    if !self.decide(&parent, walking)? {
                        readable = false;
                        break;
                    }
                }
                walking.remove(id);
                readable
            }
        };
        self.decided.borrow_mut().insert(id.clone(), readable);
        Ok(readable)
    }

    /// Whether the reader is given `event`.
    ///
    /// An event is judged twice, and both must hold: by the audience the
    /// item had when the event was written (the item the event's payload
    /// carries, where it carries one), and by every item the event names as
    /// those items stand in this observation (the event's own item, the two
    /// ends of an edge, the item of an attention or execution binding, the
    /// items of its facts). An event whose kind's own keys name no item is
    /// withheld. A name that cannot be read as an item id, or an audience
    /// that cannot be read as a name, closes the event.
    pub(crate) fn reads_event(&self, event: &WorkGraphEvent) -> Result<bool, O::Error> {
        if self.grant.reads_every_audience() {
            return Ok(true);
        }
        match event
            .payload
            .get("item")
            .and_then(|item| item.get("machine_state"))
            .and_then(|state| state.get("audience"))
        {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::String(name)) => match WorkAudience::new(name.clone()) {
                Ok(audience) if self.grant.includes(&audience) => {}
                _ => return Ok(false),
            },
            Some(_) => return Ok(false),
        }
        let mut named = Vec::new();
        if let Some(id) = &event.item_id {
            named.push(id.clone());
        }
        // Every kind names its items under keys of its own. An event whose
        // kind's keys name none is withheld: a payload of another shape is
        // not given to everybody because this judgment could not find whom
        // it is about. A new kind does not compile until it is listed here.
        let names_an_item = |path: &[&str]| {
            path.iter()
                .try_fold(&event.payload, |value, key| value.get(key))
                .is_some_and(serde_json::Value::is_string)
        };
        let names_its_items = match event.kind {
            WorkGraphEventKind::Created
            | WorkGraphEventKind::Updated
            | WorkGraphEventKind::ReadinessObserved
            | WorkGraphEventKind::Claimed
            | WorkGraphEventKind::Released
            | WorkGraphEventKind::Blocked
            | WorkGraphEventKind::Unblocked
            | WorkGraphEventKind::Closed
            | WorkGraphEventKind::EvidenceAdded => event.item_id.is_some(),
            WorkGraphEventKind::Linked => {
                names_an_item(&["edge", "from_id"]) && names_an_item(&["edge", "to_id"])
            }
            WorkGraphEventKind::AttentionCreated | WorkGraphEventKind::AttentionUpdated => {
                names_an_item(&["attention", "work_ref", "item_id"])
            }
            WorkGraphEventKind::ExecutionBound | WorkGraphEventKind::ExecutionTransitioned => {
                names_an_item(&["execution_binding", "work_ref", "item_id"])
            }
        };
        if !names_its_items {
            return Ok(false);
        }
        for path in [
            &["item", "id"][..],
            &["edge", "from_id"][..],
            &["edge", "to_id"][..],
            &["attention", "work_ref", "item_id"][..],
            &["execution_binding", "work_ref", "item_id"][..],
        ] {
            let mut value = Some(&event.payload);
            for key in path {
                value = value.and_then(|value| value.get(key));
            }
            match value {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::String(id)) => match WorkItemId::new(id.clone()) {
                    Ok(id) => named.push(id),
                    Err(_) => return Ok(false),
                },
                Some(_) => return Ok(false),
            }
        }
        for fact in &event.facts {
            match fact {
                WorkGraphFact::ItemReady { item_id, .. }
                | WorkGraphFact::LeaseExpired { item_id, .. } => named.push(item_id.clone()),
                WorkGraphFact::NamespaceTerminal { .. } => {}
            }
        }
        for id in &named {
            if !self.decide(id, &mut BTreeSet::new())? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether the item an event's row is filed under leaves the event open
    /// to the reader, before the event's payload is read. `false` closes
    /// the event whatever its payload holds: the row names an item the
    /// reader is not given as it stands in this observation, or a name
    /// that is no item id. [`Self::reads_event`] judges an event by that
    /// item too, so this decides nothing that it would decide otherwise for
    /// a row whose key is its event's item; it only spares the payload of
    /// an event that is closed already. `true` gives nothing: the event is
    /// still judged whole. A row filed under no item says nothing either
    /// way. Its callers are the SQLite store's reads, which are not built
    /// for wasm32.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn row_leaves_event_open(&self, item: Option<&str>) -> Result<bool, O::Error> {
        if self.grant.reads_every_audience() {
            return Ok(true);
        }
        match item.map(WorkItemId::new) {
            None => Ok(true),
            Some(Ok(id)) => self.decide(&id, &mut BTreeSet::new()),
            Some(Err(_)) => Ok(false),
        }
    }

    /// The sequence of the newest event the reader is given, of events
    /// handed newest first: the read ends at the first one it is given.
    pub(crate) fn newest_given<'e>(
        &self,
        newest_first: impl IntoIterator<Item = &'e WorkGraphEvent>,
    ) -> Result<Option<i64>, O::Error> {
        for event in newest_first {
            if let Some(seq) = event.seq
                && self.reads_event(event)?
            {
                return Ok(Some(seq));
            }
        }
        Ok(None)
    }
}

/// The items and parent edges of one observation of a namespace, held
/// whole.
pub(crate) struct NamespaceObservation<'a> {
    items: BTreeMap<&'a WorkItemId, &'a WorkItem>,
    parents: BTreeMap<&'a WorkItemId, Vec<&'a WorkItemId>>,
}

impl<'a> NamespaceObservation<'a> {
    pub(crate) fn new(items: &'a [WorkItem], edges: &'a [WorkEdge]) -> Self {
        let mut parents = BTreeMap::<_, Vec<_>>::new();
        for edge in edges {
            if edge.kind == WorkEdgeKind::Parent {
                parents.entry(&edge.from_id).or_default().push(&edge.to_id);
            }
        }
        Self {
            items: items.iter().map(|item| (&item.id, item)).collect(),
            parents,
        }
    }
}

/// The audiences that decide who is given the item `id` as the observation
/// holds it: its own, else those of every parent, up the tree. An empty set
/// is an item every reader of the namespace is given. `None` when it cannot
/// be decided: an item the observation does not hold, an audience that is
/// not a name, a parent edge that loops.
pub(crate) fn deciding_audiences<O: AudienceObservation>(
    observation: &O,
    id: &WorkItemId,
) -> Result<Option<BTreeSet<WorkAudience>>, O::Error> {
    fn walk<O: AudienceObservation>(
        observation: &O,
        id: &WorkItemId,
        walking: &mut BTreeSet<WorkItemId>,
        found: &mut BTreeSet<WorkAudience>,
    ) -> Result<bool, O::Error> {
        match observation.own_audience(id)? {
            OwnAudience::Absent | OwnAudience::Unreadable => Ok(false),
            OwnAudience::Named(audience) => {
                found.insert(audience);
                Ok(true)
            }
            OwnAudience::Inherited => {
                if !walking.insert(id.clone()) {
                    return Ok(false);
                }
                for parent in observation.parents(id)? {
                    if !walk(observation, &parent, walking, found)? {
                        return Ok(false);
                    }
                }
                walking.remove(id);
                Ok(true)
            }
        }
    }
    let mut found = BTreeSet::new();
    Ok(walk(observation, id, &mut BTreeSet::new(), &mut found)?.then_some(found))
}

impl AudienceObservation for NamespaceObservation<'_> {
    type Error = Infallible;

    fn own_audience(&self, id: &WorkItemId) -> Result<OwnAudience, Infallible> {
        Ok(OwnAudience::of(self.items.get(id).copied()))
    }

    fn parents(&self, id: &WorkItemId) -> Result<Vec<WorkItemId>, Infallible> {
        Ok(self
            .parents
            .get(id)
            .into_iter()
            .flatten()
            .map(|&parent| parent.clone())
            .collect())
    }
}

/// One reader's judgment over the items and the parent edges of one
/// observation of a namespace that a read already holds whole (a list, the
/// ready set, a snapshot).
pub(crate) struct AudienceIndex<'a>(ReaderJudgment<'a, NamespaceObservation<'a>>);

impl<'a> AudienceIndex<'a> {
    pub(crate) fn new(
        grant: &'a WorkGraphAudienceGrant,
        items: &'a [WorkItem],
        edges: &'a [WorkEdge],
    ) -> Self {
        Self(ReaderJudgment::new(
            grant,
            NamespaceObservation::new(items, edges),
        ))
    }

    /// [`ReaderJudgment::reads`] over the observation held.
    pub(crate) fn reads(&self, id: &WorkItemId) -> bool {
        let Ok(reads) = self.0.reads(id);
        reads
    }

    /// [`ReaderJudgment::reads_event`] over the observation held.
    pub(crate) fn reads_event(&self, event: &WorkGraphEvent) -> bool {
        let Ok(reads) = self.0.reads_event(event);
        reads
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn an_audience_name_is_trimmed_and_bounded() {
        assert_eq!(
            WorkAudience::new("  finance  ").expect("a name").as_str(),
            "finance"
        );
        assert!(WorkAudience::new("   ").is_err());
        assert!(WorkAudience::new("a".repeat(WORK_AUDIENCE_MAX_BYTES + 1)).is_err());
        assert!(WorkAudience::new("fin\nance").is_err());
    }

    #[test]
    fn a_grant_names_what_it_reads_and_what_it_assigns_apart() {
        let finance = WorkAudience::new("finance").expect("a name");
        let legal = WorkAudience::new("legal").expect("a name");
        let member = WorkGraphAudienceGrant::member_of([finance.clone()]);
        assert!(member.includes(&finance));
        assert!(!member.includes(&legal));
        assert!(!member.may_assign(&finance), "belonging assigns nothing");
        let assigner = WorkGraphAudienceGrant::outside_every_audience().assigning([legal.clone()]);
        assert!(assigner.may_assign(&legal));
        assert!(!assigner.includes(&legal), "assigning is not belonging");
        let host = WorkGraphAudienceGrant::host();
        assert!(host.includes(&finance) && host.includes(&legal));
        assert!(!host.may_assign(&finance));
    }

    /// An event whose kind's own keys name no item is withheld from a
    /// reader that is judged: a payload of another shape is not given to
    /// everybody. A reader no audience hides anything from is given it.
    #[test]
    fn an_event_whose_kinds_keys_name_no_item_is_withheld() {
        let event = |kind: WorkGraphEventKind, payload: serde_json::Value| {
            WorkGraphEvent::graph(
                "realm".to_string(),
                crate::types::WorkNamespace::default(),
                kind,
                chrono::Utc::now(),
                payload,
            )
        };
        let shapes = [
            event(
                WorkGraphEventKind::Linked,
                serde_json::json!({ "link": { "from": "work_a", "to": "work_b" } }),
            ),
            event(WorkGraphEventKind::Updated, serde_json::json!({})),
            event(
                WorkGraphEventKind::AttentionUpdated,
                serde_json::json!({ "binding": { "item": "work_a" } }),
            ),
            event(
                WorkGraphEventKind::ExecutionBound,
                serde_json::json!({ "binding": { "item": "work_a" } }),
            ),
        ];
        let outside = WorkGraphAudienceGrant::outside_every_audience();
        let judged = AudienceIndex::new(&outside, &[], &[]);
        let host = WorkGraphAudienceGrant::host();
        let not_judged = AudienceIndex::new(&host, &[], &[]);
        for shape in &shapes {
            assert!(!judged.reads_event(shape), "{shape:?}");
            assert!(not_judged.reads_event(shape), "{shape:?}");
        }
    }
}
