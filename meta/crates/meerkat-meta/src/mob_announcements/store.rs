//! The mob announcement store contract.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::declarations::{
    DeclarationRecordKind, DeclarationRefusal, DeclarationStatus, Declarations, PutRoleTemplate,
    RoleTemplate,
};

use super::availability::SuspendMarker;
use super::escalations::{
    Escalation, EscalationEvent, EscalationNotice, EscalationNoticePage, EscalationPass,
    EscalationSubject, MemberRead, StatusCounts,
};
use super::handling::{BatchHandling, HandlingRead};
use super::sources::{
    AdvanceSource, AnnouncementSource, AuditQuery, AuditRow, MemberFacts, PutSource,
    RecordSourceFailure, RosterFacts, SourceAdvance, SourceChange, SourceQuery, SourceStream,
    UnhandledPolicy,
};
use super::types::{
    AnnounceOutcome, AnnounceRequest, Announcement, AnnouncementStoreError, Batch, BatchEvent,
    BatchId, BatchItem, BatchPosition, BatchQuery, BatchVersion, ChildMemberLimits, CommittedBatch,
    ExpiryReport, Member, MemberBacklog, MemberRouteRecord, MobId, MobLineage, OperationId,
    PruneReport, PutSubscription, Result, SealingPolicy, SourceId, SourceKey, Subscription,
    SubscriptionChange, SubscriptionChangeOutcome, SubscriptionEnd, SubscriptionId,
    SubscriptionState, Topic,
};

/// Durable mob announcements, member subscriptions and delivery batches.
///
/// Every method is one atomic transaction. In particular:
///
/// - `announce` commits the announcement and its capture for every matching
///   subscription together, so a committed announcement is never missing an
///   owed announcement it should have produced, and nothing is captured for
///   an announcement that did not commit.
/// - `seal_batch` re-checks the sealing policy and binds the batch's exact
///   items and immutable body in the same transaction.
/// - `announce` refuses an announcement whose rendering, JSON-encoded,
///   exceeds [`super::types::MAX_ITEM_WIRE_BYTES`], so any one announcement
///   fits a batch for a member on a peer gateway.
/// - `advance_batch` commits the generated plan against
///   the state the caller observed, and settles or moves the batch's owed
///   announcements in the same transaction.
///
/// Mutations of subscriptions and sources carry an operation id: a replay
/// with the same request returns the original result, and the same id with
/// another request is refused. Implementations must keep those receipts at
/// least as long as the retention window.
///
/// The source methods have default bodies that refuse, so a store written
/// before sources existed still compiles and says it keeps none.
#[async_trait]
pub trait AnnouncementStore: Send + Sync {
    async fn announce(&self, request: AnnounceRequest, now_ms: u64) -> Result<AnnounceOutcome>;

    async fn announcement(
        &self,
        mob_id: &MobId,
        source_key: &SourceKey,
    ) -> Result<Option<Announcement>>;

    /// Put a subscription: make it, or change the one its id names. What
    /// another member announced is not judged by this form: where an
    /// earlier start replays it, a store that judges readers
    /// ([`Self::judges_readers`]) owes it to the subscription, and
    /// [`Self::seal_batch_with_roster`] judges it.
    async fn put_subscription(
        &self,
        operation: &OperationId,
        request: PutSubscription,
        now_ms: u64,
    ) -> Result<Subscription>;

    async fn change_subscription(
        &self,
        operation: &OperationId,
        id: &SubscriptionId,
        expected_revision: u64,
        change: SubscriptionChange,
        now_ms: u64,
    ) -> Result<SubscriptionChangeOutcome>;

    /// A failed read is an error. A previously installed subscription
    /// may be reported absent only after confirmed retirement and pruning.
    /// The installation mark survives physical removal. A reconciler can
    /// then distinguish that absence from an unfulfilled request.
    async fn subscription(&self, id: &SubscriptionId) -> Result<Option<Subscription>>;

    /// End every live subscription of `member` for `end`, a final fact the
    /// caller read from the member's owner: each is marked ended at a new
    /// revision, what it captured and no batch holds settles, and its
    /// sealed batches nothing else wants are cancelled. Returns the ended
    /// subscriptions.
    async fn end_member(
        &self,
        member: &Member,
        end: SubscriptionEnd,
        now_ms: u64,
    ) -> Result<Vec<SubscriptionId>>;

    /// The mobs live subscriptions name, and the mobs whose announcement
    /// log is not marked ended: every mob whose destruction matters here.
    async fn known_mobs(&self) -> Result<BTreeSet<MobId>>;

    /// Drop destroyed mobs from every live subscription that names them, at
    /// a new revision. What was captured from them stays owed. A
    /// subscription left with no mob ends ([`SubscriptionEnd::MobsEnded`]).
    /// Their announcement logs are marked ended, so retention can remove
    /// them once nothing refers to them. Returns the changed subscriptions.
    async fn drop_ended_mobs(
        &self,
        ended: &BTreeSet<MobId>,
        now_ms: u64,
    ) -> Result<Vec<SubscriptionId>>;

    /// Release what a mob of the id `mob_id` left here: a mob is about to
    /// be created under that id, and none of it is the new mob's.
    ///
    /// - Its announcements go, with what each source item's announcement
    ///   was: no read by source key answers one, a key is free again, and
    ///   nothing of them is replayed. The log keeps its head, so the new
    ///   mob's first announcement takes the next sequence and no capture of
    ///   it meets a row of an earlier one.
    /// - What a subscriber still awaited of them is told, not delivered: a
    ///   sealed batch that holds one is cancelled and what else it held is
    ///   owed again, and each such announcement is a gap line of its member
    ///   ([`super::types::GapReason::NotRetained`]), but for an item held
    ///   from its member, of which the member learns nothing. A batch the
    ///   native owner may hold carries its own body and settles as it does.
    /// - The mob leaves every live subscription that names it, as a
    ///   destroyed mob does ([`Self::drop_ended_mobs`]).
    /// - Its sources end, their topics and streams are free, and what was
    ///   counted about them goes; a declared one is no longer marked, so the
    ///   declarations start it again for the mob that stands under the id.
    /// - The subscriptions of its members end
    ///   ([`SubscriptionEnd::MemberMobEnded`]), and their kept routes,
    ///   markers and gap lines go.
    /// - The role templates of its roles are cancelled and no longer marked,
    ///   and keep no child: a child of such a template is a subscription of
    ///   a member of the mob and ends with it. The mob leaves the mobs every
    ///   other template captures from, and a template left with none is
    ///   cancelled with its children.
    /// - Its lineage record ends.
    ///
    /// Asked again, it changes nothing. A store that cannot do it refuses,
    /// and the caller then refuses the create.
    async fn release_mob(&self, mob_id: &MobId, now_ms: u64) -> Result<MobRelease> {
        let _ = (mob_id, now_ms);
        Err(no_release())
    }

