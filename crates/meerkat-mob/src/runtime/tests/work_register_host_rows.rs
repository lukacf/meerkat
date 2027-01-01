//! The responsibility register, host side: what a mob answers about its
//! members' seats and about the decision grants and the successions of its
//! host's record of declared rows ([`crate::MobWorkRegisterHostFacts`]),
//! the table those two answers are read from and its one writer
//! ([`crate::MobWorkDeclaredRowsWriter`]), and the register service a
//! member's build receives.
//!
//! The rows run on a real mob with real members and real seat changes, with
//! the register on the Memory store beside the mob's WorkGraph store. Every
//! register input is made through the service the mob built for the member
//! that makes it, so each is admitted and held on the mob's own answers.
//! The host of the rows ([`DeclaredHost`]) does what a host that serves the
//! register does: it keeps the record of declared rows, runs the declared
//! rows machine over it ([`meerkat::WorkDeclaredRows`]) and hands every
//! image the machine states to the mob's writer. No row writes the mob's
//! table another way: there is none.

use super::*;
use crate::{
    MobWorkDeclaredRowNotInForce, MobWorkDeclaredRowStanding, MobWorkDeclaredRowsWriter,
    MobWorkRegisterHostError, MobWorkRegisterHostFacts, MobWorkSuccessionUses,
};
use meerkat::{
    WorkDecisionGrantAnswer, WorkDecisionScope, WorkDecisionTopic, WorkDeclaration,
    WorkDeclaredContent, WorkDeclaredDeclareAnswer, WorkDeclaredGrant, WorkDeclaredImage,
    WorkDeclaredMobStanding, WorkDeclaredRecord, WorkDeclaredRecordRead, WorkDeclaredReleaseAnswer,
    WorkDeclaredRow, WorkDeclaredRows, WorkDeclaredRowsRefusal, WorkDeclaredSlot,
    WorkDeclaredSpeaking, WorkDeclaredSuccessionBasis, WorkDeclaredUseAnswer,
    WorkDeclaredWithdrawAnswer, WorkDeclaredWrite, WorkDeclaredWriteOutcome, WorkGrantRef,
    WorkGrantSource, WorkItemId, WorkOrderDesignation, WorkOrderHoldAnswer, WorkOrderParty,
    WorkOwnerKey, WorkParticipantRole, WorkRegisterError, WorkRegisterHostAnswer,
    WorkRegisterHostFacts, WorkRegisterInput, WorkRegisterOutcome, WorkRegisterReceipt,
    WorkRegisterRefusal, WorkRegisterRequest, WorkRegisterRole, WorkRegisterSeatAnswer,
    WorkRegisterService, WorkRegisterStep, WorkRegisterStore, WorkResponsibilityId,
    WorkRulingException, WorkRulingState, WorkSeatEndFact, WorkSuccessionAnswer,
    WorkSuccessionUseAnswer, WorkSuccessionUseRefusal, WorkVerdict,
};

const STEP: Duration = Duration::from_mins(1);

/// How many rows of one kind the record of the rows' host may hold.
const ROW_LIMIT: u64 = 64;

/// The register tools, in catalog order.
const REGISTER_TOOL_NAMES: &[&str] = &[
    "workgraph_register_open",
    "workgraph_register_delegate",
    "workgraph_register_name",
    "workgraph_register_bind_decider",
    "workgraph_register_propose",
    "workgraph_register_answer",
    "workgraph_register_rule",
    "workgraph_register_take_over",
    "workgraph_register_succession",
    "workgraph_register_read",
    "workgraph_register_revoke",
    "workgraph_register_spend",
    "workgraph_register_delete",
];

fn turn_driven(member: &AgentIdentity) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

fn scope(topics: &[&str]) -> WorkDecisionScope {
    WorkDecisionScope::new(
        topics
            .iter()
            .map(|topic| WorkDecisionTopic::new(*topic).expect("topic")),
    )
    .expect("scope")
}

fn grant_name(name: &str) -> WorkGrantRef {
    WorkGrantRef::new(name).expect("grant name")
}

/// The grant the register records for `row`: its reference is the row's
/// (the grant's name, `@` and the row's generation) and its source the
/// host's declaration of the grant's name.
fn recorded_grant(row: &WorkDeclaredRow) -> meerkat::WorkDecisionGrant {
    match &row.content {
        WorkDeclaredContent::Grant(grant) => meerkat::WorkDecisionGrant::new(
            grant
                .reference_at(row.generation)
                .expect("the reference of a declared grant"),
            WorkGrantSource::host_declaration(grant.name().as_str()).expect("source"),
        ),
        other => panic!("no grant: {other:?}"),
    }
}

/// How the write a change asks for ends in a row: what the write's own
/// call said, and whether the record changed.
#[derive(Debug, Clone, Copy)]
struct WriteEnd {
    outcome: WorkDeclaredWriteOutcome,
    landed: bool,
}

/// The usual end: the write is known to have written.
const WRITTEN: WriteEnd = WriteEnd {
    outcome: WorkDeclaredWriteOutcome::Written,
    landed: true,
};

/// One run of the rows' host over one load of the mob: the declared rows
/// machine of its realm, the writer of the load's table, the load's own
/// answers, and the handle the host reads the mob through.
struct HostRun {
    rows: WorkDeclaredRows,
    writer: MobWorkDeclaredRowsWriter,
    facts: MobWorkRegisterHostFacts,
    handle: MobHandle,
}

impl HostRun {
    /// A run that is opened and has read nothing: the load's table holds
    /// no image.
    fn opened(handle: &MobHandle) -> Self {
        let mut rows = WorkDeclaredRows::new();
        rows.open(true, ROW_LIMIT).expect("the run opens");
        Self {
            rows,
            writer: handle
                .work_declared_rows_writer()
                .expect("the host takes the writer of the mob's table"),
            facts: handle.work_register_host_facts(),
            handle: handle.clone(),
        }
    }

    /// Whether the launch speaks for its composition, read through the
    /// mob's handle for one read of the record and kept nowhere. A read
    /// the mob refuses to the handle gives no fact about the launch and is
    /// stated as "not read".
    fn speaking(&self) -> WorkDeclaredSpeaking {
        match self.handle.composition_authority() {
            Ok(crate::MobCompositionAuthority::Authoritative) => WorkDeclaredSpeaking::Speaks,
            Ok(crate::MobCompositionAuthority::NonAuthoritative) => {
                WorkDeclaredSpeaking::DoesNotSpeak
            }
            Err(_) => WorkDeclaredSpeaking::NotRead,
        }
    }

    /// What the mob's own record says of the seat of the earlier party of
    /// a succession that rests on that seat's end, read in the step that
    /// declares; for any other declaration the fact is not read.
    fn earlier_seat(&self, declaration: &WorkDeclaration) -> WorkSeatEndFact {
        if !declaration.rests_on_seat_end() {
            return WorkSeatEndFact::CannotTell;
        }
        let earlier = declaration
            .earlier()
            .expect("a succession names its earlier party");
        self.facts.seat_end_fact(earlier)
    }

    /// Bring the load's table to `image`. The host's images are stated by
    /// its one shell in their order, so none is refused as older.
    fn bring(&self, image: &WorkDeclaredImage) {
        self.writer
            .bring_to(image)
            .expect("the load takes its host's image");
    }
}

/// The host of the rows, as a host that serves the register stands beside
/// a mob: it keeps the record of declared rows, hands the declared rows
/// machine what it reads and writes of it, and brings the mob's table to
/// every image the machine states. It decides nothing itself.
pub(super) struct DeclaredHost {
    /// The durable record: what the last write that landed wrote. It
    /// outlives a restart of the mob.
    record: std::sync::Mutex<WorkDeclaredRecordRead>,
    /// The run over the mob's current load. Taken before `record`.
    run: std::sync::Mutex<HostRun>,
    /// How the write of the next use asked through the host's door ends,
    /// once; a use ends as known to have written otherwise.
    use_end: std::sync::Mutex<Option<WriteEnd>>,
    /// How many uses were asked through the host's door.
    uses_served: AtomicU64,
    /// The read the door makes after its next write of no known outcome
    /// fails, once.
    door_read_fails: std::sync::atomic::AtomicBool,
    /// The door the host gave the current load. The host keeps it: the
    /// load holds it weakly.
    door: std::sync::Mutex<Option<Arc<dyn MobWorkSuccessionUses>>>,
}

/// The door the rows' host gives a load for the use of a succession. It
/// reaches the host and does not own it, so it does not own the load's
/// writer either.
struct UseDoor(std::sync::Weak<DeclaredHost>);

#[async_trait]
impl MobWorkSuccessionUses for UseDoor {
    async fn use_succession(
        &self,
        slot: &WorkDeclaredSlot,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        match self.0.upgrade() {
            Some(host) => host.serve_use(slot, generation),
            None => WorkSuccessionUseAnswer::NotServed,
        }
    }
}

impl DeclaredHost {
    pub(super) fn new(handle: &MobHandle) -> Self {
        Self {
            record: std::sync::Mutex::new(WorkDeclaredRecordRead::NoDocument),
            run: std::sync::Mutex::new(HostRun::opened(handle)),
            use_end: std::sync::Mutex::new(None),
            uses_served: AtomicU64::new(0),
            door_read_fails: std::sync::atomic::AtomicBool::new(false),
            door: std::sync::Mutex::new(None),
        }
    }

    /// The host gives the current load its door for the use of a
    /// succession. A load is given one after every load of the mob.
    fn serves_uses(self: &Arc<Self>) {
        let door: Arc<dyn MobWorkSuccessionUses> = Arc::new(UseDoor(Arc::downgrade(self)));
        self.run().writer.serve_uses(&door);
        *self
            .door
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(door);
    }

    /// The host lets the door of the current load go while the load lives.
    fn lets_the_door_go(&self) {
        *self
            .door
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// The write of the next use asked through the door ends as `end`.
    fn next_use_ends(&self, end: WriteEnd) {
        *self
            .use_end
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(end);
    }

    /// The read the door makes after its next write of no known outcome
    /// cannot be made, once.
    fn the_doors_next_read_fails(&self) {
        self.door_read_fails.store(true, Ordering::SeqCst);
    }

    /// How many uses were asked through the host's door.
    fn uses_served(&self) -> u64 {
        self.uses_served.load(Ordering::SeqCst)
    }

    /// The host's door, as a host that serves take-overs answers it: the
    /// use is an input of the declared rows machine, inside the section
    /// that owns the record (the run's lock); its write ends as the row
    /// set, or as known to have written; the load's table is brought to
    /// each image before the answer; where the write ended with no known
    /// outcome the record is read once more, in the same call and the same
    /// section, and the table brought to what that read states; and the
    /// answer is the machine's word in the answer's own terms.
    fn serve_use(&self, slot: &WorkDeclaredSlot, generation: u64) -> WorkSuccessionUseAnswer {
        self.uses_served.fetch_add(1, Ordering::SeqCst);
        let mut run = self.run();
        let end = self
            .use_end
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or(WRITTEN);
        match run.rows.use_succession(slot, generation) {
            Ok(Ok(WorkDeclaredUseAnswer::WriteRequested(write))) => {
                self.write(&mut run, &write, end);
                if matches!(end.outcome, WorkDeclaredWriteOutcome::OutcomeNotKnown) {
                    let read = if self.door_read_fails.swap(false, Ordering::SeqCst) {
                        WorkDeclaredRecordRead::NotReadable
                    } else {
                        self.record().clone()
                    };
                    let speaking = run.speaking();
                    let answer = run
                        .rows
                        .adopt_record(&read, speaking)
                        .expect("the machine takes the record");
                    run.bring(answer.image());
                }
                WorkSuccessionUseAnswer::of_write_end(end.outcome)
            }
            Ok(Ok(other)) => panic!("a use is answered {other:?}"),
            Ok(Err(refused)) => WorkSuccessionUseAnswer::of_refused_use(refused),
            Err(_) => WorkSuccessionUseAnswer::NotKnown,
        }
    }

    fn run(&self) -> std::sync::MutexGuard<'_, HostRun> {
        self.run
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn record(&self) -> std::sync::MutexGuard<'_, WorkDeclaredRecordRead> {
        self.record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The mob was loaded again: a new run over the new load, which has
    /// read nothing. The record is the one the host kept.
    fn loaded_again(&self, handle: &MobHandle) {
        *self.run() = HostRun::opened(handle);
    }

    /// The host reads its record and brings the load's table to the image.
    pub(super) fn reads_its_record(&self) {
        let mut run = self.run();
        let read = self.record().clone();
        let speaking = run.speaking();
        let answer = run
            .rows
            .adopt_record(&read, speaking)
            .expect("the machine takes the record");
        run.bring(answer.image());
    }

    /// The host reads its record and cannot: the machine states no image.
    fn cannot_read_its_record(&self) {
        let mut run = self.run();
        let speaking = run.speaking();
        let answer = run
            .rows
            .adopt_record(&WorkDeclaredRecordRead::NotReadable, speaking)
            .expect("the machine takes a read that failed");
        run.bring(answer.image());
    }

    /// The record holds `rows` at `revision`, written by an earlier run.
    fn record_holds(&self, revision: u64, rows: Vec<WorkDeclaredRow>) {
        *self.record() = WorkDeclaredRecordRead::Document(WorkDeclaredRecord::new(revision, rows));
    }

    /// The row the record holds in `slot`, as the machine holds it.
    fn row_in(&self, slot: &WorkDeclaredSlot) -> Option<WorkDeclaredRow> {
        self.run()
            .rows
            .row_in(slot)
            .expect("the machine reads its slot")
    }

    /// The write the machine asked for, ending as `end`: the table is
    /// brought to the image while the write is under way, the record
    /// changes where the write landed, and the table is brought to the
    /// image the write's end leaves.
    fn write(&self, run: &mut HostRun, write: &WorkDeclaredWrite, end: WriteEnd) {
        run.bring(&write.image);
        if end.landed {
            *self.record() = WorkDeclaredRecordRead::Document(write.record.clone());
        }
        let ended = run
            .rows
            .write_ended(end.outcome)
            .expect("the machine takes the end of its write");
        run.bring(ended.image());
    }

    /// The host declares: the row the record holds for the declaration.
    pub(super) fn declare(
        &self,
        declaration: &WorkDeclaration,
    ) -> Result<WorkDeclaredRow, WorkDeclaredRowsRefusal> {
        self.declare_as(declaration, None, WRITTEN)
    }

    /// The host declares, with the seat it read (`seat_read`, or the seat
    /// the mob answers at this moment) and with its write ending as `end`.
    /// The raw facts are read as a host reads them, in this step: the
    /// member's seat from the mob's answers, whether the seat of the row
    /// that stands in the slot has ended from that row's standing, and for
    /// a succession that rests on the earlier seat's end what the mob's
    /// record says of that seat.
    fn declare_as(
        &self,
        declaration: &WorkDeclaration,
        seat_read: Option<WorkRegisterSeatAnswer>,
        end: WriteEnd,
    ) -> Result<WorkDeclaredRow, WorkDeclaredRowsRefusal> {
        let mut run = self.run();
        let seat_now = seat_read.unwrap_or_else(|| run.facts.seat_now(declaration.member()));
        let slot_seat_ended = run
            .rows
            .row_in(&declaration.slot())
            .expect("the machine reads its slot")
            .is_some_and(|row| {
                run.facts.declared_row_standing(&row)
                    == MobWorkDeclaredRowStanding::NotInForce(
                        MobWorkDeclaredRowNotInForce::SeatEnded,
                    )
            });
        let earlier_seat = run.earlier_seat(declaration);
        match run
            .rows
            .declare(declaration, seat_now, slot_seat_ended, earlier_seat)
            .expect("a declaration is an input of the machine")?
        {
            WorkDeclaredDeclareAnswer::Unchanged { row } => Ok(row),
            WorkDeclaredDeclareAnswer::WriteRequested(write) => {
                let made = write.made.clone().expect("a declaration makes a row");
                self.write(&mut run, &write, end);
                Ok(made)
            }
            other => panic!("a declaration is answered {other:?}"),
        }
    }

    /// The host withdraws the row of `slot`; whether there was one.
    fn withdraw(&self, slot: &WorkDeclaredSlot) -> bool {
        self.withdraw_as(slot, WRITTEN)
    }

    /// The host withdraws the row of `slot`, with its write ending as
    /// `end`; whether there was a row.
    fn withdraw_as(&self, slot: &WorkDeclaredSlot, end: WriteEnd) -> bool {
        let mut run = self.run();
        match run
            .rows
            .withdraw(slot)
            .expect("a withdrawal is an input of the machine")
            .expect("a withdrawal is not refused")
        {
            WorkDeclaredWithdrawAnswer::NothingToWithdraw => false,
            WorkDeclaredWithdrawAnswer::WriteRequested(write) => {
                self.write(&mut run, &write, end);
                true
            }
            other => panic!("a withdrawal is answered {other:?}"),
        }
    }

    /// The host records that a take-over used the succession of `slot` at
    /// `generation`: its write of the use, known to have written.
    fn use_succession(&self, slot: &WorkDeclaredSlot, generation: u64) {
        let mut run = self.run();
        match run
            .rows
            .use_succession(slot, generation)
            .expect("a use is an input of the machine")
            .expect("the use is not refused")
        {
            WorkDeclaredUseAnswer::WriteRequested(write) => self.write(&mut run, &write, WRITTEN),
            other => panic!("a use is answered {other:?}"),
        }
    }

    /// The host reports that the incarnation `ended` of `mob` ended, with
    /// what it read of the mob that stands under the id now, and brings
    /// the load's table to the image the answer leaves.
    fn release(
        &self,
        mob: &str,
        ended: meerkat_core::service::MobIncarnationId,
        now: WorkDeclaredMobStanding,
    ) {
        let mut run = self.run();
        match run
            .rows
            .release_with_mob(mob, Some(ended), now)
            .expect("a release is an input of the machine")
            .expect("the release is not refused")
        {
            WorkDeclaredReleaseAnswer::RowsKept { image }
            | WorkDeclaredReleaseAnswer::Owed { image } => run.bring(&image),
            WorkDeclaredReleaseAnswer::WriteRequested(write) => {
                self.write(&mut run, &write, WRITTEN);
            }
            other => panic!("a release is answered {other:?}"),
        }
    }
}

pub(super) fn committed(
    step: &str,
    result: Result<WorkRegisterOutcome, WorkRegisterError>,
) -> WorkRegisterReceipt {
    match result {
        Ok(WorkRegisterOutcome::Committed { receipt, .. }) => receipt,
        other => panic!("{step}: expected a committed input, got {other:?}"),
    }
}

fn refusal<T: std::fmt::Debug>(
    step: &str,
    result: Result<T, WorkRegisterError>,
) -> WorkRegisterRefusal {
    match result {
        Err(WorkRegisterError::Refused(refusal)) => refusal,
        other => panic!("{step}: expected a typed refusal, got {other:?}"),
    }
}

/// A running mob with a WorkGraph service and the register's store beside
/// its store, over the mock durable session service: what a restart finds
/// is its journal, its runtime metadata, the service's durable state, and
/// the two stores. The mob keeps no declared row: its host does, and
/// brings each load's table to its record.
struct RegisterMob {
    keys: tempfile::TempDir,
    handle: MobHandle,
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    service: Arc<MockSessionService>,
    workgraph: meerkat::WorkGraphService,
    register: Arc<dyn WorkRegisterStore>,
    /// The host's record of declared rows and its run over this load.
    host: Arc<DeclaredHost>,
    /// Whether the host gives each load its door for the use of a
    /// succession.
    serves_uses: bool,
    made: AtomicU64,
}

/// The host's usual choice in these rows: the register tools on every
/// member surface, over `store`.
fn tools_on(builder: MobBuilder, store: Arc<dyn WorkRegisterStore>) -> MobBuilder {
    builder.with_member_work_register_tools(store)
}

impl RegisterMob {
    async fn new(label: &str) -> Self {
        Self::new_with(label, tools_on).await
    }

