//! Projection of meerkat's TRANSACTIONAL WorkGraph facts onto Meta's event
//! and SSE surfaces.
//!
//! # What a fact is, and what it is not
//!
//! `WorkGraphFact` (meerkat 0.8.22, `meerkat-workgraph/src/types.rs`) is
//! recorded by the SAME durable commit as the mutation that first observes it.
//! It is a ledger fact, not a wake instruction, and this module never promotes
//! one into authority:
//!
//! - A projected fact is a **lossy wake accelerant**. It says "something at
//!   this identity may have changed"; it never says what the current state is.
//! - The envelope carries **identifiers only** ([`WorkGraphFactEnvelope`]).
//!   No `WorkItem`, no status, no owner, no claim, no evidence. A consumer
//!   that wants state MUST read it back through the authoritative WorkGraph
//!   read surface (`meta/workgraph/get`, `/list`, `/ready`, `/snapshot`).
//! - Delivery is best-effort. [`WorkGraphFactStream`] is a
//!   [`tokio::sync::broadcast`] channel: a slow subscriber is dropped with
//!   `RecvError::Lagged` and this module does **not** backfill. Losing a wake
//!   costs latency, never correctness, precisely because no decision may be
//!   made from the fact alone.
//! - Nothing inside Meta consumes a projected fact to make a decision. The
//!   projection is emit-only.
//!
//! # Why polling, and why never `list_attention`
//!
//! meerkat-workgraph exposes no subscription seam at 0.8.22 - there is no
//! `subscribe`, `watch`, or `broadcast` anywhere in the crate. The only
//! readable stream is `WorkGraphService::events`, an `after_seq`-cursored,
//! bounded, ascending page over the durable event ledger, so the bridge is a
//! cursor tail ([`poll_workgraph_facts`]).
//!
//! `WorkGraphService::list_attention` is deliberately NOT on this path.
//! Upstream strips the status filter before the store read
//! (`meerkat-workgraph/src/service.rs:364`) and re-applies eligibility-at-now
//! in process (`:378`), so every call reads `MAX_COLLECTION_LIMIT + 1 = 1001`
//! rows (`:368`) and REFUSES outright above 1000 (`:370`) - while superseded
//! and stopped binding rows accumulate permanently. Calling it once per
//! transition is the outage path; this module never calls it.
//!
//! # Cursor semantics
//!
//! [`WorkGraphFactPage::next_after_seq`] is the maximum `seq` of the events
//! this page actually observed. It is safe to resume from ("no visible event
//! is skipped") but it is deliberately NOT advertised as the raw ledger
//! frontier: `list_public_events` omits the internal `ExecutionBound` /
//! `ExecutionTransitioned` kinds, so ledger rows may exist between two
//! consecutive visible sequences.
//!
//! Events that carry no `seq` cannot advance a cursor, and emitting their
//! facts would re-emit the same fact on every poll forever. Both built-in
//! stores stamp `seq` on every read row (`meerkat-workgraph/src/store.rs:1647`
//! for the memory store, `:4583` for SQLite), so a seq-less row means a custom
//! `WorkGraphStore` is not stamping sequences. Such rows are counted into
//! [`WorkGraphFactPage::events_without_seq`] as a defect signal and never
//! emitted.
//!
//! # Subscription activation window
//!
//! Registering an SSE subscriber wakes the idle tail, while the SSE stream
//! independently sends `workgraph.resync_required` with `initial_sync`. The
//! tail then discovers the current durable frontier before it starts live
//! polling. A mutation committed after `initial_sync` is delivered but before
//! that frontier read completes can therefore be included in the starting
//! cursor and produce no fact wake. This loss is intentional and is the same
//! class of loss as broadcast lag: the stream is never a completeness feed.
//! Consumers whose correctness depends on freshness must schedule durable
//! WorkGraph pulls themselves; `initial_sync` and later facts only accelerate
//! those reads.

use std::sync::Arc;
use std::time::Duration;

use meerkat::{
    WorkGraphError, WorkGraphEvent, WorkGraphEventFilter, WorkGraphFact, WorkGraphService,
    WorkGraphStoreKind, WorkItemId, WorkNamespace,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Notify, broadcast, watch};

use crate::types::{ModuleEvent, UnifiedEvent};

/// Per-poll page size used when a caller does not choose one.
pub const DEFAULT_FACT_POLL_LIMIT: usize = 256;

/// Hard ceiling on a single poll, mirroring upstream's `MAX_COLLECTION_LIMIT`
/// (`meerkat-workgraph/src/service.rs:71`). `WorkGraphService::events` turns a
/// larger limit into `InvalidInput`, so callers are clamped rather than
/// failed - a wake accelerant must not be able to error a tail loop through an
/// over-eager page size.
pub const MAX_FACT_POLL_LIMIT: usize = 1000;

/// Default interval between tail polls.
pub const DEFAULT_FACT_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Broadcast capacity for in-process fact subscribers.
pub const WORKGRAPH_FACTS_CHANNEL_CAP: usize = 512;

/// Module identity used on the existing [`UnifiedEvent::Module`] surface.
pub const WORKGRAPH_EVENT_MODULE: &str = "meta.workgraph";

/// A lossy transactional fact wake. Its payload is a
/// [`WorkGraphFactEnvelope`], not authoritative item state.
pub const WORKGRAPH_FACT_EVENT_TYPE: &str = "workgraph.fact";