    async fn subscriptions(
        &self,
        member: Option<&Member>,
        after: Option<&SubscriptionId>,
        limit: usize,
    ) -> Result<Vec<Subscription>>;

    /// The live lineage records: at most one per mob, for the incarnation
    /// hosted when it was derived.
    async fn lineage(&self) -> Result<Vec<MobLineage>>;

    /// The member's kept route: the route of its first subscription, kept
    /// while it has subscriptions or batches. A put whose route differs is
    /// refused with
    /// [`RouteKept`](super::types::AnnouncementStoreError::RouteKept).
    async fn member_route(&self, member: &Member) -> Result<Option<MemberRouteRecord>>;

    /// End every live subscription of the member, as [`Self::end_member`]
    /// does, and drop its kept route in the same transaction: the mob it
    /// was kept for is gone or was created again. Batches keep the route
    /// they were sealed with.
    async fn unbind_member_route(
        &self,
        member: &Member,
        end: SubscriptionEnd,
        now_ms: u64,
    ) -> Result<Vec<SubscriptionId>>;

    /// Members kept on the route to mobs members created, with their kept
    /// routes.
    async fn child_member_routes(&self) -> Result<Vec<(Member, MemberRouteRecord)>>;

    /// End the member's live subscriptions made before `cursor` of its own
    /// mob's event log, as [`Self::end_member`] ends them.
    async fn end_member_before(
        &self,
        member: &Member,
        cursor: u64,
        end: SubscriptionEnd,
        now_ms: u64,
    ) -> Result<Vec<SubscriptionId>>;

    /// Where the next check of the member's own mob log starts: after the
    /// earliest cursor a live subscription of the member was made at, or
    /// after the cursor a check already read through, whichever is later.
    /// `None` when no live subscription of the member records a cursor.
    async fn member_mob_check_from(&self, member: &Member) -> Result<Option<u64>>;

    /// Record that the member's own mob neither completed nor reset after
    /// [`Self::member_mob_check_from`] through `through`. Only ever
    /// advances.
    async fn record_member_mob_check(&self, member: &Member, through: u64) -> Result<()>;

    /// Record a derived lineage. A live record of the same mob and
    /// incarnation stays as it is: a relation is derived once. A live
    /// record of another incarnation ends first. Returns whether a record
    /// was written.
    async fn record_lineage(&self, lineage: &MobLineage, now_ms: u64) -> Result<bool>;

    /// End the live lineage records of `mobs`: they are no longer hosted.
    async fn end_lineage(&self, mobs: &BTreeSet<MobId>, now_ms: u64) -> Result<()>;

    /// Members with deliverable announcements and no unsettled batch,
    /// oldest first. A member whose batch is outstanding cannot be sealed
    /// again until that batch settles, so it takes no place in the page.
    async fn backlogs(&self, limit: usize) -> Result<Vec<MemberBacklog>>;

    /// [`Self::backlogs`] as a round at `now_ms` reads them: a member that
    /// awaits the handling of its previous batch cannot be sealed until
    /// that batch's turn ends or the wait's bound passes, so it takes no
    /// place in the page either, and the page reads past it. A store that
    /// keeps no handling has no member waiting.
    async fn backlogs_at(&self, limit: usize, now_ms: u64) -> Result<Vec<MemberBacklog>> {
        let _ = now_ms;
        self.backlogs(limit).await
    }

    /// Seal the member's deliverable backlog into one batch if the policy
    /// says it is due at `now_ms`; `None` when it is not. The batch carries
    /// the member's kept route, read in the same transaction; a member
    /// without one is refused with [`AnnouncementStoreError::RouteNotKept`]
    /// and nothing is sealed, since no route is assumed. A batch on a peer
    /// route also stops where its JSON-encoded body, counted with
    /// [`super::types::header_wire_bound`], would exceed one peer request
    /// ([`super::types::MAX_REMOTE_BODY_WIRE_BYTES`]).
    ///
    /// A store that keeps sources seals here with no roster facts, so a
    /// member is covered by member grants alone: a caller whose sources
    /// grant by role or label uses [`Self::seal_batch_with_facts`].
    ///
    /// What another member announced is not judged by this form: a store
    /// that judges readers ([`Self::judges_readers`]) leaves such an item
    /// owed, in no batch, until [`Self::seal_batch_with_roster`] judges it.
    async fn seal_batch(
        &self,
        member: &Member,
        batch_id: &BatchId,
        policy: &SealingPolicy,
        now_ms: u64,
    ) -> Result<Option<Batch>>;

    /// [`Self::seal_batch`] with the member's roster facts as the owner read
    /// them. A store that keeps sources checks every item it would seal, and
    /// every item it holds, against the member's coverage and routes first:
    /// an item that fails is held, not sealed and not dropped, and a held
    /// item that passes this fresh check is released and sealed. A store
    /// without sources owns no topic and seals as before. What another
    /// member announced is not judged by this form either (see
    /// [`Self::seal_batch`]).
    async fn seal_batch_with_facts(
        &self,
        member: &Member,
        batch_id: &BatchId,
        policy: &SealingPolicy,
        facts: Option<MemberFacts>,
        now_ms: u64,
    ) -> Result<Option<Batch>> {
        let _ = facts;
        self.seal_batch(member, batch_id, policy, now_ms).await
    }