    async fn new_with(
        label: &str,
        configure: impl FnOnce(MobBuilder, Arc<dyn WorkRegisterStore>) -> MobBuilder,
    ) -> Self {
        Self::built(label, configure, true).await
    }

    /// A mob whose host keeps the record of declared rows and gives no
    /// door for the use of a succession.
    async fn new_serving_no_use(label: &str) -> Self {
        Self::built(label, tools_on, false).await
    }

    async fn built(
        label: &str,
        configure: impl FnOnce(MobBuilder, Arc<dyn WorkRegisterStore>) -> MobBuilder,
        serves_uses: bool,
    ) -> Self {
        let keys = tempfile::tempdir().expect("a comms identity root");
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let graph_store = Arc::new(meerkat::MemoryWorkGraphStore::new());
        let register: Arc<dyn WorkRegisterStore> = Arc::new(
            meerkat::MemoryWorkRegisterStore::beside(graph_store.clone()),
        );
        let workgraph = meerkat::WorkGraphService::with_scope(
            graph_store,
            "register-host-realm",
            meerkat::WorkNamespace::new("register").expect("namespace"),
        );
        let builder = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
            .with_session_service(service.clone())
            .with_member_comms_identity_root(keys.path())
            .with_workgraph_service(Some(workgraph.clone()));
        let handle = configure(builder, register.clone())
            .create()
            .await
            .expect("create the mob");
        // The host's record holds no row yet, and the host says so: it
        // reads its record and brings the load's table to an image of no
        // row. Without that the load answers "not known".
        // A host that serves take-overs gives the load its door before it
        // brings the first image.
        let host = Arc::new(DeclaredHost::new(&handle));
        if serves_uses {
            host.serves_uses();
        }
        host.reads_its_record();
        Self {
            keys,
            handle,
            events,
            runtime_metadata,
            service,
            workgraph,
            register,
            host,
            serves_uses,
            made: AtomicU64::new(0),
        }
    }

    /// Crash the mob, restart its session service and resume it, with
    /// `configure` applied to the resuming builder. The two stores are the
    /// ones the mob ran on. The host keeps its record and starts a new run
    /// over the new load, which has read nothing: the new load's table
    /// holds no image until the host reads its record
    /// ([`DeclaredHost::reads_its_record`]).
    async fn restart_with(
        &mut self,
        configure: impl FnOnce(MobBuilder, Arc<dyn WorkRegisterStore>) -> MobBuilder,
    ) {
        crash_stop_and_release_routes(self.handle.clone()).await;
        let restarted = Arc::new(self.service.cold_restart_preserving_durable_state().await);
        let _ = restarted.enable_runtime_adapter();
        self.service = restarted;
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .with_member_comms_identity_root(self.keys.path())
        .with_workgraph_service(Some(self.workgraph.clone()))
        .notify_orchestrator_on_resume(false);
        self.handle = tokio::time::timeout(
            STEP,
            Box::pin(configure(builder, self.register.clone()).resume()),
        )
        .await
        .expect("the restart answers")
        .expect("the restart succeeds");
        self.host.loaded_again(&self.handle);
        if self.serves_uses {
            self.host.serves_uses();
        }
    }

    async fn wake(&self, member: &AgentIdentity) {
        tokio::time::timeout(STEP, self.handle.ensure_member_live(member))
            .await
            .expect("the wake answers")
            .expect("the wake materializes the member");
    }

    async fn spawn(&self, members: &[&AgentIdentity]) {
        for member in members {
            self.handle
                .spawn_spec(turn_driven(member))
                .await
                .expect("spawn the member");
        }
    }

    fn mob(&self) -> &str {
        self.handle.mob_id().as_str()
    }

    fn key_of(&self, member: &AgentIdentity) -> WorkOwnerKey {
        crate::lower_agent_identity_owner_key(self.handle.mob_id(), member)
            .expect("a member identity lowers to an owner key")
    }

    fn to(&self, member: &AgentIdentity) -> WorkOrderDesignation {
        WorkOrderDesignation::local(self.key_of(member))
    }

    /// The party `member` is in the seat the roster holds for it now.
    async fn party(&self, member: &AgentIdentity) -> WorkOrderParty {
        let generation = self
            .handle
            .roster()
            .await
            .get_by_identity(member)
            .expect("the roster holds the member")
            .generation
            .get();
        WorkOrderParty::mob_member(
            self.key_of(member),
            meerkat::WorkMemberSeat::new(self.handle.incarnation(), generation),
        )
        .expect("the member's party")
    }

    /// The tool surface the last build of `member` received.
    fn surface_of(&self, member: &AgentIdentity) -> Arc<meerkat::WorkGraphToolSurface> {
        crate::work_order_host::test_observation::surfaces_of(self.mob(), member.as_str())
            .pop()
            .expect("the member was built with a WorkGraph tool surface")
    }

    /// The WorkGraph service the last build of `member` received.
    fn graph_of(&self, member: &AgentIdentity) -> meerkat::WorkGraphService {
        self.surface_of(member).service().clone()
    }

    /// Every register service a build of `member` received, in build order.
    fn registers_of(&self, member: &AgentIdentity) -> Vec<WorkRegisterService> {
        crate::work_register_host::test_observation::registers_of(self.mob(), member.as_str())
    }

    /// The register service the last build of `member` received: the very
    /// one its register tools act through.
    fn register_of(&self, member: &AgentIdentity) -> WorkRegisterService {
        self.registers_of(member)
            .pop()
            .expect("the member was built with a register service")
    }

    /// A fresh key: every input of a row is its own.
    fn request(&self, input: WorkRegisterInput) -> WorkRegisterRequest {
        let made = self.made.fetch_add(1, Ordering::Relaxed);
        WorkRegisterRequest::new(
            meerkat::WorkAdmissionKey::new(format!("register-row-{made}")).expect("input key"),
            input,
        )
    }

    /// An item `owner` holds, created and claimed through its own service.
    async fn held_item(&self, owner: &AgentIdentity, title: &str) -> WorkItemId {
        let graph = self.graph_of(owner);
        let open = graph
            .create(meerkat::CreateWorkItemRequest {
                title: title.to_string(),
                ..meerkat::CreateWorkItemRequest::default()
            })
            .await
            .expect("create the item");
        graph
            .claim(meerkat::ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: meerkat::WorkOwner::new(self.key_of(owner)),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim the item")
            .id
    }

    /// Record in the graph that `child` is a part of `parent`.
    async fn part_of(&self, through: &AgentIdentity, child: &WorkItemId, parent: &WorkItemId) {
        self.graph_of(through)
            .link(meerkat::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: meerkat::WorkEdgeKind::Parent,
                from_id: child.clone(),
                to_id: parent.clone(),
            })
            .await
            .expect("link the part under its parent");
    }

    /// How many steps the register's ledger holds for this mob.
    async fn steps(&self, through: &AgentIdentity) -> usize {
        let graph = self.graph_of(through);
        self.register
            .register_events(graph.default_realm_id(), graph.default_namespace())
            .await
            .expect("the register's ledger")
            .len()
    }

    /// The host's declaration `name`: `member` decides about `topics` for
    /// `work`.
    fn grant_declaration(
        &self,
        name: &str,
        member: &AgentIdentity,
        work: &WorkItemId,
        topics: &[&str],
    ) -> WorkDeclaration {
        WorkDeclaration::grant(
            grant_name(name),
            self.key_of(member),
            work.clone(),
            scope(topics),
        )
        .expect("a declaration of a grant")
    }

    /// The slot of the grant `name` of this mob.
    fn grant_slot(&self, name: &str) -> WorkDeclaredSlot {
        WorkDeclaredSlot::grant(self.mob(), grant_name(name))
    }

    /// The slot of the succession of `earlier` by `later` on `work`.
    fn succession_slot(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &AgentIdentity,
    ) -> WorkDeclaredSlot {
        WorkDeclaredSlot::succession(
            self.mob(),
            work.clone(),
            earlier.clone(),
            self.key_of(later),
        )
    }

    /// The host declares that `member` decides about `topics` for `work`:
    /// the row its record holds for the declaration, or the machine's
    /// refusal.
    fn declare_row(
        &self,
        name: &str,
        member: &AgentIdentity,
        work: &WorkItemId,
        topics: &[&str],
    ) -> Result<WorkDeclaredRow, WorkDeclaredRowsRefusal> {
        self.host
            .declare(&self.grant_declaration(name, member, work, topics))
    }

    /// The host declares that `member` decides about `topics` for `work`;
    /// the party the row is pinned to.
    fn declare(
        &self,
        name: &str,
        member: &AgentIdentity,
        work: &WorkItemId,
        topics: &[&str],
    ) -> WorkOrderParty {
        self.declare_row(name, member, work, topics)
            .expect("the host declares a decision grant")
            .content
            .member()
            .clone()
    }

    /// The host withdraws the grant `name`; whether its record held one.
    fn withdraw_grant(&self, name: &str) -> bool {
        self.host.withdraw(&self.grant_slot(name))
    }

    /// The host declares that the member `later` succeeds `earlier` on the
    /// responsibility for `work`; the party the row is pinned to, or the
    /// machine's refusal. Where the succession rests on the earlier seat's
    /// end, the host reads that end from the mob's own record in the step
    /// that declares, and the machine refuses a seat that is not known to
    /// have ended.
    fn record_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &AgentIdentity,
        basis: WorkDeclaredSuccessionBasis,
    ) -> Result<WorkOrderParty, WorkDeclaredRowsRefusal> {
        let declaration =
            WorkDeclaration::succession(work.clone(), earlier.clone(), self.key_of(later), basis)
                .expect("a declaration of a succession");
        self.host
            .declare(&declaration)
            .map(|row| row.content.member().clone())
    }