/// The subscriber must re-read durable WorkGraph state before acting.
pub const WORKGRAPH_RESYNC_REQUIRED_EVENT_TYPE: &str = "workgraph.resync_required";

/// One transactional WorkGraph fact, addressed by the ledger sequence that
/// observed it.
///
/// Identifiers only, by construction. See the module docs: adding item state
/// here would let a consumer treat the accelerant as authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkGraphFactEnvelope {
    /// Ledger sequence of the mutation event that recorded the fact. Usable
    /// as a resume cursor; see [`WorkGraphFactPage::next_after_seq`].
    pub seq: i64,
    /// Realm of the recording event. Constant for a realm-scoped runtime.
    pub realm_id: String,
    /// Namespace of the recording event.
    pub namespace: WorkNamespace,
    /// Item the recording event was addressed to, when it had one. This is
    /// the event's subject, which is not necessarily the item named inside
    /// `fact` (a `Closed` child records `ItemReady` for its parent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<WorkItemId>,
    /// The transactional fact, verbatim from meerkat.
    pub fact: WorkGraphFact,
}

/// One bounded page of projected facts plus its resume cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkGraphFactPage {
    /// Projected facts in ledger order.
    pub facts: Vec<WorkGraphFactEnvelope>,
    /// Cursor to pass as the next `after_seq`. `None` only when nothing with
    /// a sequence has been observed yet; a caller must then keep its previous
    /// cursor rather than restart from the beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after_seq: Option<i64>,
    /// The page filled its limit, so more may already be pending. Poll again
    /// immediately instead of waiting out the interval.
    pub more_may_be_pending: bool,
    /// Events observed with no ledger sequence. Always `0` against the
    /// built-in stores; a non-zero count is a custom-store defect signal, and
    /// those events contributed no facts.
    pub events_without_seq: usize,
}

impl WorkGraphFactPage {
    /// Whether the page carries no facts at all.
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }
}

/// Project the facts carried by an ordered page of WorkGraph events.
///
/// Pure and store-free so the cursor rules are testable in isolation.
/// `after_seq` is the cursor the page was read with and is preserved when the
/// page observed nothing sequenced.
pub fn project_workgraph_fact_page(
    events: &[WorkGraphEvent],
    after_seq: Option<i64>,
    limit: usize,
) -> WorkGraphFactPage {
    let limit = limit.max(1);
    let mut facts = Vec::new();
    let mut next_after_seq = after_seq;
    let mut events_without_seq = 0usize;
    for event in events {
        // A row with no sequence cannot advance the cursor. Emitting its facts
        // would replay them on every subsequent poll forever, so it is counted
        // and skipped instead.
        let Some(seq) = event.seq else {
            events_without_seq = events_without_seq.saturating_add(1);
            continue;
        };
        next_after_seq = Some(match next_after_seq {
            Some(current) => current.max(seq),
            None => seq,
        });
        for fact in &event.facts {
            facts.push(WorkGraphFactEnvelope {
                seq,
                realm_id: event.realm_id.clone(),
                namespace: event.namespace.clone(),
                item_id: event.item_id.clone(),
                fact: fact.clone(),
            });
        }
    }
    WorkGraphFactPage {
        facts,
        next_after_seq,
        more_may_be_pending: events.len() >= limit,
        events_without_seq,
    }
}

/// Read one bounded page of transactional facts after `after_seq`.
///
/// Routes through `WorkGraphService::events`, which applies this runtime's
/// realm/namespace grant. `limit` is clamped into
/// `1..=`[`MAX_FACT_POLL_LIMIT`].
pub async fn poll_workgraph_facts(
    service: &WorkGraphService,
    after_seq: Option<i64>,
    limit: usize,
) -> Result<WorkGraphFactPage, WorkGraphError> {
    let limit = limit.clamp(1, MAX_FACT_POLL_LIMIT);
    // realm_id/namespace stay `None`: the service fills its own scoped
    // defaults and then validates them against its grant.
    let events = service
        .events(WorkGraphEventFilter {
            realm_id: None,
            namespace: None,
            all_namespaces: false,
            after_seq,
            limit: Some(limit),
        })
        .await?;
    Ok(project_workgraph_fact_page(&events, after_seq, limit))
}

/// Current ledger frontier for this service's scope, without replaying
/// history.
///
/// Intended for tail startup ("only wake me for what happens from now on").
/// The built-in stores answer this with a single `MAX(seq)`
/// (`meerkat-workgraph/src/store.rs:3394` for SQLite); a custom store that
/// does not override `WorkGraphStore::latest_event_seq` falls back to reading
/// the whole event list, so call it once at startup, not per tick.
///
/// This reads the store directly because the service exposes no frontier
/// query. The filter is built from the service's OWN realm/namespace, and
/// every `WorkGraphService` constructor (`new`, `with_scope`,
/// `with_namespace_grant`) sets `default_realm_id`/`default_namespace` from
/// the same values as `namespace_grant`, so this cannot address a scope the
/// service would have refused. The frontier counts internal execution rows
/// the public page omits, which is harmless: it is only ever used as a "skip
/// everything before now" starting cursor.
///
/// Cost is store-class dependent. The runtime tail calls this only after a
/// subscriber arrives, and only for the built-in stores that override the
/// default implementation: once where it takes its place in the ledger,
/// and, where the store keeps named audiences, once before each poll.
pub async fn latest_workgraph_fact_seq(
    service: &WorkGraphService,
) -> Result<Option<i64>, WorkGraphError> {
    service
        .store()
        .latest_event_seq(WorkGraphEventFilter {
            realm_id: Some(service.default_realm_id().to_string()),
            namespace: Some(service.default_namespace().clone()),
            all_namespaces: false,
            after_seq: None,
            limit: None,
        })
        .await
}