    /// Check the items before preparing a permit for sealed or submitting
    /// batch `id` at version `expected`. For peers the writer checks again
    /// when issuing the permit. Every item is checked against its member's
    /// coverage and routes (`facts`). When all pass, the batch is left as it
    /// is. When one fails and `may_cancel` (nothing native can hold the
    /// batch any more), the batch is cancelled: its failing items are held,
    /// the rest reopen for the member's next batch and its gap lines go to
    /// that batch. Without `may_cancel` (an earlier request to a peer may
    /// still commit) nothing changes and the failure comes back. A store
    /// without sources owns no topic and passes every batch.
    async fn check_before_submission(
        &self,
        id: &BatchId,
        expected: BatchVersion,
        facts: Option<MemberFacts>,
        may_cancel: bool,
        now_ms: u64,
    ) -> Result<SubmissionCheck> {
        let _ = (id, expected, facts, may_cancel, now_ms);
        Ok(SubmissionCheck::Passed)
    }

    /// Members whose held items are due a fresh check: a hold of the
    /// source's current generation, on an active subscription, last checked
    /// at or before `checked_before_ms`; at most `limit` members, the one
    /// checked longest ago first.
    async fn members_with_holds_due(
        &self,
        checked_before_ms: u64,
        limit: usize,
    ) -> Result<Vec<Member>> {
        let _ = (checked_before_ms, limit);
        Ok(Vec::new())
    }

    /// Check `member`'s held items afresh, at most `limit`, the ones checked
    /// longest ago first: one that passes is released and counted; one that
    /// still fails is stamped checked, so the next check reaches the others.
    async fn release_holds(
        &self,
        member: &Member,
        facts: Option<MemberFacts>,
        limit: u32,
        now_ms: u64,
    ) -> Result<()> {
        let _ = (member, facts, limit, now_ms);
        Ok(())
    }

    /// Count, for batch `id` just admitted into its member's session, each
    /// item its member's coverage or routes (`facts`) no longer allow: it was
    /// committed while they did, and reached the member after they stopped.
    async fn audit_delivered_across_revocation(
        &self,
        id: &BatchId,
        facts: Option<MemberFacts>,
        now_ms: u64,
    ) -> Result<()> {
        let _ = (id, facts, now_ms);
        Ok(())
    }

    async fn batch(&self, id: &BatchId) -> Result<Option<Batch>>;

    async fn batches(&self, query: &BatchQuery) -> Result<Vec<Batch>>;

    /// Batches that are sealed, submitting or committed, in (sealed time,
    /// id) order, starting after `after` when it is given.
    async fn unsettled_batches(
        &self,
        after: Option<&BatchPosition>,
        limit: usize,
    ) -> Result<Vec<Batch>>;

    /// The position of the last unsettled batch in that order, if any.
    async fn newest_unsettled_batch(&self) -> Result<Option<BatchPosition>>;

    /// Commit the single generated outcome at the observed version.
    /// Check [`Batch::check_version`], call [`Batch::decide`],
    /// apply its item, gap, late read and handling actions, advance the
    /// revision and save the next state in the same transaction.
    /// A submission is authorized only by the returned commit receipt.
    /// Mark new peer batches with [`Batch::peer_attempts_tracked`] when
    /// sealing. Preserve their issue time when resuming observation.
    /// For both first submission and retry supply the current registrations,
    /// destination route and per-row source permission to [`Batch::decide`]
    /// under this fence. Use the event's roster facts for audience grants.
    /// A paused registration cannot vouch for an active row. If a peer seal
    /// is released, settle rows whose registrations retired and free the
    /// remaining rows for another seal. A retry that returns [`super::AfterCommit::Observe`]
    /// preserves both the outstanding attempt and its issue time.
    async fn advance_batch(
        &self,
        id: &BatchId,
        expected: BatchVersion,
        event: BatchEvent,
        now_ms: u64,
    ) -> Result<CommittedBatch>;

    /// Batches that settled without their delivery being confirmed and
    /// whose next late read is due at `now_ms`, the longest due first. A
    /// batch enters this set when it settles so, and leaves it when
    /// [`Self::record_late_read`] names no next read or retention removes
    /// it. Legacy peer batches without a timer that still satisfy
    /// [`Batch::awaits_late_read`] are due on recovery until a read restores
    /// the timer or settles the observation.
    async fn late_reads_due(&self, now_ms: u64, limit: usize) -> Result<Vec<Batch>>;

    /// Record a late read of a batch that settled without its delivery being
    /// confirmed: the outcome it found, if any, is kept on the batch, which
    /// is otherwise left as it is (its state, and when it settled), and the
    /// next read is due at `next_read_at_ms`, or never when `None`. Any
    /// other batch is refused. Apply [`Batch::note_late_read`] and store
    /// the new version and timer atomically, even for a timer-only change.
    async fn record_late_read(
        &self,
        id: &BatchId,
        expected: BatchVersion,
        late: Option<super::types::LateOutcome>,
        next_read_at_ms: Option<u64>,
    ) -> Result<Batch>;

    /// The handling of batch `id` once it was admitted: what became of its
    /// turn, and what was done about it.
    async fn handling(&self, id: &BatchId) -> Result<Option<BatchHandling>> {
        let _ = id;
        Ok(None)
    }

    /// The handling of each of `ids` that was admitted.
    async fn handlings(&self, ids: Vec<BatchId>) -> Result<BTreeMap<BatchId, BatchHandling>> {
        let _ = ids;
        Ok(BTreeMap::new())
    }

    /// Admitted batches whose next handling read is due at `now_ms`, the
    /// longest due first. A batch enters this set when it is admitted, and
    /// leaves it when [`Self::record_handling`] records a final read or
    /// retention removes it.
    async fn handling_reads_due(&self, now_ms: u64, limit: usize) -> Result<Vec<Batch>> {
        let _ = (now_ms, limit);
        Ok(Vec::new())
    }

    /// When the next handling read is due, if any is.
    async fn next_handling_read(&self) -> Result<Option<u64>> {
        Ok(None)
    }