    /// The host withdraws the succession of `earlier` by `later` on
    /// `work`; whether its record held one.
    fn withdraw_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &AgentIdentity,
    ) -> bool {
        self.host
            .withdraw(&self.succession_slot(work, earlier, later))
    }

    /// How `row` stands in this load of the mob.
    fn standing(&self, row: &WorkDeclaredRow) -> MobWorkDeclaredRowStanding {
        self.handle
            .work_register_host_facts()
            .declared_row_standing(row)
    }

    async fn respawn(&self, member: &AgentIdentity) {
        self.handle
            .respawn(member.clone(), None)
            .await
            .expect("respawn the member");
    }

    /// The mob retires `member`, and the roster holds it no more.
    async fn retire(&self, member: &AgentIdentity) {
        tokio::time::timeout(STEP, self.handle.retire(member.clone()))
            .await
            .expect("the retirement answers")
            .expect("the member retires");
        let deadline = tokio::time::Instant::now() + STEP;
        while self
            .handle
            .get_member(member)
            .await
            .expect("roster read")
            .is_some()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the retired member left the roster"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn surface_names(surface: &meerkat::WorkGraphToolSurface) -> Vec<String> {
    surface
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

async fn tool_call(
    surface: &meerkat::WorkGraphToolSurface,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, ToolError> {
    let raw = RawValue::from_string(args.to_string()).expect("raw arguments");
    let outcome = surface
        .dispatch(ToolCallView {
            id: "call",
            name,
            args: &raw,
        })
        .await?;
    assert!(!outcome.result.is_error, "an answer is no error result");
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer"))
}

fn member(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

/// What a row changes around the mob's own answers: once, right after the
/// next answer of a kind was given, and once, at the start of the next
/// hold. Both happen after the register read its answers and before its
/// commit, which is where a host's facts change in a running system.
#[derive(Default)]
struct Meanwhile {
    /// Run to its end after the next answer named here was given: a seat
    /// change, which needs the mob's actor.
    after_answer: std::sync::Mutex<Option<(&'static str, MeanwhileStep)>>,
    /// Run at the start of the next hold: a change of the host's table.
    before_hold: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The kind of every question asked, in the order asked.
    asked: std::sync::Mutex<Vec<&'static str>>,
    /// What each hold was handed, and what it answered.
    held: std::sync::Mutex<Vec<(Vec<WorkRegisterHostAnswer>, WorkOrderHoldAnswer)>>,
}

type MeanwhileStep =
    Box<dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send>;

impl Meanwhile {
    fn after_answer<F>(&self, question: &'static str, step: impl FnOnce() -> F + Send + 'static)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let step: MeanwhileStep = Box::new(move || {
            let step: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                Box::pin(step());
            step
        });
        *self
            .after_answer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((question, step));
    }

    fn before_hold(&self, change: impl FnOnce() + Send + 'static) {
        *self
            .before_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(change));
    }

    async fn answered(&self, question: &'static str) {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(question);
        let step = {
            let mut pending = self
                .after_answer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match pending.take() {
                Some((awaited, step)) if awaited == question => Some(step),
                other => {
                    *pending = other;
                    None
                }
            }
        };
        if let Some(step) = step {
            step().await;
        }
    }

    fn questions(&self) -> Vec<&'static str> {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// How many holds were tried.
    fn holds(&self) -> usize {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// What the last hold answered, and how many answers it was handed.
    fn last_hold(&self) -> Option<(usize, WorkOrderHoldAnswer)> {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last()
            .map(|(answers, held)| (answers.len(), *held))
    }
}

/// The host-supplied answers of a row: the mob's own, with the row's
/// changes around them. It answers nothing itself.
struct Watched {
    own: MobWorkRegisterHostFacts,
    meanwhile: Arc<Meanwhile>,
}

#[async_trait]
impl WorkRegisterHostFacts for Watched {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        let answer = self.own.member_seat(key).await;
        self.meanwhile.answered("seat").await;
        answer
    }

    async fn decision_grant(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        let answer = self.own.decision_grant(party, work, scope).await;
        self.meanwhile.answered("grant").await;
        answer
    }

    async fn succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> WorkSuccessionAnswer {
        let answer = self.own.succession(work, earlier, later).await;
        self.meanwhile.answered("succession").await;
        answer
    }

    async fn use_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        let answer = self
            .own
            .use_succession(work, earlier, later, generation)
            .await;
        self.meanwhile.answered("use").await;
        answer
    }

    fn commit_while_current(
        &self,
        answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        let change = self
            .meanwhile
            .before_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(change) = change {
            change();
        }
        let held = self.own.commit_while_current(answers, commit);
        self.meanwhile
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((answers.to_vec(), held));
        held
    }
}

/// A mob whose member register services ask the mob's own answers through
/// the row's [`Meanwhile`].
async fn watched_mob(label: &str) -> (RegisterMob, Arc<Meanwhile>) {
    let meanwhile = Arc::new(Meanwhile::default());
    let supplied = Arc::clone(&meanwhile);
    let mob = RegisterMob::new_with(label, move |builder, store| {
        tools_on(builder, store).with_work_register_host_facts(move |own| {
            Arc::new(Watched {
                own,
                meanwhile: Arc::clone(&supplied),
            })
        })
    })
    .await;
    (mob, meanwhile)
}

/// The responsibility for a plan the liaison holds, as the rows build it.
struct Plan {
    work: WorkItemId,
    id: WorkResponsibilityId,
    /// The responsibility's version after the last committed input.
    version: u64,
}

impl Plan {
    /// The liaison holds a plan and opens its responsibility.
    async fn opened(mob: &RegisterMob, liaison: &AgentIdentity) -> Self {
        let work = mob.held_item(liaison, "release plan").await;
        let opened = committed(
            "the liaison opens the plan's responsibility",
            mob.register_of(liaison)
                .input(mob.request(WorkRegisterInput::open(work.clone())))
                .await,
        );
        Self {
            work,
            id: opened.responsibility_id,
            version: opened.responsibility_version,
        }
    }

    /// One committed input through `register`, made on the current version.
    async fn by(
        &mut self,
        step: &str,
        mob: &RegisterMob,
        register: &WorkRegisterService,
        input: impl FnOnce(WorkResponsibilityId, u64) -> WorkRegisterInput,
    ) -> WorkRegisterReceipt {
        let receipt = committed(
            step,
            register
                .input(mob.request(input(self.id.clone(), self.version)))
                .await,
        );
        self.version = receipt.responsibility_version;
        receipt
    }

    /// An input through `register` on the current version, expected to be
    /// refused: nothing may be written by it.
    async fn refused(
        &self,
        step: &str,
        mob: &RegisterMob,
        through: &AgentIdentity,
        register: &WorkRegisterService,
        input: WorkRegisterInput,
    ) -> WorkRegisterRefusal {
        let steps = mob.steps(through).await;
        let refused = refusal(step, register.input(mob.request(input)).await);
        assert_eq!(
            mob.steps(through).await,
            steps,
            "{step}: a refused input wrote a step"
        );
        refused
    }
}

// ---------------------------------------------------------------------------
// The register tools on a member's surface: the host's own choice
// (`MobBuilder::with_member_work_register_tools`), off unless it asked, and
// not implied by the answers it supplies or by a grant it declares.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_member_surface_offers_no_register_tool_unless_the_host_asked() {
    let supplied = Arc::new(AtomicUsize::new(0));
    let liaison = member("liaison");
    let plain = RegisterMob::new_with("register-tools-off", |builder, _| builder).await;
    let with_answers = {
        let supplied = Arc::clone(&supplied);
        RegisterMob::new_with("register-tools-off-answers", move |builder, _| {
            builder.with_work_register_host_facts(move |own| {
                supplied.fetch_add(1, Ordering::Relaxed);
                Arc::new(own)
            })
        })
        .await
    };
    for mob in [&plain, &with_answers] {
        mob.spawn(&[&liaison]).await;
        let surface = mob.surface_of(&liaison);
        assert!(
            !surface.offers_register_tools(),
            "the host did not ask for the register tools"
        );
        let names = surface_names(&surface);
        assert!(
            names.iter().any(|name| name == "workgraph_get"),
            "the item tools are offered as before: {names:?}"
        );
        assert!(
            !names
                .iter()
                .any(|name| name.starts_with("workgraph_register_")),
            "no register tool is listed: {names:?}"
        );
        for name in REGISTER_TOOL_NAMES {
            let refused = tool_call(&surface, name, serde_json::json!({}))
                .await
                .expect_err("a surface without the register tools dispatches none");
            assert!(
                matches!(&refused, ToolError::NotFound { name: missing } if missing == name),
                "{name}: {refused:?}"
            );
        }
        assert!(
            mob.registers_of(&liaison).is_empty(),
            "no register service is built for a member that is offered no register tool"
        );
        // A grant the host declares turns nothing on either.
        let work = mob.held_item(&liaison, "release plan").await;
        mob.declare("grant-liaison", &liaison, &work, &["release.cut"]);
        mob.respawn(&liaison).await;
        assert!(!mob.surface_of(&liaison).offers_register_tools());
    }
    assert_eq!(
        supplied.load(Ordering::Relaxed),
        0,
        "the host's answers were not even asked for"
    );

    // With the option: register tools beside the item tools, and no order
    // tool (that is another choice of the host).
    let asked = RegisterMob::new("register-tools-on").await;
    asked.spawn(&[&liaison]).await;
    let surface = asked.surface_of(&liaison);
    assert!(surface.offers_register_tools(), "the host asked");
    assert!(!surface.offers_order_tools());
    let names = surface_names(&surface);
    assert_eq!(
        meerkat::work_register_tool_names(),
        REGISTER_TOOL_NAMES.to_vec()
    );
    for name in REGISTER_TOOL_NAMES {
        assert!(
            names.iter().any(|listed| listed == name),
            "{name} is listed: {names:?}"
        );
    }
    assert!(names.iter().any(|name| name == "workgraph_get"));

    // A member's own tool call reaches the register service the mob built
    // for that member: the liaison opens through its tool, as itself, in its
    // seat, and no argument names the opener.
    let work = asked.held_item(&liaison, "release plan").await;
    tool_call(
        &surface,
        "workgraph_register_open",
        serde_json::json!({ "work_id": work, "input_key": "liaison-open-1" }),
    )
    .await
    .expect("the liaison's own open is admitted");
    let read = asked
        .register_of(&liaison)
        .readback_for_work(&work)
        .await
        .expect("the liaison reads its responsibility");
    assert_eq!(read.reader_role, WorkRegisterRole::Responsible);
    assert_eq!(
        read.responsibility.responsible,
        asked.party(&liaison).await,
        "the opener is the member the surface was built for, in its seat"
    );
}

/// The choice is the builder's and is kept nowhere else: a resume offers
/// the register tools only where the resuming builder asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_resumed_mob_offers_the_register_tools_only_where_its_builder_asked() {
    let desk = member("desk-north");
    let mut turned_off = RegisterMob::new("register-tools-resume-off").await;
    turned_off.spawn(&[&desk]).await;
    assert!(turned_off.surface_of(&desk).offers_register_tools());
    turned_off.restart_with(|builder, _| builder).await;
    turned_off.wake(&desk).await;
    assert!(
        !turned_off.surface_of(&desk).offers_register_tools(),
        "the resuming builder did not ask"
    );

    let mut turned_on =
        RegisterMob::new_with("register-tools-resume-on", |builder, _| builder).await;
    turned_on.spawn(&[&desk]).await;
    assert!(!turned_on.surface_of(&desk).offers_register_tools());
    turned_on.restart_with(tools_on).await;
    turned_on.wake(&desk).await;
    assert!(
        turned_on.surface_of(&desk).offers_register_tools(),
        "the resuming builder asked"
    );
}

// ---------------------------------------------------------------------------
// Through the register service each member's build received.
// ---------------------------------------------------------------------------