/// Convert a fact wake into the existing unified module-event shape.
///
/// The SSE route deliberately does not add an SSE `id` field and offers no
/// replay-by-id contract. The durable `seq` inside the payload is the only
/// cursor, and even that cursor is useful only with the authoritative pull
/// surface.
pub fn workgraph_fact_event(fact: &WorkGraphFactEnvelope) -> UnifiedEvent {
    UnifiedEvent::Module(ModuleEvent {
        module: WORKGRAPH_EVENT_MODULE.to_string(),
        event_type: WORKGRAPH_FACT_EVENT_TYPE.to_string(),
        payload: serde_json::to_value(fact).unwrap_or_else(|_| {
            json!({
                "seq": fact.seq,
                "projection_error": true,
            })
        }),
    })
}

/// Construct the explicit resynchronization signal used at subscription and
/// after broadcast lag. No state rides this event; clients must pull
/// `meta/workgraph/get`, `/list`, `/ready`, or `/snapshot`.
pub fn workgraph_resync_required_event(reason: &'static str, skipped: Option<u64>) -> UnifiedEvent {
    UnifiedEvent::Module(ModuleEvent {
        module: WORKGRAPH_EVENT_MODULE.to_string(),
        event_type: WORKGRAPH_RESYNC_REQUIRED_EVENT_TYPE.to_string(),
        payload: json!({
            "reason": reason,
            "skipped": skipped,
            "authority": "durable_workgraph_pull",
        }),
    })
}

/// In-process, runtime-owned fan-out for projected WorkGraph module events.
///
/// Lossy on purpose: subscribers that fall behind receive
/// [`broadcast::error::RecvError::Lagged`] and MUST recover by re-reading
/// WorkGraph. `subscribe` notifies the one runtime-owned tail so the idle
/// state can remain entirely store-free.
#[derive(Clone)]
pub struct WorkGraphFactHub {
    tx: broadcast::Sender<UnifiedEvent>,
    subscriber_arrived: Arc<Notify>,
    tail_ready: Arc<Notify>,
    /// The ledger's newest sequence as the tail that feeds this hub last
    /// read it, for the subscribers that read their own facts
    /// ([`Self::subscribe_judged`]). A sequence number and nothing else:
    /// no fact of an item with an audience is held here.
    newest_seq: Arc<watch::Sender<Option<i64>>>,
}

/// The hub's side of a stream that reads its own facts
/// ([`WorkGraphFactHub::subscribe_judged`]).
pub(crate) struct JudgedFactSubscription {
    newest_seq: watch::Receiver<Option<i64>>,
    /// Held and never read: the tail counts its subscribers by the hub's
    /// receivers, and stays idle without one.
    _counted: broadcast::Receiver<UnifiedEvent>,
}

impl JudgedFactSubscription {
    /// Wait until the tail has read a newest sequence of the ledger beyond
    /// `cursor`, and answer that sequence; `None` once the hub is gone.
    ///
    /// Cancellation-safe, and nothing is marked as seen: a caller that is
    /// dropped before it has read its page is answered again on its next
    /// call, for as long as its cursor stands where it stood.
    pub(crate) async fn moved_beyond(&mut self, cursor: Option<i64>) -> Option<i64> {
        let newest = self
            .newest_seq
            .wait_for(|newest| {
                newest.is_some_and(|newest| cursor.is_none_or(|cursor| newest > cursor))
            })
            .await
            .ok()?;
        *newest
    }
}

impl Default for WorkGraphFactHub {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for WorkGraphFactHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkGraphFactHub")
            .field("receiver_count", &self.tx.receiver_count())
            .finish()
    }
}

impl WorkGraphFactHub {
    pub fn new() -> Self {
        Self::with_capacity(WORKGRAPH_FACTS_CHANNEL_CAP)
    }