    /// Commit through [`BatchHandling::decide`] in one transaction. Supply
    /// the item facts to [`super::handling::OutstandingItems::decide`]
    /// inside its callback. Roll back on any read or write failure.
    ///
    /// Record one handling read of the admitted batch `id`. A final read
    /// settles the handling, and one that finds the turn unhandled decides
    /// in the same transaction what happens to each item the batch
    /// delivered: a source item follows its source's
    /// `delivery.on_unhandled`, a plain announcement `plain`. Redeliver owes
    /// the item again for the member's next batch, first, under a notice;
    /// past [`super::handling::MAX_REDELIVERIES`], with hold, or for a cause
    /// a replay could mislead on, the item is held for an operator; report
    /// changes nothing. A read of a final handling changes nothing.
    async fn record_handling(
        &self,
        id: &BatchId,
        read: HandlingRead,
        plain: UnhandledPolicy,
        now_ms: u64,
    ) -> Result<BatchHandling> {
        let _ = (id, read, plain, now_ms);
        Err(no_handling())
    }

    /// The notice a successor carrying `items` on renders: a line for each
    /// item the member is owed again after an unhandled turn.
    async fn redelivery_notice(&self, member: &Member, items: &[BatchItem]) -> Result<String> {
        let _ = (member, items);
        Ok(String::new())
    }

    /// The answer an operator's redelivery of batch `id` recorded under
    /// `operation`, if it was made: a retry answers it without reading
    /// anything else. The same operation id with another request is
    /// refused.
    async fn redeliver_receipt(
        &self,
        operation: &OperationId,
        id: &BatchId,
    ) -> Result<Option<BatchHandling>> {
        let _ = (operation, id);
        Ok(None)
    }

    /// An operator's redelivery of what batch `id` holds after its turn
    /// ended unhandled: each held item is checked afresh for coverage with
    /// the member's roster `facts`, and what passes is owed again for the
    /// member's next batch; what fails waits on coverage. Refused
    /// [`AnnouncementStoreError::NotHeld`] for a batch whose handling is not
    /// unhandled with items held.
    async fn redeliver_held(
        &self,
        operation: &OperationId,
        id: &BatchId,
        facts: Option<MemberFacts>,
        now_ms: u64,
    ) -> Result<BatchHandling> {
        let _ = (operation, id, facts, now_ms);
        Err(no_handling())
    }

    /// An operator's dismissal of what batch `id` holds: each held item
    /// settles as handled by an operator. Refused as
    /// [`Self::redeliver_held`] is.
    async fn dismiss_held(
        &self,
        operation: &OperationId,
        id: &BatchId,
        now_ms: u64,
    ) -> Result<BatchHandling> {
        let _ = (operation, id, now_ms);
        Err(no_handling())
    }

    /// Settle as expired what waited longer than the retention window with
    /// nothing native holding it, at most `limit` of each kind: owed
    /// announcements no batch holds (each once per member), and sealed
    /// batches sealed before the window whose last change is older than
    /// `quiet_ms`. Legacy peer records without proof of exclusive issuance
    /// must resume observation before any settlement. The
    /// member's next batch reports them as gaps. A batch the native owner
    /// may hold is never expired here.
    async fn expire(
        &self,
        now_ms: u64,
        retention_ms: u64,
        quiet_ms: u64,
        limit: usize,
    ) -> Result<ExpiryReport>;

    /// Remove what retention allows, oldest first and at most `limit` of
    /// each kind: announcements that no subscription is still owed and that
    /// are older than the window, across mobs, each mob stopping at its
    /// first announcement that is not (so its retained history never has
    /// holes); settled batches no owed announcement still names; old
    /// operation receipts; and cancelled or ended subscriptions that
    /// changed before the window and hold no unsettled batch, with the
    /// member rows nothing refers to and the logs of ended mobs that retain
    /// nothing and that no subscription names; and lineage records that
    /// ended before the window and that no live record names as parent.
    /// [`PruneReport::more`] says whether another pass has work.
    async fn prune(&self, now_ms: u64, retention_ms: u64, limit: usize) -> Result<PruneReport>;

    /// Declare a source, replace its declaration at its revision, or start
    /// its next generation, in one transaction with the claim of every topic
    /// it owns. A source of another live source's principal and scope is
    /// refused ([`AnnouncementStoreError::SourceIdentityTaken`]), and so is
    /// a topic another source owns, live or ended
    /// ([`AnnouncementStoreError::TopicOwned`]).
    async fn put_source(
        &self,
        operation: &OperationId,
        request: PutSource,
        now_ms: u64,
    ) -> Result<AnnouncementSource> {
        let _ = (operation, request, now_ms);
        Err(no_sources())
    }

    /// Pause, resume or end a source at its revision.
    async fn change_source(
        &self,
        operation: &OperationId,
        mob_id: &MobId,
        source_id: &SourceId,
        expected_revision: u64,
        change: SourceChange,
        now_ms: u64,
    ) -> Result<AnnouncementSource> {
        let _ = (
            operation,
            mob_id,
            source_id,
            expected_revision,
            change,
            now_ms,
        );
        Err(no_sources())
    }

    async fn source(
        &self,
        mob_id: &MobId,
        source_id: &SourceId,
    ) -> Result<Option<AnnouncementSource>> {
        let _ = (mob_id, source_id);
        Err(no_sources())
    }

    /// Sources in `(mob_id, source_id)` order.
    async fn sources(&self, query: &SourceQuery) -> Result<Vec<AnnouncementSource>> {
        let _ = query;
        Err(no_sources())
    }

    /// One collector step, in one transaction: the step's receipt, the
    /// fences (state, revision, principal, cursor version), onboarding, each
    /// item announced as the source's (with its captures) or replayed or
    /// recorded as a conflict, at most one gap notice, then the cursor, the
    /// phases and the health. A refusal leaves all of it unchanged; an
    /// onboarding refusal (baseline required, stream not baselined,
    /// backfill bound exceeded) then counts toward the source's failure
    /// streak on its own.
    async fn advance_source(
        &self,
        operation: &OperationId,
        request: AdvanceSource,
        now_ms: u64,
    ) -> Result<SourceAdvance> {
        let _ = (operation, request, now_ms);
        Err(no_sources())
    }