/// The register as members build it on a real mob, and the four facts a
/// successor's read stands on: a replaced ruling is superseded by the one
/// that replaced it; that one is operative, with its exceptions; the
/// decider's grant and its source are the ones the host declared; and a
/// seat that shares only the member's name succeeds nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_members_build_the_register_and_a_successor_reads_what_stands() {
    let mob = RegisterMob::new("register-flow").await;
    let (liaison, worker, reviewer, chair, outsider) = (
        member("liaison"),
        member("worker"),
        member("reviewer"),
        member("chair"),
        member("outsider"),
    );
    mob.spawn(&[&liaison, &worker, &reviewer, &chair, &outsider])
        .await;
    let liaison_register = mob.register_of(&liaison);
    let chair_register = mob.register_of(&chair);
    let mut plan = Plan::opened(&mob, &liaison).await;
    let migration = mob.held_item(&worker, "migration").await;
    mob.part_of(&liaison, &migration, &plan.work).await;
    let first_liaison = mob.party(&liaison).await;
    let chair_party = mob.party(&chair).await;
    let plan_id = plan.id.clone();

    let child = migration.clone();
    let to_worker = mob.to(&worker);
    plan.by(
        "the liaison delegates",
        &mob,
        &liaison_register,
        |id, version| WorkRegisterInput::delegate(id, version, child, to_worker),
    )
    .await;
    let to_reviewer = mob.to(&reviewer);
    plan.by(
        "the liaison names",
        &mob,
        &liaison_register,
        |id, version| {
            WorkRegisterInput::name(id, version, to_reviewer, WorkParticipantRole::Consulted)
        },
    )
    .await;

    // No declaration yet: the chair is not recorded as the decider, and a
    // name alone (the chair's, or its profile) gives no right.
    let bind = |version, to: WorkOrderDesignation, topics: &[&str]| {
        WorkRegisterInput::bind_decider(plan_id.clone(), version, to, scope(topics))
    };
    assert_eq!(
        plan.refused(
            "a decider the host declared nothing for",
            &mob,
            &liaison,
            &liaison_register,
            bind(plan.version, mob.to(&chair), &["release.cut"]),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    // The host declares the chair for the plan and two topics.
    let chair_row = mob
        .declare_row(
            "release-chair",
            &chair,
            &plan.work,
            &["release.cut", "release.scope"],
        )
        .expect("the host declares the chair");
    assert_eq!(
        chair_row.content.member(),
        &chair_party,
        "the row is pinned to the seat the chair sits in"
    );
    // The declaration names one member: another member of the same
    // profile holds nothing by it.
    assert_eq!(
        plan.refused(
            "a member the declaration does not name",
            &mob,
            &liaison,
            &liaison_register,
            bind(plan.version, mob.to(&reviewer), &["release.cut"]),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    // It covers its own topics and no others.
    assert_eq!(
        plan.refused(
            "a scope the declaration does not cover",
            &mob,
            &liaison,
            &liaison_register,
            bind(
                plan.version,
                mob.to(&chair),
                &["release.cut", "release.budget"]
            ),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    let both = bind(
        plan.version,
        mob.to(&chair),
        &["release.cut", "release.scope"],
    );
    plan.by(
        "the liaison binds the chair",
        &mob,
        &liaison_register,
        |_, _| both,
    )
    .await;
    // The declaration is for the plan: the delegated part has its own
    // responsibility, and the chair decides nothing there by it.
    let worker_register = mob.register_of(&worker);
    let part = worker_register
        .readback_for_work(&migration)
        .await
        .expect("the worker reads the delegated part");
    assert_eq!(
        refusal(
            "the chair as the decider of a part the declaration does not name",
            worker_register
                .input(mob.request(WorkRegisterInput::bind_decider(
                    part.responsibility.id.clone(),
                    part.responsibility.version,
                    mob.to(&chair),
                    scope(&["release.cut"]),
                )))
                .await,
        ),
        WorkRegisterRefusal::AuthorityNotLive
    );

    // The decider's grant and its source are the declared ones: the
    // reference is the row's (the name at the row's generation), the source
    // the host's declaration of the name.
    let declared = recorded_grant(&chair_row);
    assert_eq!(
        declared.reference,
        grant_name(&format!("release-chair@{}", chair_row.generation))
    );
    let read = liaison_register.readback(&plan.id).await.expect("readback");
    let binding = read.responsibility.decider.clone().expect("a decider");
    assert_eq!(binding.party, chair_party);
    assert_eq!(binding.scope, scope(&["release.cut", "release.scope"]));
    assert_eq!(binding.grant, declared);

    // A proposal, a ruling with an exception, and a ruling that replaces it.
    let affects = vec![plan.work.clone(), migration.clone()];
    let first = plan
        .by(
            "the liaison proposes",
            &mob,
            &liaison_register,
            |id, version| {
                WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
                    .affecting(affects)
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    // The responsible party is not the decider, and the host is not asked.
    assert_eq!(
        plan.refused(
            "the liaison rules",
            &mob,
            &liaison,
            &liaison_register,
            WorkRegisterInput::rule(
                plan.id.clone(),
                plan.version,
                first.clone(),
                WorkVerdict::Approved,
                "Cut on Friday.",
            ),
        )
        .await,
        WorkRegisterRefusal::NotTheDecider
    );
    let about = migration.clone();
    let first_ruling = plan
        .by("the chair rules", &mob, &chair_register, |id, version| {
            WorkRegisterInput::rule(id, version, first, WorkVerdict::Approved, "Cut on Friday.")
                .with_exception(WorkRulingException::about(
                    about,
                    "The migration ships a week later.",
                ))
        })
        .await
        .ruling_id
        .expect("a ruling");
    let affects = vec![plan.work.clone(), migration.clone()];
    let second = plan
        .by(
            "the liaison proposes again",
            &mob,
            &liaison_register,
            |id, version| {
                WorkRegisterInput::propose(
                    id,
                    version,
                    scope(&["release.cut"]),
                    "The migration slipped. Still Friday?",
                )
                .affecting(affects)
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    let replaced = first_ruling.clone();
    let frozen = migration.clone();
    let second_ruling = plan
        .by(
            "the chair rules again",
            &mob,
            &chair_register,
            |id, version| {
                WorkRegisterInput::rule(
                    id,
                    version,
                    second,
                    WorkVerdict::Rejected,
                    "No cut this week.",
                )
                .with_exception(WorkRulingException::general("Hotfixes still ship."))
                .with_exception(WorkRulingException::about(
                    frozen,
                    "The migration is frozen.",
                ))
                .superseding(replaced)
            },
        )
        .await
        .ruling_id
        .expect("a ruling");

    // The liaison's seat ends: the mob places the liaison again. The later seat
    // shares the name and nothing else. It reads nothing and takes nothing
    // over, and neither does the seat that ended.
    mob.respawn(&liaison).await;
    let later_register = mob.register_of(&liaison);
    let later_liaison = mob.party(&liaison).await;
    assert_ne!(later_liaison, first_liaison);
    for (who, register) in [
        ("the later seat", &later_register),
        ("a stranger", &mob.register_of(&outsider)),
    ] {
        assert_eq!(
            refusal(who, register.readback(&plan.id).await),
            WorkRegisterRefusal::ResponsibilityNotFound,
            "{who} reads nothing"
        );
        assert_eq!(
            refusal(who, register.succession_for_work(&plan.work).await),
            WorkRegisterRefusal::ResponsibilityNotFound,
            "{who} reads no version"
        );
        assert_eq!(
            plan.refused(
                who,
                &mob,
                &chair,
                register,
                WorkRegisterInput::take_over(plan.work.clone(), plan.version),
            )
            .await,
            WorkRegisterRefusal::NotTheSuccessor,
            "{who} does not succeed"
        );
    }

    // The host declares the succession, on the mob's own record that the
    // earlier seat ended. The row pins the later member's seat.
    let recorded = mob
        .record_succession(
            &plan.work,
            &first_liaison,
            &liaison,
            WorkDeclaredSuccessionBasis::SeatEnded,
        )
        .expect("the host declares the succession");
    assert_eq!(recorded, later_liaison);
    // It is for that seat only.
    assert_eq!(
        refusal(
            "a stranger after the record",
            mob.register_of(&outsider)
                .succession_for_work(&plan.work)
                .await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    // The successor was in none of the inputs: what it must name it reads
    // from the register, and no more than that before it takes over.
    let found = later_register
        .succession_for_work(&plan.work)
        .await
        .expect("the successor reads the version");
    assert_eq!((&found.responsibility, &found.work), (&plan.id, &plan.work));
    assert_eq!(found.version, plan.version);
    assert_eq!(
        refusal(
            "before the take-over",
            later_register.readback(&plan.id).await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    let work = plan.work.clone();
    let taken = plan
        .by("the successor takes over", &mob, &later_register, |_, _| {
            WorkRegisterInput::take_over(work, found.version)
        })
        .await;
    assert_eq!(taken.step, WorkRegisterStep::TakeOver);

    // The four reads, by the successor, from the register alone.
    let stands = later_register
        .readback_for_work(&plan.work)
        .await
        .expect("the successor reads what stands");
    assert_eq!(stands.reader_role, WorkRegisterRole::Responsible);
    assert_eq!(stands.responsibility.responsible, later_liaison);
    assert_eq!(
        stands
            .responsibility
            .predecessors
            .iter()
            .map(|tenure| tenure.party.clone())
            .collect::<Vec<_>>(),
        vec![first_liaison.clone()]
    );
    // 1. The replaced ruling is superseded by the one that replaced it.
    assert_eq!(
        stands
            .superseded
            .iter()
            .map(|read| (
                read.ruling.id.clone(),
                read.ruling.state,
                read.ruling.superseded_by.clone()
            ))
            .collect::<Vec<_>>(),
        vec![(
            first_ruling.clone(),
            WorkRulingState::Superseded,
            Some(second_ruling.clone())
        )]
    );
    // 2. That one is operative, with its exceptions.
    assert_eq!(
        stands
            .operative
            .iter()
            .map(|read| (read.ruling.id.clone(), read.ruling.state))
            .collect::<Vec<_>>(),
        vec![(second_ruling.clone(), WorkRulingState::Operative)]
    );
    assert_eq!(
        stands
            .operative_exceptions()
            .map(|(ruling, exception)| (ruling.clone(), exception.clone()))
            .collect::<Vec<_>>(),
        vec![
            (
                second_ruling.clone(),
                WorkRulingException::general("Hotfixes still ship.")
            ),
            (
                second_ruling.clone(),
                WorkRulingException::about(migration.clone(), "The migration is frozen.")
            ),
        ]
    );
    // 3. The decider's grant and its source are the declared ones, at the
    //    binding and at each ruling.
    let binding = stands.responsibility.decider.clone().expect("a decider");
    assert_eq!(binding.party, chair_party);
    assert_eq!(binding.grant, declared);
    for ruling in [&stands.superseded[0].ruling, &stands.operative[0].ruling] {
        assert_eq!(ruling.decider.party, chair_party);
        assert_eq!(ruling.grant, declared);
        assert_eq!(
            ruling.grant.source,
            WorkGrantSource::host_declaration("release-chair").expect("source")
        );
    }
    // 4. A seat that shares only the name is no successor: the seat that
    //    ended, and a seat the mob places the liaison in after this one.
    mob.respawn(&liaison).await;
    let third_register = mob.register_of(&liaison);
    for (who, register) in [
        ("the first seat", &liaison_register),
        ("a third seat", &third_register),
    ] {
        assert_eq!(
            refusal(who, register.readback(&plan.id).await),
            WorkRegisterRefusal::ResponsibilityNotFound,
            "{who} reads nothing"
        );
        assert_eq!(
            refusal(who, register.succession_for_work(&plan.work).await),
            WorkRegisterRefusal::ResponsibilityNotFound,
            "{who} reads no version"
        );
        assert_eq!(
            plan.refused(
                who,
                &mob,
                &chair,
                register,
                WorkRegisterInput::take_over(plan.work.clone(), plan.version),
            )
            .await,
            WorkRegisterRefusal::NotTheSuccessor,
            "{who} does not succeed"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_decision_digest_rechecks_disclosure_and_seat_after_read() {
    use crate::work_register_host::{MemberDecisionDigest, MemberWorkRegisterTools};

    let (mob, meanwhile) = watched_mob("digest-seat").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let graph = mob.graph_of(&liaison);
    let register = mob.register_of(&liaison);
    let mut plan = Plan::opened(&mob, &liaison).await;
    mob.declare("chair", &chair, &plan.work, &["release.cut"]);
    plan.by("bind", &mob, &register, |id, v| {
        WorkRegisterInput::bind_decider(id, v, mob.to(&chair), scope(&["release.cut"]))
    })
    .await;
    let proposal = plan
        .by("propose", &mob, &register, |id, v| {
            WorkRegisterInput::propose(id, v, scope(&["release.cut"]), "Release?")
        })
        .await
        .proposal_id
        .unwrap();
    plan.by("rule", &mob, &mob.register_of(&chair), |id, v| {
        WorkRegisterInput::rule(id, v, proposal, WorkVerdict::Rejected, "Hold.")
    })
    .await;
    let allowed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let policy = allowed.clone();
    let session = meerkat_core::SessionId::new();
    let input = meerkat_core::lifecycle::InputId::new();
    let expected = (mob.key_of(&liaison), session.clone(), input.clone());
    let digest = MemberDecisionDigest {
        actor: graph.bound_actor().unwrap().clone(),
        register: MemberWorkRegisterTools {
            offer_tools: false,
            store: mob.register.clone(),
            facts: Arc::new(Watched {
                own: mob.handle.work_register_host_facts(),
                meanwhile: meanwhile.clone(),
            }),
            select: Some(Arc::new(move |member, session, input| {
                assert_eq!(
                    (member, session, input),
                    (&expected.0, &expected.1, &expected.2)
                );
                policy.load(Ordering::SeqCst).then(|| {
                    (
                        plan.work.clone(),
                        WorkDecisionTopic::new("release.cut").unwrap(),
                    )
                })
            })),
        },
    };
    assert!(digest.current(&graph, &session, &input).await.is_some());
    let revoked = allowed.clone();
    meanwhile.after_answer("seat", move || async move {
        revoked.store(false, Ordering::SeqCst);
    });
    assert!(digest.current(&graph, &session, &input).await.is_none());
    allowed.store(true, Ordering::SeqCst);
    let handle = mob.handle.clone();
    meanwhile.after_answer("seat", move || async move {
        handle.respawn(liaison, None).await.unwrap();
    });
    assert!(digest.current(&graph, &session, &input).await.is_none());
    assert!(digest.current(&graph, &session, &input).await.is_none());
}

/// Only the seat the mob seats now opens a responsibility: a member's
/// service from a seat that ended opens nothing, and the seat the mob
/// places the member in afterwards opens, as that party.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_only_the_seat_the_mob_seats_now_opens_a_responsibility() {
    let (mob, meanwhile) = watched_mob("register-open").await;
    let liaison = member("liaison");
    mob.spawn(&[&liaison]).await;
    let first = mob.register_of(&liaison);
    let work = mob.held_item(&liaison, "release plan").await;
    let open = || mob.request(WorkRegisterInput::open(work.clone()));

    // The seat is replaced between the mob's answer and the commit.
    {
        let handle = mob.handle.clone();
        let liaison = liaison.clone();
        meanwhile.after_answer("seat", move || async move {
            handle
                .respawn(liaison, None)
                .await
                .expect("respawn the member");
        });
    }
    assert_eq!(
        refusal(
            "an open whose seat ended meanwhile",
            first.input(open()).await
        ),
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::NotCurrent)),
        "the hold read the seat again and ran no commit"
    );
    assert_eq!(mob.steps(&liaison).await, 0);

    // The earlier seat opens nothing; the seat the mob seats now opens.
    assert_eq!(
        refusal("an open from the ended seat", first.input(open()).await),
        WorkRegisterRefusal::AuthorityNotLive
    );
    let second = mob.register_of(&liaison);
    let opened = committed("an open from the current seat", second.input(open()).await);
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::Held)),
        "the open is held on the opener's own seat"
    );
    let read = second
        .readback(&opened.responsibility_id)
        .await
        .expect("readback");
    assert_eq!(read.responsibility.responsible, mob.party(&liaison).await);
    assert_eq!(
        refusal(
            "the ended seat reads",
            first.readback(&opened.responsibility_id).await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_member_terms_survive_commit_and_once_is_spendable() {
    use meerkat::{
        WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionSubject, WorkDecisionSubjectId,
        WorkDecisionTerms,
    };

    let mob = RegisterMob::new("register-member-terms").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let liaison_register = mob.register_of(&liaison);
    let chair_register = mob.register_of(&chair);
    let mut plan = Plan::opened(&mob, &liaison).await;
    let terms = WorkDecisionTerms {
        authority: WorkDecisionAuthority::DelegatedAgent {
            grant_ends_at: chrono::Utc::now() + chrono::Duration::hours(1),
        },
        subject: WorkDecisionSubject::Mob(WorkDecisionSubjectId::new(mob.mob()).expect("mob")),
        duration: WorkDecisionDuration::Once,
        expires_at: None,
        review_at: None,
    };
    let grant = mob.grant_declaration("release-chair", &chair, &plan.work, &["release.cut"]);
    let once = grant
        .clone()
        .with_terms(terms.clone())
        .expect("finite delegation");
    let row = mob.host.declare(&once).expect("declared");
    assert_eq!(mob.host.declare(&once), Ok(row.clone()));
    assert_eq!(
        mob.host.declare(&grant),
        Err(WorkDeclaredRowsRefusal::NameInUse)
    );
    let facts = mob.handle.work_register_host_facts();
    let party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);
    // A host image with two overlapping rows cannot fall back to an earlier bare grant.
    mob.declare("aaa", &chair, &plan.work, &["release.cut", "release.other"]);
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::NotKnown);
    assert_eq!(
        facts.decision_grant(&party, &plan.work, &cut).await,
        WorkDecisionGrantAnswer::NotKnown
    );
    assert!(mob.withdraw_grant("aaa"));
    plan.by("bind", &mob, &liaison_register, |id, v| {
        WorkRegisterInput::bind_decider(id, v, mob.to(&chair), cut.clone())
    })
    .await;
    let proposal = plan
        .by("propose", &mob, &liaison_register, |id, v| {
            WorkRegisterInput::propose(id, v, cut.clone(), "Cut on Friday?")
        })
        .await
        .proposal_id
        .expect("proposal");
    let ruling = plan
        .by("rule", &mob, &chair_register, |id, v| {
            WorkRegisterInput::rule(id, v, proposal, WorkVerdict::Approved, "Cut on Friday.")
        })
        .await
        .ruling_id
        .expect("ruling");
    plan.by("spend", &mob, &chair_register, |id, v| {
        WorkRegisterInput::spend(id, v, ruling, "release-1")
    })
    .await;
    let read = chair_register.readback(&plan.id).await.expect("readback");
    assert_eq!(read.spent[0].ruling.grant.terms(), Some(&terms));

    // A cold load can include historical conventions. They no longer grant a decision.
    assert!(mob.withdraw_grant("release-chair"));
    let expired = grant
        .with_terms(WorkDecisionTerms {
            authority: WorkDecisionAuthority::AgentConvention,
            review_at: Some(chrono::Utc::now() - chrono::Duration::seconds(1)),
            ..terms
        })
        .expect("historical");
    let old = mob.host.declare(&expired).expect("row");
    assert_eq!(
        mob.standing(&old),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::Expired)
    );
    assert_eq!(
        facts.decision_grant(&party, &plan.work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted
    );
}

/// A restricted row whose deadline has passed is still an overlapping
/// declaration. Neither grant may win by name. Once their seat ends,
/// neither ambiguity nor expiry hides the recorded end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_conflict_outranks_expiry_but_not_a_replaced_seat() {
    use meerkat::{
        WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionSubject, WorkDecisionSubjectId,
        WorkDecisionTerms,
    };

    let mob = RegisterMob::new("register-conflict").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let plan = Plan::opened(&mob, &liaison).await;
    let party = mob.party(&chair).await;
    let facts = mob.handle.work_register_host_facts();
    let cut = scope(&["release.cut"]);
    let expired = mob
        .grant_declaration("middle", &chair, &plan.work, &["release.cut"])
        .with_terms(WorkDecisionTerms {
            authority: WorkDecisionAuthority::AgentConvention,
            subject: WorkDecisionSubject::Mob(WorkDecisionSubjectId::new(mob.mob()).expect("mob")),
            duration: WorkDecisionDuration::Once,
            expires_at: None,
            review_at: Some(chrono::Utc::now() - chrono::Duration::hours(1)),
        })
        .expect("historical terms");
    let restricted = mob.host.declare(&expired).expect("restricted");
    for name in ["aaa", "zzz"] {
        let broad = mob
            .declare_row(name, &chair, &plan.work, &["release.cut", "release.other"])
            .expect("broad");
        for row in [&restricted, &broad] {
            assert_eq!(mob.standing(row), MobWorkDeclaredRowStanding::NotKnown);
        }
        assert_eq!(
            facts.decision_grant(&party, &plan.work, &cut).await,
            WorkDecisionGrantAnswer::NotKnown
        );
        assert!(mob.withdraw_grant(name));
        assert_eq!(
            mob.standing(&restricted),
            MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::Expired)
        );
    }
    let broad = mob
        .declare_row("legacy", &chair, &plan.work, &["release.cut"])
        .expect("broad");
    mob.respawn(&chair).await;
    let replacement = mob.party(&chair).await;
    assert_ne!(party, replacement);
    for row in [&restricted, &broad] {
        assert_eq!(
            mob.standing(row),
            MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded)
        );
    }
    for holder in [&party, &replacement] {
        assert_eq!(
            facts.decision_grant(holder, &plan.work, &cut).await,
            WorkDecisionGrantAnswer::NotGranted
        );
    }
}

/// A ruling stands on the grant as the host declares it at the commit: a
/// declaration withdrawn before the question, withdrawn between the
/// question and the commit, or made again under another name in between,
/// writes nothing; and the decider's later seat is not the decider.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_ruling_is_written_only_while_the_mob_still_gives_the_grant() {
    let (mob, meanwhile) = watched_mob("register-grant").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let liaison_register = mob.register_of(&liaison);
    let chair_register = mob.register_of(&chair);
    let first_chair = mob.party(&chair).await;
    let mut plan = Plan::opened(&mob, &liaison).await;
    mob.declare("release-chair", &chair, &plan.work, &["release.cut"]);
    let to_chair = mob.to(&chair);
    plan.by(
        "the liaison binds the chair",
        &mob,
        &liaison_register,
        |id, v| WorkRegisterInput::bind_decider(id, v, to_chair, scope(&["release.cut"])),
    )
    .await;
    let proposal = plan
        .by(
            "the liaison proposes",
            &mob,
            &liaison_register,
            |id, version| {
                WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    let id = plan.id.clone();
    let rule = |version| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            proposal.clone(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        )
    };
    let name = "release-chair";

    // Withdrawn between the mob's answer and the commit.
    {
        let host = Arc::clone(&mob.host);
        let slot = mob.grant_slot(name);
        meanwhile.before_hold(move || {
            assert!(host.withdraw(&slot), "the host withdraws");
        });
    }
    assert_eq!(
        plan.refused(
            "a ruling whose grant was withdrawn meanwhile",
            &mob,
            &liaison,
            &chair_register,
            rule(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::NotCurrent)),
        "the answer was a grant, and the hold read it again"
    );
    // Withdrawn before the question: the chair is still the recorded
    // decider, and the record alone admits nothing.
    assert_eq!(
        plan.refused(
            "a ruling with no declaration",
            &mob,
            &liaison,
            &chair_register,
            rule(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    // Declared again under the first name, then made again under another
    // name between the answer and the commit: the same right under another
    // name is not the grant that was answered.
    mob.declare(name, &chair, &plan.work, &["release.cut"]);
    {
        let host = Arc::clone(&mob.host);
        let slot = mob.grant_slot(name);
        let renewed = mob.grant_declaration(
            "release-chair-renewed",
            &chair,
            &plan.work,
            &["release.cut"],
        );
        meanwhile.before_hold(move || {
            assert!(host.withdraw(&slot), "the host withdraws");
            host.declare(&renewed).expect("the host declares again");
        });
    }
    assert_eq!(
        plan.refused(
            "a ruling whose grant was made again under another name meanwhile",
            &mob,
            &liaison,
            &chair_register,
            rule(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    // The same input now commits, on the grant the mob answers now.
    let version = plan.version;
    let ruled = plan
        .by("the chair rules", &mob, &chair_register, |_, _| {
            rule(version)
        })
        .await;
    let stored = mob
        .register
        .ruling(
            mob.graph_of(&liaison).default_realm_id(),
            mob.graph_of(&liaison).default_namespace(),
            &ruled.ruling_id.expect("a ruling"),
        )
        .await
        .expect("the store reads")
        .expect("the ruling");
    let renewed = mob
        .host
        .row_in(&mob.grant_slot("release-chair-renewed"))
        .expect("the record holds the grant the host declared meanwhile");
    assert_eq!(
        stored.grant,
        recorded_grant(&renewed),
        "a ruling rests on the grant the host declares at the ruling"
    );
    assert_eq!(
        stored.grant.source,
        WorkGrantSource::host_declaration("release-chair-renewed").expect("source")
    );

    // A second proposal for the chair to rule on.
    let second = plan
        .by(
            "the liaison proposes again",
            &mob,
            &liaison_register,
            |id, v| {
                WorkRegisterInput::propose(id, v, scope(&["release.cut"]), "And the week after?")
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    let again = |version| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            second.clone(),
            WorkVerdict::Approved,
            "The week after.",
        )
    };
    // The host narrows the declaration under its name, after the decider
    // was bound and has ruled. A name that holds a row of another authority
    // whose seat stands is not declared over: the host withdraws the row
    // and declares the narrower one, which is another row of another
    // generation. The binding and the earlier ruling stand in the register,
    // and the next ruling asks the host again and is refused.
    assert_eq!(
        mob.declare_row(
            "release-chair-renewed",
            &chair,
            &plan.work,
            &["release.scope"]
        ),
        Err(WorkDeclaredRowsRefusal::NameInUse),
        "a declaration of another authority does not replace a row whose seat stands"
    );
    assert!(mob.withdraw_grant("release-chair-renewed"));
    mob.declare(
        "release-chair-renewed",
        &chair,
        &plan.work,
        &["release.scope"],
    );
    assert_eq!(
        plan.refused(
            "a ruling after the declaration was narrowed under its name",
            &mob,
            &liaison,
            &chair_register,
            again(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert!(mob.withdraw_grant("release-chair-renewed"));
    let widened = mob
        .declare_row(
            "release-chair-renewed",
            &chair,
            &plan.work,
            &["release.cut"],
        )
        .expect("the host declares the wider grant again");
    assert!(
        widened.generation > renewed.generation,
        "a grant declared again under its name is another row, of a later generation"
    );
    // The chair's seat ends between the answer and the commit of its next
    // ruling: the declaration is held by the seat it was answered for, and
    // that seat is gone.
    {
        let handle = mob.handle.clone();
        let chair = chair.clone();
        meanwhile.after_answer("grant", move || async move {
            handle
                .respawn(chair, None)
                .await
                .expect("respawn the member");
        });
    }
    assert_eq!(
        plan.refused(
            "a ruling whose decider's seat ended meanwhile",
            &mob,
            &liaison,
            &chair_register,
            again(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::NotCurrent))
    );
    // The ended seat holds no grant, and the chair's later seat is not the
    // party the register bound: a name carries neither.
    assert_eq!(
        plan.refused(
            "a ruling from the decider's ended seat",
            &mob,
            &liaison,
            &chair_register,
            again(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        plan.refused(
            "a ruling from the later seat of the decider's name",
            &mob,
            &liaison,
            &mob.register_of(&chair),
            again(plan.version),
        )
        .await,
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    // What the mob answers of the two seats, asked directly: the
    // declaration is held by the seat the chair sat in when the host
    // declared it, and by no other. That seat has ended, and the seat the
    // mob placed the chair in afterwards holds nothing by it.
    let facts = mob.handle.work_register_host_facts();
    let cut = scope(&["release.cut"]);
    assert_eq!(
        facts.decision_grant(&first_chair, &plan.work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "the ended seat holds no grant"
    );
    assert_eq!(
        facts
            .decision_grant(&mob.party(&chair).await, &plan.work, &cut)
            .await,
        WorkDecisionGrantAnswer::NotGranted,
        "a later seat of the declared member holds nothing by the declaration"
    );
    // The host declares again: the grant is pinned to the seat the chair
    // sits in now, which holds it, and the ended seat still holds nothing.
    let pinned = mob.declare(
        "release-chair-renewed",
        &chair,
        &plan.work,
        &["release.cut"],
    );
    assert_eq!(pinned, mob.party(&chair).await);
    assert_ne!(pinned, first_chair);
    assert!(
        matches!(
            facts.decision_grant(&pinned, &plan.work, &cut).await,
            WorkDecisionGrantAnswer::Granted(_)
        ),
        "the seat the host declared for holds the grant"
    );
    assert_eq!(
        facts.decision_grant(&first_chair, &plan.work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted
    );
}

/// An answer that changed between the question and the commit writes
/// nothing, for each kind of answer a register input stands on: a named
/// member's seat, a succession the host withdrew, and the seat of the
/// later party of a succession.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_answer_that_changed_before_the_hold_writes_nothing() {
    let (mob, meanwhile) = watched_mob("register-changed").await;
    let (liaison, worker) = (member("liaison"), member("worker"));
    mob.spawn(&[&liaison, &worker]).await;
    let liaison_register = mob.register_of(&liaison);
    let mut plan = Plan::opened(&mob, &liaison).await;
    let first_liaison = mob.party(&liaison).await;
    let respawn_after = |question: &'static str, who: &AgentIdentity| {
        let handle = mob.handle.clone();
        let who = who.clone();
        meanwhile.after_answer(question, move || async move {
            handle.respawn(who, None).await.expect("respawn the member");
        });
    };

    // A named participant: its seat.
    let (id, work) = (plan.id.clone(), plan.work.clone());
    let name = |version| {
        WorkRegisterInput::name(
            id.clone(),
            version,
            mob.to(&worker),
            WorkParticipantRole::Consulted,
        )
    };
    respawn_after("seat", &worker);
    assert_eq!(
        plan.refused(
            "a participant whose seat ended meanwhile",
            &mob,
            &liaison,
            &liaison_register,
            name(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::NotCurrent))
    );
    let version = plan.version;
    plan.by(
        "the same naming, of the seat the mob seats now",
        &mob,
        &liaison_register,
        |_, _| name(version),
    )
    .await;
    assert_eq!(
        liaison_register
            .readback(&plan.id)
            .await
            .expect("readback")
            .responsibility
            .participants
            .iter()
            .map(|participant| participant.party.clone())
            .collect::<Vec<_>>(),
        vec![mob.party(&worker).await],
        "the participant is pinned to the seat the mob answered at the commit"
    );

    // A take-over: the succession, withdrawn between the answer and the
    // commit.
    mob.respawn(&liaison).await;
    let second = mob.register_of(&liaison);
    let second_liaison = mob
        .record_succession(
            &plan.work,
            &first_liaison,
            &liaison,
            WorkDeclaredSuccessionBasis::SeatEnded,
        )
        .expect("the host declares the succession");
    {
        let host = Arc::clone(&mob.host);
        let slot = mob.succession_slot(&plan.work, &first_liaison, &liaison);
        meanwhile.before_hold(move || {
            assert!(host.withdraw(&slot), "the host withdraws");
        });
    }
    let take_over = |version| WorkRegisterInput::take_over(work.clone(), version);
    assert_eq!(
        plan.refused(
            "a take-over whose succession was withdrawn meanwhile",
            &mob,
            &worker,
            &second,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::NotCurrent))
    );

    // The same succession on record again, and the later party's seat ends
    // between the use, which the host wrote, and the commit: the used row
    // names a seat that is gone, and the seat after it is named by no row.
    assert_eq!(
        mob.record_succession(
            &plan.work,
            &first_liaison,
            &liaison,
            WorkDeclaredSuccessionBasis::SeatEnded,
        ),
        Ok(second_liaison.clone()),
        "the host declares the succession again"
    );
    respawn_after("use", &liaison);
    assert_eq!(
        plan.refused(
            "a take-over whose seat ended meanwhile",
            &mob,
            &worker,
            &second,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        meanwhile.last_hold(),
        Some((1, WorkOrderHoldAnswer::NotCurrent))
    );
    let third = mob.register_of(&liaison);
    assert_eq!(
        plan.refused(
            "a take-over from a seat the record does not name",
            &mob,
            &worker,
            &third,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::NotTheSuccessor
    );
    // The host declares for the seat the mob seats now: the row that stands
    // in the slot names a seat that ended, so the declaration is taken in
    // its place. That seat takes over, held on the succession.
    let third_liaison = mob
        .record_succession(
            &plan.work,
            &first_liaison,
            &liaison,
            WorkDeclaredSuccessionBasis::SeatEnded,
        )
        .expect("the host declares for the current seat");
    assert_eq!(third_liaison, mob.party(&liaison).await);
    let version = plan.version;
    plan.by("the current seat takes over", &mob, &third, |_, _| {
        take_over(version)
    })
    .await;
    assert_eq!(meanwhile.last_hold(), Some((1, WorkOrderHoldAnswer::Held)));
    assert_eq!(
        third
            .readback(&plan.id)
            .await
            .expect("readback")
            .responsibility
            .responsible,
        third_liaison
    );
}

/// The host moved the work while the earlier party still sits: a take-over
/// by the member it moved the work to, and a ruling of the earlier seat
/// made on the same version, commit exactly once between them, in either
/// order and when both run at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_register_take_over_and_a_ruling_of_the_earlier_seat_on_one_version_commit_once() {
    /// The liaison answers for a plan of its own and is its decider; a
    /// proposal is open; the host moved the plan to the deputy.
    async fn at_the_race(
        mob: &RegisterMob,
        round: usize,
    ) -> (WorkRegisterInput, WorkRegisterInput, u64) {
        let (liaison, deputy) = (member("liaison"), member("deputy"));
        let liaison_register = mob.register_of(&liaison);
        let mut plan = Plan::opened(mob, &liaison).await;
        mob.declare(
            &format!("race-{round}"),
            &liaison,
            &plan.work,
            &["release.cut"],
        );
        let to_liaison = mob.to(&liaison);
        plan.by(
            "the liaison binds itself",
            mob,
            &liaison_register,
            |id, v| WorkRegisterInput::bind_decider(id, v, to_liaison, scope(&["release.cut"])),
        )
        .await;
        let proposal = plan
            .by(
                "the liaison proposes",
                mob,
                &liaison_register,
                |id, version| {
                    WorkRegisterInput::propose(
                        id,
                        version,
                        scope(&["release.cut"]),
                        "Cut on Friday?",
                    )
                },
            )
            .await
            .proposal_id
            .expect("a proposal");
        mob.record_succession(
            &plan.work,
            &mob.party(&liaison).await,
            &deputy,
            WorkDeclaredSuccessionBasis::WorkMoved,
        )
        .expect("the host moves the work");
        (
            WorkRegisterInput::rule(
                plan.id.clone(),
                plan.version,
                proposal,
                WorkVerdict::Approved,
                "Cut on Friday.",
            ),
            WorkRegisterInput::take_over(plan.work.clone(), plan.version),
            plan.version,
        )
    }
    /// Refused by the version: the input was made on `version` and the
    /// responsibility had moved one step on.
    fn stale<T: std::fmt::Debug>(
        step: &str,
        result: &Result<T, WorkRegisterError>,
        version: u64,
    ) -> bool {
        match result {
            Err(WorkRegisterError::Refused(WorkRegisterRefusal::StaleRegisterVersion {
                expected,
                current,
                ..
            })) => {
                assert_eq!(
                    (*expected, *current),
                    (version, version + 1),
                    "{step}: {result:?}"
                );
                true
            }
            _ => false,
        }
    }

    let mob = RegisterMob::new("register-race").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let liaison_register = mob.register_of(&liaison);
    let deputy_register = mob.register_of(&deputy);

    // The earlier seat's ruling first.
    let (rule, take_over, version) = at_the_race(&mob, 0).await;
    let steps = mob.steps(&liaison).await;
    committed(
        "the ruling first",
        liaison_register.input(mob.request(rule)).await,
    );
    let after = deputy_register.input(mob.request(take_over)).await;
    assert!(
        stale("the take-over after it", &after, version),
        "{after:?}"
    );
    assert_eq!(mob.steps(&liaison).await, steps + 1);

    // The take-over first.
    let (rule, take_over, version) = at_the_race(&mob, 1).await;
    let steps = mob.steps(&liaison).await;
    committed(
        "the take-over first",
        deputy_register.input(mob.request(take_over)).await,
    );
    let after = liaison_register.input(mob.request(rule)).await;
    assert!(stale("the ruling after it", &after, version), "{after:?}");
    assert_eq!(mob.steps(&liaison).await, steps + 1);

    // Both at once: one commit, one refusal by the version.
    for round in 2..18 {
        let (rule, take_over, version) = at_the_race(&mob, round).await;
        let steps = mob.steps(&liaison).await;
        let (earlier, later) = (liaison_register.clone(), deputy_register.clone());
        let (ruling, taking) = (mob.request(rule), mob.request(take_over));
        let ruled = tokio::spawn(async move { earlier.input(ruling).await });
        let taken = tokio::spawn(async move { later.input(taking).await });
        let outcomes = [
            ruled.await.expect("the ruling's task"),
            taken.await.expect("the take-over's task"),
        ];
        let commits = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Ok(WorkRegisterOutcome::Committed { .. })))
            .count();
        let stales = outcomes
            .iter()
            .filter(|outcome| stale("at once", outcome, version))
            .count();
        assert_eq!((commits, stales), (1, 1), "round {round}: {outcomes:?}");
        assert_eq!(mob.steps(&liaison).await, steps + 1, "round {round}");
    }
}

// ---------------------------------------------------------------------------
// The busy roster: the hold only tries the roster's read side. While a
// writer has the roster nothing was read, which is "ask again", never "not
// live".
// ---------------------------------------------------------------------------

async fn roster_settled(handle: &MobHandle) {
    let _ = handle.roster().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_input_while_the_roster_is_being_changed_is_answered_ask_again() {
    let mob = RegisterMob::new("register-busy-roster").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let liaison_register = mob.register_of(&liaison);
    let chair_register = mob.register_of(&chair);
    let work = mob.held_item(&liaison, "release plan").await;
    let open = mob.request(WorkRegisterInput::open(work.clone()));

    // An open, held on the opener's seat.
    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(
        refusal(
            "an open while a writer has the roster",
            liaison_register.input(open.clone()).await
        ),
        WorkRegisterRefusal::AuthorityNotKnown,
        "a hold that could not be kept is \"ask again\""
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    let opened = committed(
        "the same open, under the same key, after the writer",
        liaison_register.input(open).await,
    );
    let mut plan = Plan {
        work,
        id: opened.responsibility_id,
        version: opened.responsibility_version,
    };

    // A ruling, held on the decider's grant and seat.
    mob.declare("release-chair", &chair, &plan.work, &["release.cut"]);
    let to_chair = mob.to(&chair);
    plan.by(
        "the liaison binds the chair",
        &mob,
        &liaison_register,
        |id, v| WorkRegisterInput::bind_decider(id, v, to_chair, scope(&["release.cut"])),
    )
    .await;
    let proposal = plan
        .by(
            "the liaison proposes",
            &mob,
            &liaison_register,
            |id, version| {
                WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    let rule = mob.request(WorkRegisterInput::rule(
        plan.id.clone(),
        plan.version,
        proposal,
        WorkVerdict::Approved,
        "Cut on Friday.",
    ));
    let steps = mob.steps(&liaison).await;
    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(
        refusal(
            "a ruling while a writer has the roster",
            chair_register.input(rule.clone()).await
        ),
        WorkRegisterRefusal::AuthorityNotKnown
    );
    // The host's read of a seat's end, which a succession on that basis
    // rests on, reads the roster too, and says so.
    assert_eq!(
        mob.record_succession(
            &plan.work,
            &mob_party_now(&mob, &liaison),
            &chair,
            WorkDeclaredSuccessionBasis::SeatEnded,
        ),
        Err(WorkDeclaredRowsRefusal::SeatNotKnown)
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    assert_eq!(mob.steps(&liaison).await, steps, "nothing was written");
    committed(
        "the same ruling, under the same key, after the writer",
        chair_register.input(rule).await,
    );
}

/// The party `member` is in the seat the mob's own answers give now, read
/// without the actor (the roster is held by the row).
fn mob_party_now(mob: &RegisterMob, member: &AgentIdentity) -> WorkOrderParty {
    let key = mob.key_of(member);
    let state = mob.handle.machine_state_watch_rx.borrow();
    let seat = crate::work_order_host::member_standing(&state, mob.handle.incarnation(), member)
        .seat()
        .expect("the member is seated");
    WorkOrderParty::mob_member(key, seat).expect("the member's party")
}

// ---------------------------------------------------------------------------
// The host's declared rows: who brings them to the mob, what a row gives and
// to which seat, and what a load answers before and after its host has read
// its record.
// ---------------------------------------------------------------------------

/// Only the mob's host is given the writer of the mob's table of declared
/// rows: a handle that acts for an agent, or for a principal that is not
/// the mob's owner, is given none, and there is no other way to write the
/// table. And what the mob answers is read from the table and the member's
/// seat only: a row names one member of one mob, in one seat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_only_the_host_writes_the_mobs_table_of_declared_rows() {
    use crate::control_policy::{CommandAuthority, MobControlPrincipal};

    let mob = RegisterMob::new("register-host-only").await;
    let other = RegisterMob::new("register-host-only-other").await;
    let (liaison, chair, reviewer) = (member("liaison"), member("chair"), member("reviewer"));
    mob.spawn(&[&liaison, &chair, &reviewer]).await;
    other.spawn(&[&chair]).await;
    let work = mob.held_item(&liaison, "release plan").await;
    let facts = mob.handle.work_register_host_facts();
    let chair_party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);

    let not_the_host = [
        (
            "the agent lane",
            mob.handle
                .clone()
                .with_command_authority(CommandAuthority::agent_lane()),
        ),
        (
            "the owner's lane acting for an agent",
            mob.handle
                .clone()
                .with_command_authority(CommandAuthority::principal_for_agent(
                    MobControlPrincipal::Owner,
                )),
        ),
        (
            "another principal",
            mob.handle
                .clone()
                .with_command_authority(CommandAuthority::principal(
                    MobControlPrincipal::External(
                        meerkat_core::auth::PrincipalId::new("visitor").expect("a principal id"),
                    ),
                )),
        ),
    ];
    for (who, handle) in &not_the_host {
        assert_eq!(
            handle.work_declared_rows_writer().map(|_| ()),
            Err(MobWorkRegisterHostError::NotTheHost),
            "{who} is given no writer of the mob's table"
        );
    }
    // A load gives ONE writer. The host of this mob took it where the load
    // began (the fixture's host holds it): a second take is refused on the
    // owner's lane too, so no other code on that lane can bring the table
    // to a record of its own.
    assert_eq!(
        mob.handle.work_declared_rows_writer().map(|_| ()),
        Err(MobWorkRegisterHostError::WriterTaken),
        "a second take of a load's writer is refused"
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "nothing was declared"
    );
    assert_eq!(
        facts
            .succession(&work, &mob.party(&liaison).await, &chair_party)
            .await,
        WorkSuccessionAnswer::DoesNotSucceed,
        "nothing was declared"
    );
    // A row is held by a seat: a declaration for an identity the mob seats
    // nobody under is refused, and does not wait for whoever is placed
    // under that name later.
    let nobody = member("nobody");
    assert_eq!(
        mob.declare_row("release-nobody", &nobody, &work, &["release.cut"]),
        Err(WorkDeclaredRowsRefusal::MemberNotSeated),
        "a declaration for a member nobody is seated as is refused"
    );

    // The host declares. The row is pinned to the seat the chair sits in
    // now, and the mob answers the grant from its table.
    let row = mob
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares the chair");
    assert_eq!(
        row.content.member(),
        &chair_party,
        "the row is pinned to the seat the chair sits in"
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::Granted(recorded_grant(&row))
    );
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::InForce);
    // The same declaration again is the row that stands, at its generation.
    assert_eq!(
        mob.declare_row("release-chair", &chair, &work, &["release.cut"]),
        Ok(row.clone()),
        "the same authority declared again changes nothing"
    );

    // The chair is placed again. The row is held by the seat the chair sat
    // in when the host declared it: the ended seat holds nothing any more,
    // and the later seat holds nothing by it either. The row stays in the
    // record and in the table, and gives nothing.
    mob.respawn(&chair).await;
    let later_chair = mob.party(&chair).await;
    assert_ne!(later_chair, chair_party);
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "the ended seat holds no grant"
    );
    assert_eq!(
        facts.decision_grant(&later_chair, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "a later seat of the declared member holds nothing by the row"
    );
    assert_eq!(
        mob.standing(&row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded),
        "the same member placed again: the row's seat has ended"
    );
    assert_eq!(
        mob.declare_row("release-nobody", &nobody, &work, &["release.cut"]),
        Err(WorkDeclaredRowsRefusal::MemberNotSeated)
    );
    assert_eq!(
        facts.decision_grant(&later_chair, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "a refused declaration wrote nothing"
    );
    // The host declares again. The row in the slot names a seat that ended,
    // so the declaration is taken in its place: another row, of a later
    // generation, pinned to the seat the chair sits in now.
    let later_row = mob
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares for the seat the chair sits in now");
    assert_eq!(later_row.content.member(), &later_chair);
    assert!(later_row.generation > row.generation);
    let granted = WorkDecisionGrantAnswer::Granted(recorded_grant(&later_row));
    assert_ne!(
        recorded_grant(&later_row),
        recorded_grant(&row),
        "a grant declared again under its name has another reference"
    );
    assert_eq!(
        facts.decision_grant(&later_chair, &work, &cut).await,
        granted
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "the ended seat still holds nothing"
    );
    assert_eq!(
        mob.standing(&later_row),
        MobWorkDeclaredRowStanding::InForce
    );
    assert_eq!(
        mob.standing(&row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded),
        "the row that was replaced is for a seat that ended"
    );

    // The answer is for that party, for that work and within that scope,
    // and for nobody and nothing else.
    let elsewhere = mob.held_item(&liaison, "another plan").await;
    let not_granted = [
        (
            "a member of the same profile",
            mob.party(&reviewer).await,
            work.clone(),
            cut.clone(),
        ),
        (
            "a member of that name in another mob",
            other.party(&chair).await,
            work.clone(),
            cut.clone(),
        ),
        (
            "an owner that is no mob member",
            WorkOrderParty::local(WorkOwnerKey::principal("chair").expect("principal"))
                .expect("party"),
            work.clone(),
            cut.clone(),
        ),
        (
            "another work item",
            later_chair.clone(),
            elsewhere,
            cut.clone(),
        ),
        (
            "a wider scope",
            later_chair.clone(),
            work.clone(),
            scope(&["release.cut", "release.budget"]),
        ),
    ];
    for (what, party, work, scope) in &not_granted {
        assert_eq!(
            facts.decision_grant(party, work, scope).await,
            WorkDecisionGrantAnswer::NotGranted,
            "{what} is granted nothing"
        );
    }
    // The image holds this mob's row and no other. Brought to the other
    // mob's table too, it gives that mob nothing: a writer takes the rows
    // of its own mob out of an image.
    {
        let read = mob.host.record().clone();
        let mut run = mob.host.run();
        let speaking = run.speaking();
        let answer = run
            .rows
            .adopt_record(&read, speaking)
            .expect("the machine takes the record");
        assert_eq!(answer.image().rows(), Some(&[later_row.clone()][..]));
        run.bring(answer.image());
        other.host.run().bring(answer.image());
    }
    assert_eq!(
        facts.decision_grant(&later_chair, &work, &cut).await,
        granted,
        "the mob's own table is the image"
    );
    assert_eq!(
        other
            .handle
            .work_register_host_facts()
            .decision_grant(&other.party(&chair).await, &work, &cut)
            .await,
        WorkDecisionGrantAnswer::NotGranted
    );
    assert_eq!(
        other.standing(&later_row),
        MobWorkDeclaredRowStanding::NotKnown,
        "a mob does not say how a row of another mob stands"
    );
    // A seat is read from the mob's machine state, as for work orders.
    let seated = WorkRegisterSeatAnswer::Seated(later_chair.seat().expect("a seat"));
    assert_eq!(facts.member_seat(&mob.key_of(&chair)).await, seated);
    assert_eq!(facts.seat_now(&mob.key_of(&chair)), seated);
    assert_eq!(
        facts.member_seat(&other.key_of(&chair)).await,
        WorkRegisterSeatAnswer::NotSeated
    );

    // Withdrawn, the answer is gone. The mob does not say how a row stands
    // that its table does not hold for the member's current seat: whether
    // it was withdrawn is in the host's record.
    assert!(mob.withdraw_grant("release-chair"));
    assert!(!mob.withdraw_grant("release-chair"));
    assert_eq!(
        facts.decision_grant(&later_chair, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted
    );
    assert_eq!(
        mob.standing(&later_row),
        MobWorkDeclaredRowStanding::NotKnown
    );
}

/// A succession is a row of the host's record, declared on the mob's own
/// record of the earlier seat's end or on the host's statement that it
/// moved the work, for exactly the three it names: the work, the earlier
/// party, and the later member in the seat it held when the host declared
/// it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_succession_is_the_hosts_row_of_one_work_and_two_seats() {
    let mob = RegisterMob::new("register-succession").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let work = mob.held_item(&liaison, "release plan").await;
    let other_work = mob.held_item(&liaison, "another plan").await;
    let facts = mob.handle.work_register_host_facts();
    let first = mob.party(&liaison).await;
    let deputy_party = mob.party(&deputy).await;
    let record = |earlier: &WorkOrderParty, later: &AgentIdentity, basis| {
        mob.record_succession(&work, earlier, later, basis)
    };
    let seat_ended = WorkDeclaredSuccessionBasis::SeatEnded;
    let work_moved = WorkDeclaredSuccessionBasis::WorkMoved;
    let earlier_stands = Err(WorkDeclaredRowsRefusal::EarlierSeatNotEnded);

    // The earlier seat stands: its end is not on the mob's record.
    assert_eq!(record(&first, &deputy, seat_ended), earlier_stands);
    // A seat this mob cannot tell about: a party that is no member, and a
    // generation the mob never placed.
    let principal =
        WorkOrderParty::local(WorkOwnerKey::principal("ops").expect("principal")).expect("party");
    let never_placed = WorkOrderParty::mob_member(
        mob.key_of(&liaison),
        meerkat::WorkMemberSeat::new(mob.handle.incarnation(), 99),
    )
    .expect("party");
    for earlier in [&principal, &never_placed] {
        assert_eq!(record(earlier, &deputy, seat_ended), earlier_stands);
    }
    // The later member must be seated: the row pins its seat.
    assert_eq!(
        record(&first, &member("nobody"), work_moved),
        Err(WorkDeclaredRowsRefusal::MemberNotSeated)
    );
    // And it is a member of a mob: a principal names no seat.
    assert!(
        WorkDeclaration::succession(
            work.clone(),
            first.clone(),
            WorkOwnerKey::principal("ops").expect("principal"),
            work_moved,
        )
        .is_err(),
        "a party that is no mob member is the later party of no succession"
    );
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::DoesNotSucceed,
        "a refused declaration wrote nothing"
    );

    // The liaison is placed again. The later seat shares the name: it
    // succeeds nobody until the host declares it.
    mob.respawn(&liaison).await;
    let second = mob.party(&liaison).await;
    assert_eq!(
        facts.succession(&work, &first, &second).await,
        WorkSuccessionAnswer::DoesNotSucceed,
        "a later generation of the same member does not succeed by its name"
    );
    assert_eq!(
        record(&first, &liaison, seat_ended),
        Ok(second.clone()),
        "the mob's record says the earlier seat ended, and the later seat is pinned"
    );
    // The answer names the row: it carries the generation of the row the
    // record holds for the three.
    let slot = mob.succession_slot(&work, &first, &liaison);
    let second_row = mob.host.row_in(&slot).expect("the record holds the row");
    assert_eq!(
        facts.succession(&work, &first, &second).await,
        WorkSuccessionAnswer::Succeeds {
            generation: second_row.generation
        }
    );
    // Exactly those three.
    for (what, work, earlier, later) in [
        ("another work item", &other_work, &first, &second),
        ("another earlier party", &work, &deputy_party, &second),
        ("another later party", &work, &first, &deputy_party),
        ("the two the other way round", &work, &second, &first),
    ] {
        assert_eq!(
            facts.succession(work, earlier, later).await,
            WorkSuccessionAnswer::DoesNotSucceed,
            "{what} is not on record"
        );
    }
    // The later seat ends too: the row names a seat that is gone, and the
    // seat after it is named by no row. The row stays in the record and
    // gives nothing.
    assert_eq!(second_row.content.member(), &second);
    assert_eq!(
        mob.standing(&second_row),
        MobWorkDeclaredRowStanding::InForce
    );
    mob.respawn(&liaison).await;
    let third = mob.party(&liaison).await;
    for later in [&second, &third] {
        assert_eq!(
            facts.succession(&work, &first, later).await,
            WorkSuccessionAnswer::DoesNotSucceed
        );
    }
    assert_eq!(
        mob.standing(&second_row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded)
    );
    assert_eq!(mob.host.row_in(&slot), Some(second_row.clone()));

    // The host declares again, for the seat the liaison sits in now: the
    // declaration is taken in the place of the row whose seat ended.
    assert_eq!(record(&first, &liaison, seat_ended), Ok(third.clone()));
    let third_row = mob.host.row_in(&slot).expect("the record holds the row");
    assert_eq!(third_row.content.member(), &third);
    assert!(third_row.generation > second_row.generation);
    assert_eq!(
        facts.succession(&work, &first, &third).await,
        WorkSuccessionAnswer::Succeeds {
            generation: third_row.generation
        },
        "a succession recorded again is answered at its own generation"
    );
    assert_eq!(
        facts.succession(&work, &first, &second).await,
        WorkSuccessionAnswer::DoesNotSucceed,
        "the seat that ended still succeeds nobody"
    );

    // The host moved the work: its own statement, whatever the earlier
    // party's seat. Withdrawn, it is gone.
    assert_eq!(
        record(&third, &deputy, work_moved),
        Ok(deputy_party.clone())
    );
    assert!(matches!(
        facts.succession(&work, &third, &deputy_party).await,
        WorkSuccessionAnswer::Succeeds { .. }
    ));
    assert!(mob.withdraw_succession(&work, &third, &deputy));
    assert!(!mob.withdraw_succession(&work, &third, &deputy));
    assert_eq!(
        facts.succession(&work, &third, &deputy_party).await,
        WorkSuccessionAnswer::DoesNotSucceed
    );
}

/// A load of the mob answers from its host's record, and only once the
/// host has brought it. A resumed mob holds no image: a question about a
/// grant or a succession of a member it seats is "not known", a ruling and
/// a take-over are answered "ask again" and write nothing, and the same is
/// so after a read of the record that failed. Once the host has read its
/// record and brought the image, every row whose seat still stands is in
/// force as before the restart, under the same reference, with nothing
/// declared again: a restart is not a grant, and it takes none away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_load_answers_from_the_hosts_record_once_the_host_has_brought_it() {
    let mut mob = RegisterMob::new("register-load").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let mut plan = Plan::opened(&mob, &liaison).await;
    let chair_row = mob
        .declare_row("release-chair", &chair, &plan.work, &["release.cut"])
        .expect("the host declares the chair");
    let liaison_register = mob.register_of(&liaison);
    let to_chair = mob.to(&chair);
    plan.by(
        "the liaison binds the chair",
        &mob,
        &liaison_register,
        |id, v| WorkRegisterInput::bind_decider(id, v, to_chair, scope(&["release.cut"])),
    )
    .await;
    let proposal = plan
        .by(
            "the liaison proposes",
            &mob,
            &liaison_register,
            |id, version| {
                WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    // The liaison is placed again and the host seats the later seat on the
    // plan; the take-over is not made before the restart.
    let first_liaison = mob.party(&liaison).await;
    mob.respawn(&liaison).await;
    let later_liaison = mob
        .record_succession(
            &plan.work,
            &first_liaison,
            &liaison,
            WorkDeclaredSuccessionBasis::SeatEnded,
        )
        .expect("the host declares the succession");
    let succession_row = mob
        .host
        .row_in(&mob.succession_slot(&plan.work, &first_liaison, &liaison))
        .expect("the record holds the succession");
    let chair_party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);
    let granted = WorkDecisionGrantAnswer::Granted(recorded_grant(&chair_row));
    let before = mob.handle.work_register_host_facts();
    assert_eq!(
        before.decision_grant(&chair_party, &plan.work, &cut).await,
        granted
    );
    assert_eq!(
        before
            .succession(&plan.work, &first_liaison, &later_liaison)
            .await,
        WorkSuccessionAnswer::Succeeds {
            generation: succession_row.generation
        }
    );

    // The mob is loaded again, with the same choice of tools. Both members
    // keep their seats. The host has its record and has not read it in
    // this load: the load's table holds no image.
    mob.restart_with(tools_on).await;
    for who in [&liaison, &chair] {
        mob.wake(who).await;
    }
    assert_eq!(mob.party(&chair).await, chair_party);
    assert_eq!(mob.party(&liaison).await, later_liaison);
    let facts = mob.handle.work_register_host_facts();
    let chair_register = mob.register_of(&chair);
    let later_register = mob.register_of(&liaison);
    let id = plan.id.clone();
    let rule = |version| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            proposal.clone(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        )
    };
    // The register's own record is read as before: the chair is still the
    // bound decider.
    assert_eq!(
        chair_register
            .readback(&plan.id)
            .await
            .expect("the decider reads")
            .responsibility
            .decider
            .map(|binding| binding.party),
        Some(chair_party.clone())
    );
    // First with no read at all, then after a read of the record that
    // failed: nothing is known, which is no refusal of the right, and a
    // row's standing is answered "not known" as a value, not as an error.
    for (when, read) in [
        ("before the host read its record", false),
        ("after a read of the record that failed", true),
    ] {
        if read {
            mob.host.cannot_read_its_record();
        }
        assert_eq!(
            facts.decision_grant(&chair_party, &plan.work, &cut).await,
            WorkDecisionGrantAnswer::NotKnown,
            "{when}: the grant is not known"
        );
        assert_eq!(
            facts
                .succession(&plan.work, &first_liaison, &later_liaison)
                .await,
            WorkSuccessionAnswer::NotKnown,
            "{when}: the succession is not known"
        );
        for row in [&chair_row, &succession_row] {
            assert_eq!(
                mob.standing(row),
                MobWorkDeclaredRowStanding::NotKnown,
                "{when}: how a row stands is not known"
            );
        }
        // A seat that is not the member's current one holds nothing,
        // whatever the record holds: that needs no image.
        assert_eq!(
            facts.decision_grant(&first_liaison, &plan.work, &cut).await,
            WorkDecisionGrantAnswer::NotGranted,
            "{when}: an ended seat holds nothing"
        );
        assert_eq!(
            plan.refused(
                "a ruling in a load with no image",
                &mob,
                &chair,
                &chair_register,
                rule(plan.version),
            )
            .await,
            WorkRegisterRefusal::AuthorityNotKnown,
            "{when}: the ruling is answered ask again"
        );
        assert_eq!(
            plan.refused(
                "a take-over in a load with no image",
                &mob,
                &chair,
                &later_register,
                WorkRegisterInput::take_over(plan.work.clone(), plan.version),
            )
            .await,
            WorkRegisterRefusal::AuthorityNotKnown,
            "{when}: the take-over is answered ask again"
        );
    }

    // The host reads its record and brings the image. Nothing is declared
    // again: both rows are in force as before, the grant under the
    // reference it had, and both inputs commit.
    mob.host.reads_its_record();
    assert_eq!(
        facts.decision_grant(&chair_party, &plan.work, &cut).await,
        granted,
        "the grant of the record, at its generation"
    );
    assert_eq!(
        facts
            .succession(&plan.work, &first_liaison, &later_liaison)
            .await,
        WorkSuccessionAnswer::Succeeds {
            generation: succession_row.generation
        }
    );
    for row in [&chair_row, &succession_row] {
        assert_eq!(mob.standing(row), MobWorkDeclaredRowStanding::InForce);
    }
    let version = plan.version;
    plan.by(
        "the ruling, on the record the host brought",
        &mob,
        &chair_register,
        |_, _| rule(version),
    )
    .await;
    let work = plan.work.clone();
    plan.by(
        "the take-over, on the record the host brought",
        &mob,
        &later_register,
        |_, version| WorkRegisterInput::take_over(work, version),
    )
    .await;
}

/// A seat that ended never holds a row again, in each way a seat ends, and
/// a row for a seat that ended stays in the record and gives nothing: a
/// member retired and another placed under its name; a seat of another
/// incarnation of the mob, as the record of a mob made again under its id
/// holds it; and a declaration whose member was placed again between the
/// host's read of its seat and the write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_row_for_a_seat_that_ended_gives_nothing_however_the_seat_ended() {
    let mob = RegisterMob::new("register-ended-seats").await;
    let (liaison, chair, reviewer) = (member("liaison"), member("chair"), member("reviewer"));
    mob.spawn(&[&liaison, &chair, &reviewer]).await;
    let work = mob.held_item(&liaison, "release plan").await;
    let facts = mob.handle.work_register_host_facts();
    let cut = scope(&["release.cut"]);
    let seat_ended =
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded);

    // Retired, and another member placed under the name.
    let first_chair = mob.party(&chair).await;
    let row = mob
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares the chair");
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::InForce);
    mob.retire(&chair).await;
    assert_eq!(
        mob.standing(&row),
        seat_ended,
        "the retirement is on the mob's record"
    );
    assert_eq!(
        facts.decision_grant(&first_chair, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted
    );
    mob.spawn(&[&chair]).await;
    let second_chair = mob.party(&chair).await;
    assert_ne!(second_chair, first_chair);
    assert_eq!(mob.standing(&row), seat_ended);
    for party in [&first_chair, &second_chair] {
        assert_eq!(
            facts.decision_grant(party, &work, &cut).await,
            WorkDecisionGrantAnswer::NotGranted,
            "a member placed under a retired member's name holds nothing by its row"
        );
    }
    let second_row = mob
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares for the member placed under the name");
    assert_eq!(second_row.content.member(), &second_chair);
    assert_eq!(
        facts.decision_grant(&second_chair, &work, &cut).await,
        WorkDecisionGrantAnswer::Granted(recorded_grant(&second_row))
    );

    // A seat of another incarnation of the mob: what the record of a mob
    // made again under its id holds from the mob before. The member and
    // the generation number are the same; the incarnation is not.
    let again = RegisterMob::new("register-ended-incarnation").await;
    again.spawn(&[&liaison, &chair]).await;
    let work = again.held_item(&liaison, "release plan").await;
    let facts = again.handle.work_register_host_facts();
    let chair_now = again.party(&chair).await;
    let seat_now = chair_now.seat().expect("a seat");
    let seat_before = meerkat::WorkMemberSeat::new(
        crate::tests::fresh_live_incarnation().incarnation(),
        seat_now.member_generation,
    );
    assert_ne!(seat_before, seat_now);
    let chair_before =
        WorkOrderParty::mob_member(again.key_of(&chair), seat_before).expect("party");
    let row_before = WorkDeclaredRow::new(
        WorkDeclaredContent::Grant(
            WorkDeclaredGrant::new(
                grant_name("release-chair"),
                chair_before.clone(),
                work.clone(),
                cut.clone(),
            )
            .expect("a grant"),
        ),
        1,
    );
    again.host.record_holds(1, vec![row_before.clone()]);
    again.host.reads_its_record();
    assert_eq!(
        again.standing(&row_before),
        seat_ended,
        "a seat of another incarnation under the mob's id has ended"
    );
    for party in [&chair_before, &chair_now] {
        assert_eq!(
            facts.decision_grant(party, &work, &cut).await,
            WorkDecisionGrantAnswer::NotGranted,
            "a row of the mob before gives nothing to a seat of this one"
        );
    }
    let row_now = again
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares for the mob that stands");
    assert_eq!(row_now.content.member(), &chair_now);
    assert_eq!(row_now.generation, 2);
    assert_eq!(
        facts.decision_grant(&chair_now, &work, &cut).await,
        WorkDecisionGrantAnswer::Granted(recorded_grant(&row_now))
    );

    // Placed again between the host's read of the seat and the write: the
    // declaration is written for the seat the host read, which is gone by
    // then. The row is declared, stands in the record and in the table,
    // and gives nothing to either seat.
    let facts = mob.handle.work_register_host_facts();
    let work = mob.held_item(&liaison, "review plan").await;
    let reviewer_read = mob.party(&reviewer).await;
    let seat_read = facts.seat_now(&mob.key_of(&reviewer));
    assert_eq!(
        seat_read,
        WorkRegisterSeatAnswer::Seated(reviewer_read.seat().expect("a seat"))
    );
    mob.respawn(&reviewer).await;
    let reviewer_now = mob.party(&reviewer).await;
    assert_ne!(reviewer_now, reviewer_read);
    let late = mob
        .host
        .declare_as(
            &mob.grant_declaration("release-reviewer", &reviewer, &work, &["release.cut"]),
            Some(seat_read),
            WRITTEN,
        )
        .expect("the declaration is taken for the seat the host read");
    assert_eq!(late.content.member(), &reviewer_read);
    assert_eq!(
        mob.host.row_in(&mob.grant_slot("release-reviewer")),
        Some(late.clone()),
        "the row is declared"
    );
    assert_eq!(mob.standing(&late), seat_ended);
    for party in [&reviewer_read, &reviewer_now] {
        assert_eq!(
            facts.decision_grant(party, &work, &cut).await,
            WorkDecisionGrantAnswer::NotGranted
        );
    }
}

/// A row whose write has no known outcome is in no image until the record
/// is read again. Meanwhile the mob does not answer it as in force and
/// does not say how it stands, for a declaration and for a withdrawal
/// alike; the next read of the record decides: a declaration that landed
/// is in force, and a withdrawal that did not land leaves the row in force
/// as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_row_of_a_write_with_no_known_outcome_is_not_known_until_the_next_read() {
    let mob = RegisterMob::new("register-open-write").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let work = mob.held_item(&liaison, "release plan").await;
    let facts = mob.handle.work_register_host_facts();
    let chair_party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);
    let declaration = mob.grant_declaration("release-chair", &chair, &work, &["release.cut"]);
    let slot = mob.grant_slot("release-chair");
    let not_answered = |row: &WorkDeclaredRow, when: &str| {
        assert_eq!(
            mob.standing(row),
            MobWorkDeclaredRowStanding::NotKnown,
            "{when}: how the row stands is not known"
        );
    };

    // A declaration whose write landed, and whose call did not say so.
    let row = mob
        .host
        .declare_as(
            &declaration,
            None,
            WriteEnd {
                outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
                landed: true,
            },
        )
        .expect("the declaration is taken");
    not_answered(&row, "a declaration of no known outcome");
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotKnown,
        "a row a write of no known outcome made is not known: it may be the grant"
    );
    mob.host.reads_its_record();
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::InForce);
    let granted = WorkDecisionGrantAnswer::Granted(recorded_grant(&row));
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        granted,
        "the read found the row: the declaration had landed"
    );

    // A withdrawal whose write did not land, and whose call did not say so.
    assert!(mob.host.withdraw_as(
        &slot,
        WriteEnd {
            outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
            landed: false,
        },
    ));
    not_answered(&row, "a withdrawal of no known outcome");
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotKnown,
        "a row under an open withdrawal is not known: never \"not granted\" on a reading not made"
    );
    mob.host.reads_its_record();
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::InForce);
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        granted,
        "the read found the row: the withdrawal had not landed, and the row is the one it was"
    );

    // A withdrawal that landed is the end of the row.
    assert!(mob.host.withdraw_as(
        &slot,
        WriteEnd {
            outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
            landed: true,
        },
    ));
    mob.host.reads_its_record();
    assert_eq!(mob.host.row_in(&slot), None);
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted
    );
}

/// An answer a register input stands on, left out of the image by a write
/// of the record that began between the question and the commit, is not
/// held and is not "changed": the input is told to ask again, and commits
/// once the record is read. And an image the host stated earlier, brought
/// after a later one, changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_hold_under_an_open_write_is_ask_again_and_an_older_image_changes_nothing() {
    let (mob, meanwhile) = watched_mob("register-open-hold").await;
    let (liaison, chair) = (member("liaison"), member("chair"));
    mob.spawn(&[&liaison, &chair]).await;
    let mut plan = Plan::opened(&mob, &liaison).await;
    let row = mob
        .declare_row("release-chair", &chair, &plan.work, &["release.cut"])
        .expect("the host declares the chair");
    let slot = mob.grant_slot("release-chair");
    let liaison_register = mob.register_of(&liaison);
    let chair_register = mob.register_of(&chair);
    let to_chair = mob.to(&chair);
    plan.by(
        "the liaison binds the chair",
        &mob,
        &liaison_register,
        |id, v| WorkRegisterInput::bind_decider(id, v, to_chair, scope(&["release.cut"])),
    )
    .await;
    let proposal = plan
        .by(
            "the liaison proposes",
            &mob,
            &liaison_register,
            |id, version| {
                WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
            },
        )
        .await
        .proposal_id
        .expect("a proposal");
    let id = plan.id.clone();
    let rule = |version| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            proposal.clone(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        )
    };
    let facts = mob.handle.work_register_host_facts();
    let chair_party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);
    let granted = WorkDecisionGrantAnswer::Granted(recorded_grant(&row));

    // The grant is answered. Before the ruling's commit the host begins a
    // withdrawal of the row whose write ends with no known outcome (it did
    // not land): the row is left out of the image, and the hold reads "not
    // known", not "the answer changed".
    {
        let host = Arc::clone(&mob.host);
        let slot = slot.clone();
        meanwhile.before_hold(move || {
            assert!(
                host.withdraw_as(
                    &slot,
                    WriteEnd {
                        outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
                        landed: false,
                    },
                ),
                "the host withdraws"
            );
        });
    }
    assert_eq!(
        plan.refused(
            "a ruling whose grant a write of the record is open over",
            &mob,
            &chair,
            &chair_register,
            rule(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown,
        "ask again, never refused as not granted"
    );
    assert_eq!(
        meanwhile.last_hold().map(|(_, answer)| answer),
        Some(WorkOrderHoldAnswer::CouldNotHold)
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &plan.work, &cut).await,
        WorkDecisionGrantAnswer::NotKnown
    );

    // The host reads its record: the withdrawal had not landed, the row is
    // the one it was, and the same ruling commits.
    mob.host.reads_its_record();
    assert_eq!(
        facts.decision_grant(&chair_party, &plan.work, &cut).await,
        granted
    );
    let version = plan.version;
    plan.by(
        "the same ruling, after the record was read",
        &mob,
        &chair_register,
        |_, _| rule(version),
    )
    .await;

    // The host states an image that holds the row, then withdraws: the
    // image of the write under way leaves the row out. The earlier image,
    // brought after it, is refused as older and puts nothing back.
    let refused_as_older = {
        let read = mob.host.record().clone();
        let mut run = mob.host.run();
        let speaking = run.speaking();
        let earlier = run
            .rows
            .adopt_record(&read, speaking)
            .expect("the machine takes the record")
            .image()
            .clone();
        assert_eq!(earlier.rows(), Some(&[row.clone()][..]));
        run.bring(&earlier);
        let write = match run
            .rows
            .withdraw(&slot)
            .expect("a withdrawal is an input of the machine")
            .expect("a withdrawal is not refused")
        {
            WorkDeclaredWithdrawAnswer::WriteRequested(write) => write,
            other => panic!("a withdrawal is answered {other:?}"),
        };
        assert!(write.image.order() > earlier.order());
        run.bring(&write.image);
        let refused_as_older = run.writer.bring_to(&earlier);
        // The same image again is taken: it changes nothing.
        run.bring(&write.image);
        mob.host.write(&mut run, &write, WRITTEN);
        refused_as_older
    };
    assert_eq!(
        refused_as_older,
        Err(MobWorkRegisterHostError::OlderImage),
        "an image stated before the withdrawal is older than the one that took the row out"
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &plan.work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted,
        "the withdrawn row is gone, and the older image put nothing back"
    );
    assert_eq!(mob.host.row_in(&slot), None);
}

/// A row the image leaves out stands by the machine's reason for it. A
/// succession a take-over used is answered as used, with its generation,
/// and is used once; the same
/// declaration again is another row. A row whose release is owed has no
/// word of its own: its seat's own reading decides, and nothing is known
/// of it while that seat stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_row_the_image_leaves_out_stands_by_its_reason() {
    let mob = RegisterMob::new("register-left-out").await;
    let (liaison, deputy, chair) = (member("liaison"), member("deputy"), member("chair"));
    mob.spawn(&[&liaison, &deputy, &chair]).await;
    let work = mob.held_item(&liaison, "release plan").await;
    let facts = mob.handle.work_register_host_facts();
    let first = mob.party(&liaison).await;
    let deputy_party = mob.party(&deputy).await;
    let chair_party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);
    let work_moved = WorkDeclaredSuccessionBasis::WorkMoved;

    // A used succession.
    assert_eq!(
        mob.record_succession(&work, &first, &deputy, work_moved),
        Ok(deputy_party.clone())
    );
    let slot = mob.succession_slot(&work, &first, &deputy);
    let used_row = mob.host.row_in(&slot).expect("the record holds the row");
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Succeeds {
            generation: used_row.generation
        }
    );
    mob.host.use_succession(&slot, used_row.generation);
    assert_eq!(
        mob.standing(&used_row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::Used),
        "the record holds the row as used"
    );
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Used {
            generation: used_row.generation
        },
        "a used succession says so, with its generation"
    );
    assert_eq!(
        facts
            .use_succession(&work, &first, &deputy_party, used_row.generation)
            .await,
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::AlreadyUsed),
        "a row is used once"
    );
    assert_eq!(mob.host.uses_served(), 0, "the host's door was not asked");
    // The same declaration again is a new row, of a later generation.
    assert_eq!(
        mob.record_succession(&work, &first, &deputy, work_moved),
        Ok(deputy_party.clone())
    );
    let new_row = mob.host.row_in(&slot).expect("the record holds the row");
    assert!(new_row.generation > used_row.generation);
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Succeeds {
            generation: new_row.generation
        }
    );

    // A release that could not read whether a mob stands under the id:
    // the rows are kept and their release is owed. Nothing is known of a
    // row whose seat stands; a row whose seat is known to have ended reads
    // as that.
    let grant_row = mob
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares the chair");
    let incarnation = mob.handle.incarnation();
    let mob_id = mob.handle.mob_id().as_str().to_string();
    mob.host
        .release(&mob_id, incarnation, WorkDeclaredMobStanding::NotKnown);
    for owed in [&grant_row, &new_row] {
        assert_eq!(
            mob.standing(owed),
            MobWorkDeclaredRowStanding::NotKnown,
            "an owed row whose seat stands is not known"
        );
    }
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotKnown
    );
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::NotKnown
    );
    mob.respawn(&chair).await;
    assert_eq!(
        mob.standing(&grant_row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded),
        "an owed row whose seat is known to have ended reads as ended"
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotGranted
    );

    // The release is asked again where the standing reads: the incarnation
    // stands, so its rows are kept and are in the image again.
    mob.host.release(
        &mob_id,
        incarnation,
        WorkDeclaredMobStanding::Stands(incarnation),
    );
    assert_eq!(mob.standing(&new_row), MobWorkDeclaredRowStanding::InForce);
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Succeeds {
            generation: new_row.generation
        }
    );
    assert_eq!(
        mob.standing(&grant_row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded)
    );
}