    /// Construct a hub with an explicit broadcast capacity. Primarily useful
    /// for deterministic lag tests.
    pub fn with_capacity(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(1));
        let (newest_seq, _) = watch::channel(None);
        Self {
            tx,
            subscriber_arrived: Arc::new(Notify::new()),
            tail_ready: Arc::new(Notify::new()),
            newest_seq: Arc::new(newest_seq),
        }
    }

    /// Subscribe to subsequently published module events. Nothing is
    /// replayed. The HTTP route sends `initial_sync` before reading this
    /// receiver.
    pub fn subscribe(&self) -> broadcast::Receiver<UnifiedEvent> {
        let rx = self.tx.subscribe();
        self.subscriber_arrived.notify_one();
        rx
    }

    /// Subscribe as a caller that reads its own facts: the stream of a
    /// signed-in caller on a runtime whose host installed a membership
    /// source. The hub hands such a subscriber nothing. It is told when the
    /// ledger moved ([`JudgedFactSubscription::moved_beyond`]) and then
    /// reads, as itself, what it is given. The tail counts it as a
    /// subscriber, and reads the ledger's newest sequence for it.
    pub(crate) fn subscribe_judged(&self) -> JudgedFactSubscription {
        JudgedFactSubscription {
            newest_seq: self.newest_seq.subscribe(),
            _counted: self.subscribe(),
        }
    }

    /// Whether a subscriber that reads its own facts is listening.
    fn has_judged_subscribers(&self) -> bool {
        self.newest_seq.receiver_count() > 0
    }

    /// Record the ledger's newest sequence as the tail just read it. The
    /// recorded sequence never moves backwards, and the subscribers that
    /// read their own facts are woken only when it moved.
    fn note_newest_seq(&self, newest: Option<i64>) {
        let Some(newest) = newest else {
            return;
        };
        // Whether a subscriber was woken is not this caller's business.
        let _moved = self.newest_seq.send_if_modified(|noted| {
            if noted.is_some_and(|noted| noted >= newest) {
                return false;
            }
            *noted = Some(newest);
            true
        });
    }

    /// Live subscriber count.
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Wait until at least one subscriber exists without reading WorkGraph.
    pub async fn wait_for_subscriber(&self) {
        while self.receiver_count() == 0 {
            self.subscriber_arrived.notified().await;
        }
    }

    /// Wait until the runtime tail has completed cursor discovery and its
    /// first live poll for the current activation. This is a diagnostic/test
    /// barrier only; it grants no synchronization or state authority.
    #[doc(hidden)]
    pub async fn wait_for_tail_ready(&self) {
        self.tail_ready.notified().await;
    }

    fn mark_tail_ready(&self) {
        self.tail_ready.notify_one();
    }

    fn publish(&self, event: UnifiedEvent) -> bool {
        self.receiver_count() > 0 && self.tx.send(event).is_ok()
    }

    /// Publish one fact wake through the module-event contract. Zero
    /// subscribers is the normal idle state and is not an error.
    pub fn publish_fact(&self, fact: &WorkGraphFactEnvelope) -> bool {
        self.publish(workgraph_fact_event(fact))
    }

    /// Publish every fact in `page`, returning how many were accepted by the
    /// channel.
    pub fn publish_page(&self, page: &WorkGraphFactPage) -> usize {
        if self.receiver_count() == 0 {
            return 0;
        }
        page.facts
            .iter()
            .filter(|fact| self.publish_fact(fact))
            .count()
    }
}

/// Backwards-compatible name for the public in-process fact stream.
pub type WorkGraphFactStream = WorkGraphFactHub;

/// Tail behaviour for [`spawn_workgraph_fact_tail`].
#[derive(Debug, Clone, Copy)]
pub struct WorkGraphFactTailOptions {
    /// Delay between polls once the tail is caught up.
    pub poll_interval: Duration,
    /// Per-poll page size, clamped into `1..=`[`MAX_FACT_POLL_LIMIT`].
    pub page_limit: usize,
}

impl Default for WorkGraphFactTailOptions {
    fn default() -> Self {
        Self {
            poll_interval: DEFAULT_FACT_POLL_INTERVAL,
            page_limit: DEFAULT_FACT_POLL_LIMIT,
        }
    }
}

/// Where the tail's cursor stands after one poll: the place the next poll
/// reads on from.
///
/// `page` is what the poll read, and `newest_before` is the newest sequence
/// the ledger held, read just before the poll read its page; `None` where
/// the tail did not read it ([`passes_over_what_it_does_not_send`]).
///
/// A page that did not fill ended at the ledger's end as it stood when the
/// page was read, so the reader was handed every event it is given up to
/// there. The cursor then moves to the later of the page's own last event
/// and `newest_before`: past the events the reader is not given, which the
/// next poll would otherwise read and pass over again, at every poll, for
/// as long as the reader is given nothing newer.
///
/// Nothing the reader is given is skipped by that move, and it rests on one
/// fact about the store: an event with a lower sequence is never committed
/// after one with a higher sequence. Then every event at or below
/// `newest_before` was committed before `newest_before` was read, and so
/// before the page was read, and the page handed over each of them that the
/// reader is given. The two built-in stores guarantee it. The memory store
/// gives a sequence out and records the event under its one write guard.
/// The SQLite store's sequence is the event table's AUTOINCREMENT key,
/// given out by the insert inside the write transaction, and SQLite admits
/// one write transaction at a time on a database file, in whatever process:
/// a transaction that took a lower sequence has committed or rolled back
/// before another can take a higher one. No write of either store sets a
/// sequence by hand or changes one. A custom store promises none of this,
/// which is why the tail reads no newest sequence for it and it keeps the
/// page's own cursor, and not only because its newest-sequence read can be
/// a scan.
///
/// A full page moves the cursor to its own last event and no further, as
/// it always did: more that the reader is given may lie between that event
/// and `newest_before`, and the next poll reads on from the page. Do not
/// fold the two cases into one.
///
/// The cursor is the reader's own. It is never sent, logged or published:
/// the sequences a caller sees are those of the facts it is sent.
///
/// A stream that reads its own facts moves its cursor by the same rule,
/// with the newest sequence the tail recorded before the stream read its
/// page.
pub(crate) fn cursor_after_poll(
    page: &WorkGraphFactPage,
    newest_before: Option<i64>,
) -> Option<i64> {
    if page.more_may_be_pending {
        return page.next_after_seq;
    }
    match (page.next_after_seq, newest_before) {
        (Some(last), Some(newest)) => Some(last.max(newest)),
        (None, newest) => newest,
        (last, None) => last,
    }
}