    /// Record a collector's failure, fenced like an advance; the cursor does
    /// not move.
    async fn record_source_failure(
        &self,
        operation: &OperationId,
        request: RecordSourceFailure,
        now_ms: u64,
    ) -> Result<AnnouncementSource> {
        let _ = (operation, request, now_ms);
        Err(no_sources())
    }

    /// The streams the source's current generation onboarded, by name.
    async fn source_streams(
        &self,
        mob_id: &MobId,
        source_id: &SourceId,
    ) -> Result<Vec<SourceStream>> {
        let _ = (mob_id, source_id);
        Err(no_sources())
    }

    /// [`Self::put_subscription`] with the member's roster facts as the owner
    /// read them (`None`: it has none). A topic a source owns admits the
    /// member only if the topic's audience covers it, the member owns no
    /// live conversation on the source's scope, a direct route names the
    /// topic (or the member triages it), and the member would not reach the
    /// source both directly and through a forward. A store that keeps no
    /// sources owns no topic, so its default is the plain put. What another
    /// member announced is not judged by this form either (see
    /// [`Self::put_subscription`]).
    async fn put_subscription_with_facts(
        &self,
        operation: &OperationId,
        request: PutSubscription,
        facts: Option<MemberFacts>,
        now_ms: u64,
    ) -> Result<Subscription> {
        let _ = facts;
        self.put_subscription(operation, request, now_ms).await
    }

    /// Whether this store keeps the rule of who receives a member's
    /// announcement: it judges every capture, every replay of an earlier
    /// start and every seal by the roster facts it is handed (see
    /// [`Self::announce_with_facts`], [`Self::put_subscription_with_roster`]
    /// and [`Self::seal_batch_with_roster`]). The owner gives a store that
    /// does not say so no announcement of a member that is private to a
    /// person, or that its mob's roster does not name, and makes no
    /// subscription there that starts at an earlier frontier. The answer
    /// gates those two calls and not the seal: what such a store holds
    /// already is sealed as that store seals it.
    fn judges_readers(&self) -> bool {
        false
    }

    /// The members whose retained announcements `request` would replay: the
    /// announcers of what its earlier start names, on its topics. None for a
    /// start that replays nothing.
    async fn replay_announcers(&self, request: &PutSubscription) -> Result<BTreeSet<Member>> {
        let _ = request;
        Ok(BTreeSet::new())
    }