// ---------------------------------------------------------------------------
// The use of a succession: the write of the host's record that a take-over
// asks for before it is made, served through the host's door.
// ---------------------------------------------------------------------------

/// A take-over asks the mob for the use of the succession it stands on,
/// after the succession was answered and before anything is taken over.
/// The mob finds the row in its own table and asks the host's door with
/// that row's slot and generation; the host's record is written; and the
/// take-over is committed, held on the row standing as used. The tenure it
/// closes records the generation, and the used row says so afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_take_over_uses_its_succession_through_the_hosts_door_first() {
    let (mob, meanwhile) = watched_mob("register-use").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let mut plan = Plan::opened(&mob, &liaison).await;
    let first = mob.party(&liaison).await;
    let deputy_party = mob
        .record_succession(
            &plan.work,
            &first,
            &deputy,
            WorkDeclaredSuccessionBasis::WorkMoved,
        )
        .expect("the host moves the work");
    let slot = mob.succession_slot(&plan.work, &first, &deputy);
    let row = mob.host.row_in(&slot).expect("the record holds the row");
    let facts = mob.handle.work_register_host_facts();
    let deputy_register = mob.register_of(&deputy);

    // A generation the table does not name is no row of this load: the
    // mob says so itself, and the door is not asked.
    assert_eq!(
        facts
            .use_succession(&plan.work, &first, &deputy_party, row.generation + 1)
            .await,
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::NoSuchRow)
    );
    assert_eq!(mob.host.uses_served(), 0);

    // At the hold the table names the row as used already.
    let at_hold = Arc::new(std::sync::Mutex::new(None));
    {
        let seen = Arc::clone(&at_hold);
        let (mob_facts, used) = (facts.clone(), row.clone());
        meanwhile.before_hold(move || {
            *seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(mob_facts.declared_row_standing(&used));
        });
    }
    let asked = meanwhile.questions().len();
    let work = plan.work.clone();
    let taken = plan
        .by(
            "the deputy takes over",
            &mob,
            &deputy_register,
            |_, version| WorkRegisterInput::take_over(work, version),
        )
        .await;
    assert_eq!(taken.step, WorkRegisterStep::TakeOver);
    assert_eq!(
        meanwhile.questions()[asked..],
        ["succession", "use"],
        "the succession, then its use"
    );
    assert_eq!(mob.host.uses_served(), 1, "the door was asked once");
    assert_eq!(
        *at_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(MobWorkDeclaredRowStanding::NotInForce(
            MobWorkDeclaredRowNotInForce::Used
        )),
        "the use is written before the commit is tried"
    );
    assert_eq!(meanwhile.last_hold(), Some((1, WorkOrderHoldAnswer::Held)));
    assert_eq!(
        mob.standing(&row),
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::Used)
    );
    assert_eq!(
        facts.succession(&plan.work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Used {
            generation: row.generation
        }
    );
    let stands = deputy_register
        .readback(&plan.id)
        .await
        .expect("the deputy reads what stands");
    assert_eq!(stands.responsibility.responsible, deputy_party);
    assert_eq!(
        stands
            .responsibility
            .predecessors
            .iter()
            .map(|tenure| (tenure.party.clone(), tenure.succession_generation))
            .collect::<Vec<_>>(),
        vec![(first, Some(row.generation))],
        "the tenure records the generation the take-over was made on"
    );
}