/// Whether the tail's polls move their cursor past the events they do not
/// send ([`cursor_after_poll`]): on the two built-in stores, where the
/// store keeps named audiences or could not say whether it does. Only then
/// is the tail's reader judged, and only a judged read passes over events.
/// A store that keeps no audiences is read as it always was: no newest
/// sequence is read for it between polls.
///
/// The kind is the store's own word, as it is where the tail takes its
/// place in the ledger. A store that wraps a built-in store answers that
/// store's kind and hands its writes on, so the order holds for it. A
/// host's own store answers `Custom` and keeps the page's own cursor.
///
/// Asked once for each activation of the tail, where it takes its place in
/// the ledger. A host opts a store into named audiences once and before it
/// serves; a tail that was active across the opt-in keeps the page's own
/// cursor until its next activation, which is correct and costs the read
/// this spares.
fn passes_over_what_it_does_not_send(service: &WorkGraphService) -> bool {
    matches!(
        service.store().kind(),
        WorkGraphStoreKind::Memory | WorkGraphStoreKind::Sqlite
    ) && !matches!(
        service.store().audience_keeping(),
        meerkat::WorkGraphAudienceKeeping::NotKept
    )
}

/// Spawn the cursor tail that feeds `hub`.
///
/// The unified runtime creates exactly one when WorkGraph is configured and
/// owns the returned task through shutdown. The tail remains in a notified
/// no-read idle state until a subscriber arrives.
///
/// The tail reads as a caller of no audience, whatever the reach of
/// `service`: the hub holds the facts of the items that have no audience,
/// and no fact of an item that is confidential to a named audience. A hub
/// hands every fact it holds to every subscriber, and a router over one is
/// handed nothing to judge its caller by, so what a caller of no audience
/// may not be handed is not put into it. On a store that keeps no audiences
/// every item is such an item, and the tail reads what it always read.
///
/// On the memory and SQLite stores, where the store keeps audiences, the
/// tail does not read again at each poll the events it does not send: it
/// reads the ledger's newest sequence before each poll and continues from
/// there after a page that did not fill. Its place in the ledger is its
/// own and is never sent, logged or published. On a custom store that
/// keeps audiences each poll still reads from the last event it sent, so
/// its read grows with the events written since that the tail does not
/// send.
///
/// A subscriber that reads its own facts (the stream of a signed-in caller
/// on a runtime whose host installed a membership source, which this crate
/// alone can make) is handed nothing by this tail.
/// While one is listening on a built-in store, the tail reads the ledger's
/// newest sequence before each poll, also where its own cursor has no use
/// for it, and records it in the hub: that sequence is all such a
/// subscriber takes from the tail.
///
/// Every failure is logged and retried. A poll error must not take down a
/// host: no correctness depends on the accelerant arriving.
pub fn spawn_workgraph_fact_tail(
    service: WorkGraphService,
    hub: WorkGraphFactHub,
    options: WorkGraphFactTailOptions,
) -> tokio::task::JoinHandle<()> {
    let service =
        service.with_audience_grant(meerkat::WorkGraphAudienceGrant::outside_every_audience());
    tokio::spawn(async move {
        loop {
            // The idle state is an actual state, not a periodic emptiness
            // check: it performs zero page reads and zero frontier reads.
            hub.wait_for_subscriber().await;

            // A fresh subscriber has already been told to resynchronize. Set
            // the live cursor at the durable frontier so historical facts are
            // not replayed as if they were newly observed. Meta's supported
            // Memory and SQLite stores override `latest_event_seq` with a
            // non-materializing read. Custom stores cannot prove that bound,
            // so their discovery uses bounded public pages and discards them.
            let mut after_seq = match service.store().kind() {
                WorkGraphStoreKind::Memory | WorkGraphStoreKind::Sqlite => {
                    match latest_workgraph_fact_seq(&service).await {
                        Ok(seq) => seq,
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                "workgraph fact tail could not discover the ledger frontier",
                            );
                            None
                        }
                    }
                }
                WorkGraphStoreKind::Disabled => None,
                WorkGraphStoreKind::Custom => {
                    let mut cursor = None;
                    while hub.receiver_count() > 0 {
                        match poll_workgraph_facts(&service, cursor, options.page_limit).await {
                            Ok(page) => {
                                cursor = page.next_after_seq;
                                if !page.more_may_be_pending {
                                    break;
                                }
                            }
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    "workgraph fact tail custom-store cursor discovery failed",
                                );
                                break;
                            }
                        }
                        // Cursor discovery is bounded to one page per
                        // scheduled interval. It never becomes a hot
                        // full-history scan.
                        tokio::time::sleep(options.poll_interval).await;
                    }
                    cursor
                }
            };

            // If every subscriber disappeared during discovery, return to the
            // no-read idle state before touching the store again.
            if hub.receiver_count() == 0 {
                continue;
            }

            let passes_over_unsent = passes_over_what_it_does_not_send(&service);
            // A built-in store answers its newest sequence without reading
            // its events; a host's own store may answer it by a scan, so it
            // is never read there between polls, whoever listens.
            let built_in_store = matches!(
                service.store().kind(),
                WorkGraphStoreKind::Memory | WorkGraphStoreKind::Sqlite
            );
            let mut first_live_poll_pending = true;
            loop {
                if hub.receiver_count() == 0 {
                    break;
                }
                let first_live_poll = first_live_poll_pending;
                let polled_after_seq = after_seq;
                // Read before the page, never after it: an event committed
                // between the two reads is above this sequence, so the
                // cursor cannot move past it unread.
                //
                // The same reading tells the subscribers that read their
                // own facts that the ledger moved. Where one is listening
                // it is read for them, also on a store whose tail has no
                // use for it; the tail's own cursor still takes it only
                // where the tail passes over what it does not send.
                let reads_newest =
                    passes_over_unsent || (built_in_store && hub.has_judged_subscribers());
                let newest_read = if reads_newest {
                    match latest_workgraph_fact_seq(&service).await {
                        Ok(seq) => seq,
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                "workgraph fact tail could not read the ledger's newest sequence; \
                                 this poll keeps the cursor of its own page",
                            );
                            None
                        }
                    }
                } else {
                    None
                };
                hub.note_newest_seq(newest_read);
                let newest_before = if passes_over_unsent {
                    newest_read
                } else {
                    None
                };
                match poll_workgraph_facts(&service, after_seq, options.page_limit).await {
                    Ok(page) => {
                        if page.events_without_seq > 0 {
                            tracing::warn!(
                                events_without_seq = page.events_without_seq,
                                "workgraph store returned events with no ledger sequence; \
                                 their facts were not projected",
                            );
                        }
                        hub.publish_page(&page);
                        let cursor_advanced = page.next_after_seq != polled_after_seq;
                        after_seq = cursor_after_poll(&page, newest_before);
                        // Fast-drain a backlog ONLY when the cursor actually
                        // moved. Fullness alone is never progress authority.
                        if page.more_may_be_pending && cursor_advanced {
                            tokio::task::yield_now().await;
                            continue;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            "workgraph fact poll failed; retrying after the poll interval",
                        );
                    }
                }
                if first_live_poll {
                    hub.mark_tail_ready();
                    first_live_poll_pending = false;
                }
                tokio::time::sleep(options.poll_interval).await;
            }
        }
    })
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use meerkat::WorkGraphEventKind;

    fn item_id(value: &str) -> WorkItemId {
        WorkItemId::new(value).expect("valid work item id")
    }

    fn ready_fact(id: &str, revision: u64) -> WorkGraphFact {
        WorkGraphFact::ItemReady {
            item_id: item_id(id),
            item_revision: revision,
        }
    }

    fn event(seq: Option<i64>, id: &str, facts: Vec<WorkGraphFact>) -> WorkGraphEvent {
        let mut event = WorkGraphEvent::item(
            "realm".to_string(),
            WorkNamespace::default(),
            item_id(id),
            WorkGraphEventKind::Updated,
            chrono::Utc::now(),
            serde_json::Value::Null,
        );
        event.seq = seq;
        event.facts = facts;
        event
    }

    #[test]
    fn fact_envelope_carries_identifiers_only() {
        let envelope = WorkGraphFactEnvelope {
            seq: 7,
            realm_id: "realm".to_string(),
            namespace: WorkNamespace::default(),
            item_id: Some(item_id("work_a")),
            fact: ready_fact("work_a", 3),
        };
        let value = serde_json::to_value(&envelope).expect("envelope serializes");
        let object = value.as_object().expect("envelope is a JSON object");
        // Positive control: the projection ran and the fact IS on the wire.
        assert!(object.contains_key("fact"), "fact must be projected");
        let mut keys = object.keys().map(String::as_str).collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(keys, ["fact", "item_id", "namespace", "realm_id", "seq"]);
        // Negative assertion: no authoritative item state ever rides a wake
        // accelerant. Consumers must read WorkGraph back for state.
        for forbidden in [
            "item", "status", "owner", "claim", "evidence", "payload", "title", "revision",
        ] {
            assert!(
                !object.contains_key(forbidden),
                "'{forbidden}' would let a consumer treat the accelerant as authority",
            );
        }
    }

    #[test]
    fn projection_emits_one_envelope_per_fact_and_advances_the_cursor() {
        let events = vec![
            event(Some(4), "work_a", vec![ready_fact("work_a", 1)]),
            event(
                Some(9),
                "work_b",
                vec![ready_fact("work_b", 2), ready_fact("work_parent", 5)],
            ),
        ];
        let page = project_workgraph_fact_page(&events, Some(1), 64);
        assert_eq!(page.facts.len(), 3);
        assert_eq!(page.next_after_seq, Some(9));
        assert!(!page.more_may_be_pending);
        assert_eq!(page.events_without_seq, 0);
        assert_eq!(page.facts[0].seq, 4);
        assert_eq!(page.facts[2].seq, 9);
        // The recording event's subject is preserved even when the fact names
        // a different item.
        assert_eq!(page.facts[2].item_id, Some(item_id("work_b")));
    }

    #[test]
    fn events_without_facts_still_advance_the_cursor() {
        let events = vec![event(Some(11), "work_a", Vec::new())];
        let page = project_workgraph_fact_page(&events, Some(2), 64);
        assert!(page.is_empty());
        assert_eq!(page.next_after_seq, Some(11));
    }

    #[test]
    fn seq_less_events_never_emit_and_never_stall_a_live_cursor() {
        let events = vec![
            event(None, "work_a", vec![ready_fact("work_a", 1)]),
            event(Some(6), "work_b", vec![ready_fact("work_b", 1)]),
        ];
        let page = project_workgraph_fact_page(&events, Some(3), 64);
        assert_eq!(page.events_without_seq, 1);
        assert_eq!(page.facts.len(), 1, "the seq-less fact must not be emitted");
        assert_eq!(page.facts[0].seq, 6);
        assert_eq!(page.next_after_seq, Some(6));
    }

    #[test]
    fn a_page_of_only_seq_less_events_preserves_the_incoming_cursor() {
        let events = vec![event(None, "work_a", vec![ready_fact("work_a", 1)])];
        let page = project_workgraph_fact_page(&events, Some(3), 64);
        assert!(page.is_empty());
        assert_eq!(
            page.next_after_seq,
            Some(3),
            "an unsequenced page must never rewind the cursor",
        );
    }

    #[test]
    fn the_cursor_never_moves_backwards() {
        let events = vec![event(Some(2), "work_a", vec![ready_fact("work_a", 1)])];
        let page = project_workgraph_fact_page(&events, Some(40), 64);
        assert_eq!(page.next_after_seq, Some(40));
    }

    #[test]
    fn a_full_page_reports_that_more_may_be_pending() {
        let events = vec![
            event(Some(1), "work_a", Vec::new()),
            event(Some(2), "work_b", Vec::new()),
        ];
        assert!(project_workgraph_fact_page(&events, None, 2).more_may_be_pending);
        assert!(!project_workgraph_fact_page(&events, None, 3).more_may_be_pending);
        // A zero limit is not a "everything is pending" signal.
        assert!(!project_workgraph_fact_page(&[], None, 0).more_may_be_pending);
    }

    /// The tail's fast-drain condition. `more_may_be_pending` is a fullness
    /// fact, NOT a progress fact - and a full page of seq-less rows produces
    /// fullness with zero progress. `spawn_workgraph_fact_tail` must
    /// therefore require BOTH before it skips the interval sleep; requiring
    /// fullness alone re-issues a byte-identical read forever.
    #[test]
    fn a_full_page_of_seq_less_rows_reports_fullness_without_progress() {
        let events = vec![
            event(None, "work_a", vec![ready_fact("work_a", 1)]),
            event(None, "work_b", vec![ready_fact("work_b", 1)]),
        ];
        let page = project_workgraph_fact_page(&events, Some(12), 2);
        assert!(page.more_may_be_pending, "a filled page reports fullness");
        assert_eq!(
            page.next_after_seq,
            Some(12),
            "no sequenced row was observed, so the cursor cannot have moved",
        );
        assert_eq!(page.events_without_seq, 2);
        assert!(page.is_empty());

        // Positive control: the same full page WITH sequences does advance,
        // so the assertion above is about the seq-less rows and not about
        // `project_workgraph_fact_page` never advancing at all.
        let sequenced = vec![
            event(Some(13), "work_a", vec![ready_fact("work_a", 1)]),
            event(Some(14), "work_b", vec![ready_fact("work_b", 1)]),
        ];
        let progressed = project_workgraph_fact_page(&sequenced, Some(12), 2);
        assert!(progressed.more_may_be_pending);
        assert_eq!(progressed.next_after_seq, Some(14));
    }

    /// Where the tail's cursor stands after a poll, by the page it read and
    /// the newest sequence the ledger held just before.
    ///
    /// A page that did not fill ended at the ledger's end, so the cursor
    /// moves to the later of the page's last event and that newest
    /// sequence: past what the reader was not given. A full page moves it
    /// to the page's own last event and no further, whatever the newest
    /// sequence is, because more that the reader is given may lie in
    /// between. Without a newest sequence the cursor is the page's own, as
    /// it always was.
    #[test]
    fn the_cursor_after_a_poll_passes_what_was_not_given_only_behind_a_page_that_did_not_fill() {
        let given = vec![event(Some(13), "work_a", vec![ready_fact("work_a", 1)])];
        let not_full = |after: Option<i64>| project_workgraph_fact_page(&given, after, 64);

        // The ledger's newest event is past the page's last: the reader was
        // not given the events in between, and the cursor passes them.
        assert_eq!(cursor_after_poll(&not_full(Some(12)), Some(40)), Some(40));
        // The page read an event committed after the newest sequence was
        // read: the cursor is the page's, never behind what was handed on.
        assert_eq!(cursor_after_poll(&not_full(Some(12)), Some(12)), Some(13));
        // A page that handed nothing on, from a cursor of its own or none.
        let nothing = |after: Option<i64>| project_workgraph_fact_page(&[], after, 64);
        assert_eq!(cursor_after_poll(&nothing(Some(12)), Some(40)), Some(40));
        assert_eq!(cursor_after_poll(&nothing(None), Some(40)), Some(40));
        assert_eq!(cursor_after_poll(&nothing(None), None), None);
        // No newest sequence was read: the page's own cursor, as before.
        assert_eq!(cursor_after_poll(&not_full(Some(12)), None), Some(13));
        assert_eq!(cursor_after_poll(&nothing(Some(12)), None), Some(12));

        // A full page: its own last event, and not the newest sequence.
        let full = project_workgraph_fact_page(&given, Some(12), 1);
        assert!(full.more_may_be_pending);
        assert_eq!(cursor_after_poll(&full, Some(40)), Some(13));
        assert_eq!(cursor_after_poll(&full, None), Some(13));
    }

    #[tokio::test]
    async fn publishing_without_subscribers_is_not_an_error() {
        let stream = WorkGraphFactStream::new();
        let page = project_workgraph_fact_page(
            &[event(Some(1), "work_a", vec![ready_fact("work_a", 1)])],
            None,
            64,
        );
        assert_eq!(stream.receiver_count(), 0);
        assert_eq!(stream.publish_page(&page), 0);
    }

    #[test]
    fn idle_hub_waits_for_notification_instead_of_scheduling_a_poll() {
        let hub = WorkGraphFactHub::new();
        assert_eq!(hub.receiver_count(), 0);
        assert!(
            hub.wait_for_subscriber().now_or_never().is_none(),
            "zero-subscriber state must remain pending until subscribe notifies it",
        );
    }

    #[tokio::test]
    async fn subscribers_receive_projected_facts() {
        let stream = WorkGraphFactStream::new();
        let mut rx = stream.subscribe();
        let page = project_workgraph_fact_page(
            &[event(Some(5), "work_a", vec![ready_fact("work_a", 2)])],
            None,
            64,
        );
        assert_eq!(stream.publish_page(&page), 1);
        let event = rx.try_recv().expect("published fact is delivered");
        let UnifiedEvent::Module(module) = event else {
            panic!("fact hub emitted a non-module event");
        };
        assert_eq!(module.module, WORKGRAPH_EVENT_MODULE);
        assert_eq!(module.event_type, WORKGRAPH_FACT_EVENT_TYPE);
        assert_eq!(module.payload["seq"], 5);
        assert_eq!(
            module.payload["fact"],
            serde_json::to_value(ready_fact("work_a", 2)).expect("fact JSON"),
        );
    }

    #[test]
    fn tail_defaults_stay_inside_the_upstream_collection_ceiling() {
        let options = WorkGraphFactTailOptions::default();
        assert!(options.page_limit <= MAX_FACT_POLL_LIMIT);
        // Both operands are consts, so this is a compile-time fact rather
        // than a runtime observation - `const {}` makes a future edit that
        // raises the default above the ceiling fail to BUILD rather than
        // fail this test.
        const { assert!(DEFAULT_FACT_POLL_LIMIT <= MAX_FACT_POLL_LIMIT) };
        assert!(!options.poll_interval.is_zero());
    }

    /// A subscriber that reads its own facts is handed nothing by the hub.
    /// The tail counts it as a subscriber, and what it is told is that the
    /// ledger moved beyond its place, with the newest sequence the tail
    /// read: a sequence that never moves backwards.
    #[tokio::test]
    async fn a_subscriber_that_reads_its_own_facts_is_told_that_the_ledger_moved_and_nothing_else()
    {
        let hub = WorkGraphFactHub::new();
        assert!(!hub.has_judged_subscribers());
        let mut own = hub.subscribe_judged();
        assert_eq!(
            hub.receiver_count(),
            1,
            "the tail counts it as a subscriber"
        );
        assert!(hub.has_judged_subscribers());

        // Nothing read yet: it waits, wherever it stands.
        assert!(own.moved_beyond(None).now_or_never().is_none());
        assert!(own.moved_beyond(Some(3)).now_or_never().is_none());

        hub.note_newest_seq(Some(7));
        assert_eq!(own.moved_beyond(None).now_or_never(), Some(Some(7)));
        assert_eq!(own.moved_beyond(Some(3)).now_or_never(), Some(Some(7)));
        // Nothing is marked as seen: the same answer until its place moves.
        assert_eq!(own.moved_beyond(Some(3)).now_or_never(), Some(Some(7)));
        assert!(
            own.moved_beyond(Some(7)).now_or_never().is_none(),
            "the ledger did not move beyond its place"
        );

        // The recorded sequence never moves backwards, and a reading that
        // names no sequence changes nothing.
        hub.note_newest_seq(Some(5));
        hub.note_newest_seq(None);
        assert_eq!(own.moved_beyond(Some(3)).now_or_never(), Some(Some(7)));
        assert!(own.moved_beyond(Some(7)).now_or_never().is_none());
        hub.note_newest_seq(Some(9));
        assert_eq!(own.moved_beyond(Some(7)).now_or_never(), Some(Some(9)));

        // What the hub publishes is not what such a subscriber reads: its
        // receiver is held and never read, and a published fact does not
        // move the recorded sequence.
        let page = project_workgraph_fact_page(
            &[event(Some(10), "work_a", vec![ready_fact("work_a", 1)])],
            None,
            64,
        );
        assert_eq!(hub.publish_page(&page), 1);
        assert!(own.moved_beyond(Some(9)).now_or_never().is_none());

        drop(own);
        assert_eq!(hub.receiver_count(), 0);
        assert!(!hub.has_judged_subscribers());
    }

    /// Once the hub is gone, a subscriber that reads its own facts is told
    /// so: its stream ends as a hub's subscriber's does.
    #[tokio::test]
    async fn a_subscriber_that_reads_its_own_facts_ends_with_its_hub() {
        let hub = WorkGraphFactHub::new();
        let mut own = hub.subscribe_judged();
        drop(hub);
        assert_eq!(own.moved_beyond(None).await, None);
    }
}