    /// [`Self::put_subscription_with_facts`] with the roster facts of the
    /// subscriber and of the members [`Self::replay_announcers`] names, as
    /// the owner read them. An earlier start replays what a member announced
    /// only where the announcer's facts let the subscriber receive it (see
    /// [`Self::announce_with_facts`]), and not where the owner asked about
    /// the announcer and the facts do not name it. What a member announced
    /// that the owner did not ask about ([`RosterFacts::mark_asked`]) is
    /// owed to the subscription and judged at its seal. The facts are the
    /// ones a member is judged by: its roster row with the person the
    /// record of who members are private to holds for it, and that record's
    /// answer for a member that has ended.
    async fn put_subscription_with_roster(
        &self,
        operation: &OperationId,
        request: PutSubscription,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<Subscription> {
        let subscriber = facts.get(&request.member).cloned();
        self.put_subscription_with_facts(operation, request, subscriber, now_ms)
            .await
    }

    /// The members that announced an item `member` is owed and no batch
    /// holds yet.
    async fn owed_announcers(&self, member: &Member) -> Result<BTreeSet<Member>> {
        let _ = member;
        Ok(BTreeSet::new())
    }

    /// [`Self::seal_batch_with_facts`] with the roster facts of the member
    /// and of the members [`Self::owed_announcers`] names, as the owner read
    /// them now. An owed item the member may not receive by its announcer's
    /// facts (see [`Self::announce_with_facts`]) is settled as cancelled and
    /// enters no batch, and so is an item of a member's whose announcer the
    /// owner asked about and the facts do not name, and an item of a member
    /// private to a person for a member the facts do not name. An item
    /// whose announcer the owner did not ask about
    /// ([`RosterFacts::mark_asked`]) stays owed and enters no batch of this
    /// seal: a later seal judges it, so it can be delivered after a newer
    /// item of an announcer the owner asked about.
    async fn seal_batch_with_roster(
        &self,
        member: &Member,
        batch_id: &BatchId,
        policy: &SealingPolicy,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<Option<Batch>> {
        let own = facts.get(member).cloned();
        self.seal_batch_with_facts(member, batch_id, policy, own, now_ms)
            .await
    }

    /// [`Self::announce`] with the roster facts of the members whose
    /// subscriptions take a topic a source owns: on such a topic only a
    /// covered member captures, and each withheld capture is an audit row.
    /// A member the facts do not name is covered by a member grant alone.
    ///
    /// What a member announces is captured as the facts say too: where its
    /// announcer's facts name a person it is private to, by the announcer's
    /// own subscriptions and by those of members whose facts name the same
    /// person, and not by those of members whose facts name another person
    /// or none; a member the facts do not name is owed the item until its
    /// seal judges it. Where the facts do not name its announcer, it is
    /// captured by the announcer's own subscriptions alone. No audit row
    /// counts what is left out. The host's and a source's announcements are
    /// not judged.
    async fn announce_with_facts(
        &self,
        request: AnnounceRequest,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<AnnounceOutcome> {
        let _ = facts;
        self.announce(request, now_ms).await
    }

    /// [`Self::advance_source`] with the roster facts of the source's
    /// subscribers, as for [`Self::announce_with_facts`].
    async fn advance_source_with_facts(
        &self,
        operation: &OperationId,
        request: AdvanceSource,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<SourceAdvance> {
        let _ = facts;
        self.advance_source(operation, request, now_ms).await
    }

    /// The members whose live subscriptions take any of `topics` that a
    /// source owns in `mob_id`.
    async fn owned_topic_subscribers(
        &self,
        mob_id: &MobId,
        topics: &BTreeSet<Topic>,
    ) -> Result<BTreeSet<Member>> {
        let _ = (mob_id, topics);
        Ok(BTreeSet::new())
    }

    /// The members whose live subscriptions take any topic `source_id` owns
    /// in `mob_id`.
    async fn source_subscribers(
        &self,
        mob_id: &MobId,
        source_id: &SourceId,
    ) -> Result<BTreeSet<Member>> {
        let _ = (mob_id, source_id);
        Ok(BTreeSet::new())
    }

    /// Audited refusals and withholdings, in id order.
    async fn audit(&self, query: &AuditQuery) -> Result<Vec<AuditRow>> {
        let _ = query;
        Err(no_sources())
    }

    /// One escalation pass, in one transaction: every source and member
    /// condition raised or resolved, open escalations notified again when
    /// due, events past the retention window pruned, and each new raise or
    /// notification announced on the health topic to its audience, with the
    /// roster `facts` of the topic's subscribers. Answers the events it
    /// wrote.
    async fn escalation_pass(
        &self,
        pass: EscalationPass,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<Vec<EscalationNotice>> {
        let _ = (pass, facts, now_ms);
        Err(no_escalations())
    }

    /// The escalation events after `after`, at most `limit`, and the cursor
    /// to read on from.
    async fn escalation_events(
        &self,
        after: u64,
        limit: usize,
    ) -> Result<(Vec<EscalationEvent>, u64)> {
        let _ = (after, limit);
        Err(no_escalations())
    }

    /// The escalation events after `after`, each with its escalation as it
    /// stands: what the owner pushes to the host.
    async fn escalation_notices(&self, after: u64, limit: usize) -> Result<EscalationNoticePage> {
        let _ = (after, limit);
        Err(no_escalations())
    }

    /// The open escalations, of `subject` when one is named.
    async fn open_escalations(
        &self,
        subject: Option<&EscalationSubject>,
    ) -> Result<Vec<Escalation>> {
        let _ = subject;
        Err(no_escalations())
    }

    /// The cursor of the last escalation event; 0 before any.
    async fn last_escalation_cursor(&self) -> Result<u64> {
        Err(no_escalations())
    }

    /// The member's persisted suspend marker.
    async fn member_marker(&self, member: &Member) -> Result<Option<SuspendMarker>> {
        let _ = member;
        Err(no_escalations())
    }

    /// Persist the member's suspend marker, or remove it with `None`.
    async fn put_member_marker(
        &self,
        member: &Member,
        marker: Option<SuspendMarker>,
        now_ms: u64,
    ) -> Result<()> {
        let _ = (member, marker, now_ms);
        Err(no_escalations())
    }

    /// Every persisted suspend marker.
    async fn member_markers(&self) -> Result<Vec<(Member, SuspendMarker)>> {
        Err(no_escalations())
    }

    /// What members/get reads about `member`.
    async fn member_read(&self, member: &Member) -> Result<MemberRead> {
        let _ = member;
        Err(no_escalations())
    }

    /// What members/list reads: members after `after`, at most `limit`,
    /// only those with an open escalation when `escalated`.
    async fn member_reads(
        &self,
        after: Option<&Member>,
        limit: usize,
        escalated: bool,
    ) -> Result<Vec<MemberRead>> {
        let _ = (after, limit, escalated);
        Err(no_escalations())
    }

    /// The members subscribed to the reserved health topic.
    async fn health_subscribers(&self) -> Result<BTreeSet<Member>> {
        Err(no_escalations())
    }

    /// The live subscriptions a source's audience and routes bind: those
    /// that select one of its topics.
    async fn source_bound_subscriptions(
        &self,
        mob_id: &MobId,
        source_id: &SourceId,
    ) -> Result<u32> {
        let _ = (mob_id, source_id);
        Err(no_sources())
    }

    /// meta/status's mob announcement counts at `now_ms`.
    async fn status_counts(&self, now_ms: u64) -> Result<StatusCounts> {
        let _ = now_ms;
        Err(no_escalations())
    }

    /// [`Self::announce_with_facts`] that first makes, in the same
    /// transaction, a child for each member `roles` admits to a live role
    /// template the announcement matches, and captures for no child whose
    /// member left the role. A store that keeps no templates has no
    /// children, so its default is the plain capture.
    async fn announce_with_roles(
        &self,
        request: AnnounceRequest,
        facts: &RosterFacts,
        roles: &RoleExpansions,
        now_ms: u64,
    ) -> Result<AnnounceOutcome> {
        let _ = roles;
        self.announce_with_facts(request, facts, now_ms).await
    }

    /// [`Self::advance_source_with_facts`] with role templates, as for
    /// [`Self::announce_with_roles`], for each item the step announces.
    async fn advance_source_with_roles(
        &self,
        operation: &OperationId,
        request: AdvanceSource,
        facts: &RosterFacts,
        roles: &RoleExpansions,
        now_ms: u64,
    ) -> Result<SourceAdvance> {
        let _ = roles;
        self.advance_source_with_facts(operation, request, facts, now_ms)
            .await
    }

    /// The live role templates, each with its children and their
    /// subscriptions' states: those whose selector names `mob_id`, or every
    /// one.
    async fn role_templates(&self, mob_id: Option<&MobId>) -> Result<Vec<TemplateChildren>> {
        let _ = mob_id;
        Ok(Vec::new())
    }

    async fn role_template(&self, id: &SubscriptionId) -> Result<Option<RoleTemplate>> {
        let _ = id;
        Ok(None)
    }

    /// The live role templates of `mob_id` that select a topic `source_id`
    /// owns there, its forward topics included: those its advances can
    /// capture for.
    async fn source_role_templates(
        &self,
        mob_id: &MobId,
        source_id: &SourceId,
    ) -> Result<Vec<TemplateChildren>> {
        let _ = (mob_id, source_id);
        Ok(Vec::new())
    }

    /// One role template, whatever its state, with its children and their
    /// subscriptions' states.
    async fn role_template_children(
        &self,
        id: &SubscriptionId,
    ) -> Result<Option<TemplateChildren>> {
        let _ = id;
        Ok(None)
    }

    /// Create a role template, or replace its selector at its revision. On a
    /// replace each live child is admitted again: the owner's verdict on its
    /// member in `children`, then the sources' audiences and routes with
    /// `facts`. A child that passes takes the new selector in place, keeping
    /// what it owes; one that fails is pending with the refusal and captures
    /// nothing. The operator's cancel of a child no longer holds.
    async fn put_role_template(
        &self,
        operation: &OperationId,
        request: PutRoleTemplate,
        children: &RoleExpansion,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<RoleTemplate> {
        let _ = (operation, request, children, facts, now_ms);
        Err(no_templates())
    }

    /// Pause, resume or cancel a role template at its revision, and its
    /// children with it, in one transaction: pause pauses every active
    /// child and stops their capture, resume resumes every paused one, and
    /// cancel cancels every live one as a cancel of a subscription does.
    async fn change_role_template(
        &self,
        operation: &OperationId,
        id: &SubscriptionId,
        expected_revision: u64,
        change: SubscriptionChange,
        now_ms: u64,
    ) -> Result<TemplateChangeOutcome> {
        let _ = (operation, id, expected_revision, change, now_ms);
        Err(no_templates())
    }

    /// Cancel a role template at its revision, and every child it made.
    async fn cancel_role_template(
        &self,
        operation: &OperationId,
        id: &SubscriptionId,
        expected_revision: u64,
        now_ms: u64,
    ) -> Result<RoleTemplate> {
        let _ = (operation, id, expected_revision, now_ms);
        Err(no_templates())
    }

    /// Reconcile role children against the members `roles` resolved now: a
    /// member without a live child gets one (or its refusal); a child whose
    /// member left the role is marked left, and captures nothing more; a
    /// child an operator cancelled, or that ended, is held.
    async fn reconcile_role_children(
        &self,
        roles: &RoleExpansions,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<()> {
        let _ = (roles, facts, now_ms);
        Ok(())
    }

    /// Every role child and the current state of the subscription it
    /// installed, from one read in template and member order. A store
    /// with children must resolve the link at the store boundary.
    async fn role_child_registrations(&self) -> Result<Vec<RoleChildRegistration>> {
        if self.role_children().await?.is_empty() {
            Ok(Vec::new())
        } else {
            Err(AnnouncementStoreError::Storage(
                "this announcement store cannot read role children with their registrations".into(),
            ))
        }
    }

    /// The role links alone, in template and member order. Use this to
    /// look up the member named by a proposal, regardless of occupancy.
    async fn role_children(&self) -> Result<Vec<RoleChild>> {
        Ok(Vec::new())
    }

    /// Read a direct declaration's registration. An independent occupant
    /// or role child returns `SubscriptionIdTaken`, even when the id and
    /// member match. The defaults for this and the two writes below are
    /// for stores where a retained mark cannot outlive its installation
    /// and meet a new occupant. Stores permitting id reuse must implement
    /// all three together.
    async fn subscription_for_declaration(
        &self,
        id: &SubscriptionId,
    ) -> Result<Option<Subscription>> {
        self.subscription(id).await
    }

    /// As [`Self::put_subscription_with_roster`], recording the declaration
    /// as issuer on creation. Recheck the issuer before replacement and
    /// before replay in the same transaction.
    async fn put_declared_subscription(
        &self,
        operation: &OperationId,
        request: PutSubscription,
        facts: &RosterFacts,
        now_ms: u64,
    ) -> Result<Subscription> {
        self.put_subscription_with_roster(operation, request, facts, now_ms)
            .await
    }

    /// Cancel only a declaration's own installation. Recheck the issuer
    /// in the write transaction, including when replaying an operation.
    async fn cancel_declared_subscription(
        &self,
        operation: &OperationId,
        id: &SubscriptionId,
        expected_revision: u64,
        now_ms: u64,
    ) -> Result<()> {
        self.change_subscription(
            operation,
            id,
            expected_revision,
            SubscriptionChange::Cancel,
            now_ms,
        )
        .await?;
        Ok(())
    }

    /// The declarations last applied, if any.
    async fn applied_declarations(&self) -> Result<Option<AppliedDeclarations>> {
        Ok(None)
    }

    /// Record `applied` as the declarations the reconciler follows.
    async fn record_declarations(&self, applied: AppliedDeclarations) -> Result<()> {
        let _ = applied;
        Err(no_templates())
    }

    /// The marks of the records the declarations manage or refer to, in
    /// kind and id order.
    async fn declaration_marks(&self) -> Result<Vec<DeclarationMark>> {
        Ok(Vec::new())
    }

    /// Write a record's mark. A pending mark raises its
    /// `declaration_pending` escalation; any other resolves it.
    async fn put_declaration_mark(&self, mark: DeclarationMark, now_ms: u64) -> Result<()> {
        let _ = (mark, now_ms);
        Err(no_templates())
    }

    /// Remove a record's mark: the declarations no longer name it, and the
    /// reconciler ended or cancelled what it managed.
    async fn remove_declaration_mark(
        &self,
        kind: DeclarationRecordKind,
        id: &str,
        now_ms: u64,
    ) -> Result<()> {
        let _ = (kind, id, now_ms);
        Err(no_templates())
    }

    /// [`Self::backlogs_at`] that reads past the members of `past`: a
    /// member named there takes no place in the page, and the page holds
    /// the members after it. The owner names the members whose last seal
    /// took nothing because the facts of a member that announced to them
    /// could not be read, until it looks at them again. A store that does
    /// not read past them answers [`Self::backlogs_at`].
    async fn backlogs_past(
        &self,
        limit: usize,
        now_ms: u64,
        past: &BTreeSet<Member>,
    ) -> Result<Vec<MemberBacklog>> {
        let _ = past;
        self.backlogs_at(limit, now_ms).await
    }
}

/// What the last check before a submission found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubmissionCheck {
    /// Every item passes.
    Passed,
    /// An item fails, and the batch was left as it is.
    Failed,
    /// An item failed and the batch was cancelled.
    Cancelled(Box<Batch>),
}

/// What [`AnnouncementStore::release_mob`] ended and removed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct MobRelease {
    /// The sources it ended, as they stand now: the schedule of each one's
    /// runner follows its record.
    pub sources: Vec<AnnouncementSource>,
    /// The subscriptions it changed or ended, in id order: those that named
    /// the mob, its members', and the children of the role templates it
    /// cancelled.
    pub subscriptions: Vec<SubscriptionId>,
    /// The role templates it cancelled or changed, in id order.
    pub templates: Vec<SubscriptionId>,
    /// The mob's members whose subscriptions it ended or whose kept route,
    /// marker or gap lines it removed, in key order.
    pub members: Vec<Member>,
    /// How many announcements it removed.
    pub announcements: u64,
}

impl MobRelease {
    /// Whether the release found nothing of the mob to end or remove.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
            && self.subscriptions.is_empty()
            && self.templates.is_empty()
            && self.members.is_empty()
            && self.announcements == 0
    }
}

fn no_release() -> AnnouncementStoreError {
    AnnouncementStoreError::Storage(
        "this announcement store cannot release what a mob left under an id".to_string(),
    )
}

fn no_sources() -> AnnouncementStoreError {
    AnnouncementStoreError::Storage("this announcement store keeps no sources".to_string())
}

fn no_handling() -> AnnouncementStoreError {
    AnnouncementStoreError::Storage("this announcement store keeps no handling".to_string())
}

fn no_escalations() -> AnnouncementStoreError {
    AnnouncementStoreError::Storage("this announcement store keeps no escalations".to_string())
}

fn no_templates() -> AnnouncementStoreError {
    AnnouncementStoreError::Storage(
        "this announcement store keeps no declarations or role templates".to_string(),
    )
}

/// The declarations the reconciler follows: the last applied, at its
/// revision and with its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedDeclarations {
    pub revision: u64,
    pub digest: String,
    pub applied_at_ms: u64,
    pub declarations: Declarations,
}

/// A record the declarations manage, or name and could not make: its
/// declared digest, where it stands and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationMark {
    /// A source or a subscription (a role template is a subscription).
    pub kind: DeclarationRecordKind,
    pub id: String,
    /// The mob of a declared source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_id: Option<MobId>,
    /// Whether the declared subscription is a role template.
    #[serde(default)]
    pub template: bool,
    /// The revision of the declarations that last changed the mark.
    pub revision: u64,
    /// The digest of the declared form the mark was reconciled at.
    pub digest: String,
    pub status: DeclarationStatus,
    /// When the record took this status.
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<DeclarationRefusal>,
    /// Whether the reconciler made the runtime record of this id: only such
    /// a record is ever replaced, ended or cancelled.
    pub managed: bool,
    /// Whether the step after the record's put is still owed: the schedule
    /// service's reconcile of a declared source's runner, or the drop of the
    /// mobs a declared subscription names that ended meanwhile. The
    /// reconciler marks a record it put applied with its step owed, takes
    /// the step, and clears this once the step answers, so a reconcile
    /// stopped in between leaves the record marked and managed, and the next
    /// one takes the step. Absent, as in a mark written before it existed,
    /// nothing is owed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub step_owed: bool,
}

/// Where a role child stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RoleChildStatus {
    /// Made for a member with the role: it captures.
    Applied,
    /// A check refused its member: it captures nothing, and is tried again
    /// at each capture and reconcile.
    Pending,
    /// Its member left the role: it stays active, captures nothing more and
    /// delivers what it owes. A member that regains the role captures again
    /// under the same child.
    Left,
    /// An operator cancelled it, or its member's end ended it: held until
    /// the template changes.
    Suppressed,
}

impl RoleChildStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Pending => "pending",
            Self::Left => "left",
            Self::Suppressed => "suppressed",
        }
    }
}