/// Reissuing the same succession to the very same seat changes its
/// generation. Neither a written use nor a recovered use of the previous
/// generation can justify tenure after the replacement.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_reissued_succession_cannot_confirm_the_previous_use() {
    let (mob, meanwhile) = watched_mob("register-reissued").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let mut plan = Plan::opened(&mob, &liaison).await;
    let first = mob.party(&liaison).await;
    let later = mob.party(&deputy).await;
    let register = mob.register_of(&deputy);
    let slot = mob.succession_slot(&plan.work, &first, &deputy);
    let declaration = WorkDeclaration::succession(
        plan.work.clone(),
        first.clone(),
        mob.key_of(&deputy),
        WorkDeclaredSuccessionBasis::WorkMoved,
    )
    .expect("a succession of the deputy");
    let original = mob.host.declare(&declaration).expect("first generation");
    let work = plan.work.clone();
    let take = |version| WorkRegisterInput::take_over(work.clone(), version);
    for lost in [false, true] {
        if lost {
            mob.host.next_use_ends(WriteEnd {
                outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
                landed: true,
            });
            assert_eq!(
                plan.refused(
                    "the second use landed without a known outcome",
                    &mob,
                    &liaison,
                    &register,
                    take(plan.version),
                )
                .await,
                WorkRegisterRefusal::AuthorityNotKnown
            );
        }
        let current = mob.host.row_in(&slot).expect("the current generation");
        let host = Arc::clone(&mob.host);
        let same = declaration.clone();
        meanwhile.before_hold(move || {
            let next = host.declare(&same).expect("declare after a written use");
            assert!(next.generation > current.generation);
        });
        assert_eq!(
            plan.refused(
                "a later generation cannot confirm the earlier use",
                &mob,
                &liaison,
                &register,
                take(plan.version),
            )
            .await,
            WorkRegisterRefusal::AuthorityNotLive
        );
        assert_eq!(
            meanwhile.last_hold(),
            Some((1, WorkOrderHoldAnswer::NotCurrent))
        );
    }

    let fresh = mob.host.row_in(&slot).expect("the replacement");
    assert!(fresh.generation > original.generation);
    plan.by("use the replacement", &mob, &register, |_, version| {
        take(version)
    })
    .await;
    assert_eq!(mob.host.uses_served(), 3);
    let record = register
        .readback(&plan.id)
        .await
        .expect("tenure")
        .responsibility;
    assert_eq!(record.responsible, later);
    assert_eq!(record.predecessors.len(), 1);
    assert_eq!(record.predecessors[0].party, first);
    assert_eq!(
        record.predecessors[0].succession_generation,
        Some(fresh.generation)
    );
}

/// A use that is not written makes no take-over, and each way is told
/// apart. A row whose seat ended is refused by the mob and the door is not
/// asked. A row the host's record no longer holds is refused by the
/// record, whatever the load's table names: the table is never the
/// authority for the write. A write that did not write, and a write with
/// no known outcome, are "ask again": the first leaves the row as it was;
/// after the second the door reads its record once more in the same call
/// (an item of its contract) and its answer stays "not known". Where that
/// read finds the row as it was, the same use is asked again; where it
/// finds the use written, the same take-over is completed with no further
/// use and no further read by the host. Where the door's read cannot be
/// made either, the row reads "not known" and the same take-over is "not
/// known" with the door not asked, until the host's next read of its
/// record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_use_that_is_not_written_makes_no_take_over() {
    let (mob, meanwhile) = watched_mob("register-use-not-written").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let mut plan = Plan::opened(&mob, &liaison).await;
    let first = mob.party(&liaison).await;
    let work_moved = WorkDeclaredSuccessionBasis::WorkMoved;
    let slot = mob.succession_slot(&plan.work, &first, &deputy);
    let facts = mob.handle.work_register_host_facts();
    let work = plan.work.clone();
    let take_over = |version| WorkRegisterInput::take_over(work.clone(), version);

    // (1) The later party's seat ends between the succession answer and
    // the use: the row gives nothing, and the mob asks no write for it.
    let ended_deputy = mob
        .record_succession(&plan.work, &first, &deputy, work_moved)
        .expect("the host moves the work");
    let ended_register = mob.register_of(&deputy);
    {
        let (handle, who) = (mob.handle.clone(), deputy.clone());
        meanwhile.after_answer("succession", move || async move {
            handle.respawn(who, None).await.expect("respawn the deputy");
        });
    }
    let holds = meanwhile.holds();
    assert_eq!(
        plan.refused(
            "a take-over whose seat ended before its use",
            &mob,
            &liaison,
            &ended_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(mob.host.uses_served(), 0, "the door is not asked");
    assert_eq!(meanwhile.holds(), holds, "no commit is tried");

    // (2) The host declares for the seat the mob seats now, and then its
    // record loses the row while the load's table still names it.
    let deputy_party = mob
        .record_succession(&plan.work, &first, &deputy, work_moved)
        .expect("the host declares for the seat the mob seats now");
    assert_ne!(deputy_party, ended_deputy);
    let deputy_register = mob.register_of(&deputy);
    let row = mob.host.row_in(&slot).expect("the record holds the row");
    {
        let mut run = mob.host.run();
        let write = match run
            .rows
            .withdraw(&slot)
            .expect("a withdrawal is an input of the machine")
            .expect("a withdrawal is not refused")
        {
            WorkDeclaredWithdrawAnswer::WriteRequested(write) => write,
            other => panic!("a withdrawal is answered {other:?}"),
        };
        *mob.host.record() = WorkDeclaredRecordRead::Document(write.record.clone());
        run.rows
            .write_ended(WorkDeclaredWriteOutcome::Written)
            .expect("the machine takes the end of its write");
        // No image is brought: the load's table is the one from before
        // the withdrawal.
    }
    assert_eq!(
        facts.succession(&plan.work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Succeeds {
            generation: row.generation
        },
        "the table still names the row"
    );
    let holds = meanwhile.holds();
    assert_eq!(
        plan.refused(
            "a take-over whose row the record no longer holds",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(
        mob.host.uses_served(),
        1,
        "the door was asked, and the record refused"
    );
    assert_eq!(meanwhile.holds(), holds, "no commit is tried");
    // The host brings the table to its record: no row, no successor.
    mob.host.reads_its_record();
    assert_eq!(
        plan.refused(
            "a take-over with no row",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::NotTheSuccessor
    );

    // (3) The succession on record again, and the write of its use is
    // known not to have written: ask again, and the row is as it was.
    assert_eq!(
        mob.record_succession(&plan.work, &first, &deputy, work_moved),
        Ok(deputy_party.clone())
    );
    let row = mob.host.row_in(&slot).expect("the record holds the row");
    mob.host.next_use_ends(WriteEnd {
        outcome: WorkDeclaredWriteOutcome::NotWritten,
        landed: false,
    });
    assert_eq!(
        plan.refused(
            "a take-over whose use did not write",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert_eq!(mob.host.uses_served(), 2);
    assert_eq!(
        mob.standing(&row),
        MobWorkDeclaredRowStanding::InForce,
        "the row is as it was"
    );

    // (4) The write of the use ends with no known outcome, and had not
    // landed. The door reads its record once more in the same call: its
    // answer stays "not known", and the row is in force as it was.
    mob.host.next_use_ends(WriteEnd {
        outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
        landed: false,
    });
    assert_eq!(
        plan.refused(
            "a take-over whose use has no known outcome and did not land",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert_eq!(mob.host.uses_served(), 3);
    assert_eq!(
        mob.standing(&row),
        MobWorkDeclaredRowStanding::InForce,
        "the door's read found the row as it was"
    );

    // The same again, and the read the door makes after the unknown end
    // cannot be made either: the row reads "not known". Asking the same
    // take-over again does not read the record: it is "not known" again
    // and the door is not asked. The host's next read ends it: the write
    // had not landed, and the row is in force as it was.
    mob.host.next_use_ends(WriteEnd {
        outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
        landed: false,
    });
    mob.host.the_doors_next_read_fails();
    assert_eq!(
        plan.refused(
            "a take-over whose use has no known outcome and whose record could not be read",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert_eq!(mob.host.uses_served(), 4);
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::NotKnown);
    assert_eq!(
        plan.refused(
            "the same take-over before the host reads its record",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert_eq!(mob.host.uses_served(), 4, "the door is not asked again");
    mob.host.reads_its_record();
    assert_eq!(
        mob.standing(&row),
        MobWorkDeclaredRowStanding::InForce,
        "the host's next read found the row as it was"
    );

    // (5) The same use asked again: its write ends with no known outcome,
    // and had landed. The answer stays "not known"; the door's read in the
    // same call found the use written, so the table names the row as used
    // with no further read by the host.
    mob.host.next_use_ends(WriteEnd {
        outcome: WorkDeclaredWriteOutcome::OutcomeNotKnown,
        landed: true,
    });
    assert_eq!(
        plan.refused(
            "a take-over whose use has no known outcome and landed",
            &mob,
            &liaison,
            &deputy_register,
            take_over(plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert_eq!(mob.host.uses_served(), 5, "the same use was asked again");

    // The deputy reads the version on the used row and completes the
    // take-over; no further use is asked.
    assert_eq!(
        facts.succession(&plan.work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Used {
            generation: row.generation
        }
    );
    let found = deputy_register
        .succession_for_work(&plan.work)
        .await
        .expect("the deputy reads the version on the used row");
    assert_eq!(found.version, plan.version);
    let version = plan.version;
    plan.by(
        "the same take-over, completed on the use that was written",
        &mob,
        &deputy_register,
        |_, _| take_over(version),
    )
    .await;
    assert_eq!(mob.host.uses_served(), 5, "no further use is asked");
    assert_eq!(meanwhile.last_hold(), Some((1, WorkOrderHoldAnswer::Held)));
    let stands = deputy_register
        .readback(&plan.id)
        .await
        .expect("the deputy reads what stands");
    assert_eq!(stands.responsibility.responsible, deputy_party);
    assert_eq!(
        stands
            .responsibility
            .predecessors
            .iter()
            .map(|tenure| (tenure.party.clone(), tenure.succession_generation))
            .collect::<Vec<_>>(),
        vec![(first, Some(row.generation))]
    );
}

/// A load whose host gave no door serves no use: the succession is
/// answered from the table as before, the use is "not served", and no
/// take-over is made on it. Nothing is written anywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_load_with_no_door_serves_no_use_and_makes_no_take_over() {
    let mob = RegisterMob::new_serving_no_use("register-no-door").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let plan = Plan::opened(&mob, &liaison).await;
    let first = mob.party(&liaison).await;
    let deputy_party = mob
        .record_succession(
            &plan.work,
            &first,
            &deputy,
            WorkDeclaredSuccessionBasis::WorkMoved,
        )
        .expect("the host moves the work");
    let slot = mob.succession_slot(&plan.work, &first, &deputy);
    let row = mob.host.row_in(&slot).expect("the record holds the row");
    let facts = mob.handle.work_register_host_facts();
    assert_eq!(
        facts.succession(&plan.work, &first, &deputy_party).await,
        WorkSuccessionAnswer::Succeeds {
            generation: row.generation
        }
    );
    assert_eq!(
        facts
            .use_succession(&plan.work, &first, &deputy_party, row.generation)
            .await,
        WorkSuccessionUseAnswer::NotServed
    );
    assert_eq!(
        plan.refused(
            "a take-over in a load whose host serves no use",
            &mob,
            &liaison,
            &mob.register_of(&deputy),
            WorkRegisterInput::take_over(plan.work.clone(), plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::InForce);
    assert_eq!(mob.host.row_in(&slot), Some(row), "the record is as it was");
    assert_eq!(mob.host.uses_served(), 0);
}

/// A table whose writer is gone is brought to no record any more, and says
/// so: once the host drops the writer the load holds no image, a question
/// a declared row would answer is "not known", and the load gives no
/// second writer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_table_whose_writer_was_dropped_holds_no_image() {
    let mob = RegisterMob::new("register-writer-dropped").await;
    let (liaison, chair, deputy) = (member("liaison"), member("chair"), member("deputy"));
    mob.spawn(&[&liaison, &chair, &deputy]).await;
    let work = mob.held_item(&liaison, "release plan").await;
    let row = mob
        .declare_row("release-chair", &chair, &work, &["release.cut"])
        .expect("the host declares the chair");
    let first = mob.party(&liaison).await;
    let deputy_party = mob
        .record_succession(
            &work,
            &first,
            &deputy,
            WorkDeclaredSuccessionBasis::WorkMoved,
        )
        .expect("the host moves the work");
    let moved = mob
        .host
        .row_in(&mob.succession_slot(&work, &first, &deputy))
        .expect("the record holds the succession");
    let chair_party = mob.party(&chair).await;
    let cut = scope(&["release.cut"]);
    let facts = mob.handle.work_register_host_facts();
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::Granted(recorded_grant(&row))
    );
    assert_eq!(
        facts.declared_row_standing(&row),
        MobWorkDeclaredRowStanding::InForce
    );

    // The host's run over this load ends, and its writer with it.
    let RegisterMob { handle, host, .. } = mob;
    drop(host);
    assert_eq!(
        facts.declared_row_standing(&row),
        MobWorkDeclaredRowStanding::NotKnown,
        "the table holds no image"
    );
    assert_eq!(
        facts.decision_grant(&chair_party, &work, &cut).await,
        WorkDecisionGrantAnswer::NotKnown,
        "ask again, never not granted"
    );
    assert_eq!(
        facts.succession(&work, &first, &deputy_party).await,
        WorkSuccessionAnswer::NotKnown
    );
    // The door went with its host, and the table holds no row in force:
    // nothing is asked, and the use is "not known".
    assert_eq!(
        facts
            .use_succession(&work, &first, &deputy_party, moved.generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown
    );
    assert_eq!(
        handle.work_declared_rows_writer().map(|_| ()),
        Err(MobWorkRegisterHostError::WriterTaken),
        "a load gives no second writer"
    );
}

/// The load holds the door of the use weakly: the host keeps it. Where the
/// host lets the door go while the load lives, the door is asked nothing
/// and the use is "not known": no take-over is made, nothing is written,
/// and the row stands as it stood.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_register_door_the_host_let_go_is_asked_nothing_and_the_use_is_not_known() {
    let mob = RegisterMob::new("register-door-gone").await;
    let (liaison, deputy) = (member("liaison"), member("deputy"));
    mob.spawn(&[&liaison, &deputy]).await;
    let plan = Plan::opened(&mob, &liaison).await;
    let first = mob.party(&liaison).await;
    let deputy_party = mob
        .record_succession(
            &plan.work,
            &first,
            &deputy,
            WorkDeclaredSuccessionBasis::WorkMoved,
        )
        .expect("the host moves the work");
    let slot = mob.succession_slot(&plan.work, &first, &deputy);
    let row = mob.host.row_in(&slot).expect("the record holds the row");
    let facts = mob.handle.work_register_host_facts();

    mob.host.lets_the_door_go();
    assert_eq!(
        facts
            .use_succession(&plan.work, &first, &deputy_party, row.generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown
    );
    assert_eq!(
        plan.refused(
            "a take-over in a load whose host let the door go",
            &mob,
            &liaison,
            &mob.register_of(&deputy),
            WorkRegisterInput::take_over(plan.work.clone(), plan.version),
        )
        .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert_eq!(mob.host.uses_served(), 0, "the door is asked nothing");
    assert_eq!(mob.standing(&row), MobWorkDeclaredRowStanding::InForce);
    assert_eq!(mob.host.row_in(&slot), Some(row), "the record is as it was");
}

#[test]
fn declared_row_reasons_keep_their_published_discriminants() {
    use MobWorkDeclaredRowNotInForce as Reason;
    assert_eq!(Reason::SeatEnded as isize, 0);
    assert_eq!(Reason::MemberNotSeated as isize, 1);
    assert_eq!(Reason::CandidateLaunch as isize, 2);
    assert_eq!(Reason::Used as isize, 3);
}