/// The child a role template made, or tried to make, for one member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleChild {
    pub template_id: SubscriptionId,
    pub member: Member,
    /// `{template id}/{member digest, 16 hex}`.
    pub subscription_id: SubscriptionId,
    pub status: RoleChildStatus,
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<DeclarationRefusal>,
    /// Paused by its template's pause: its template's resume resumes it. A
    /// child an operator paused by itself is never resumed by its template.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused_by_template: bool,
}

/// A role template's change, with its children as they stand after it and
/// the batches that still hold their announcements and have not settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateChangeOutcome {
    pub template: RoleTemplate,
    pub children: Vec<Subscription>,
    pub unresolved_batches: Vec<BatchId>,
}

/// What a subscription verb changed: a subscription, or a role template
/// with its children. Each serializes as its own outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum SubscriptionVerbOutcome {
    Subscription(SubscriptionChangeOutcome),
    Template(TemplateChangeOutcome),
}

/// One link and its installed subscription state. A proposal has no
/// subscription until its template installs it. An independent row
/// occupying the proposed id still gives `None` here.
pub type RoleChildRegistration = (RoleChild, Option<SubscriptionState>);

/// A role template with its children and their registrations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateChildren {
    pub template: RoleTemplate,
    pub children: Vec<RoleChildRegistration>,
}

/// What the owner found for one member that has a template's role now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RoleMember {
    /// It has a child already, live or held: nothing to check. A child
    /// marked left captures again.
    Kept,
    /// It passed the owner's checks: a child may be made for it on this
    /// route (a member of a mob a member created, at that mob's event
    /// cursor).
    Admitted {
        route: MemberRouteRecord,
        member_mob_cursor: Option<u64>,
    },
    /// An owner check refused it: its child is pending with the refusal.
    Refused(DeclarationRefusal),
}

/// The members of one role template, as the owner resolved them against
/// the template's revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleExpansion {
    pub revision: u64,
    pub members: BTreeMap<Member, RoleMember>,
}

/// The role templates the owner resolved, by id. A template whose roster
/// could not be read now is absent: its children stay as they are, and
/// none is made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleExpansions {
    pub templates: BTreeMap<SubscriptionId, RoleExpansion>,
    /// The bounds on subscriptions of members of mobs members created.
    pub child_limits: ChildMemberLimits,
}
