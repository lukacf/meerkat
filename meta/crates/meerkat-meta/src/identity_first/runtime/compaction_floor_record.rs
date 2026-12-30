//! The durable record of a compaction floor: what a maintenance rebuild
//! (`meta/compact_member`) writes before it puts its temporary floor on a
//! member's seat, so that a process that stops before the floor is off
//! again leaves the removal owed to the next one.
//!
//! The record is written by hand, like a lifecycle effect intent, and it is
//! reconciled against Core's member lifecycle journal the same way: the
//! step that seats the member with the floor reads the journal's head
//! before it asks Core, the record keeps that head, and a process that
//! finds the record reads what Core journaled of the member after it: a
//! seat, or the start of the retirement that seats the member's successor.
//! A record the journal says never reached Core is dropped; every other
//! record owes the removal of the floor, which the verb's next call for the
//! identity or the member's next delivery asks for.

use std::num::NonZeroU64;
use std::sync::atomic::Ordering;

use meerkat_core::types::SessionId;

use super::lifecycle_projection::{StepFirstFact, StepReach};
use super::{CapturedIncarnation, IdentityRuntime, IdentityRuntimeError};
use crate::identity_first::bridge::CompactionFloorRegistry;
use crate::identity_first::types::AgentIdentity;
use crate::runtime::{CompactionFloorRecord, RecordRetention};

/// What the identity records' store answered when this process last wrote
/// a compaction floor record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloorRecordKeeping {
    /// This process has written no compaction floor record yet.
    NotAsked,
    /// The store keeps no such record: a restart forgets a removal that is
    /// owed.
    NotKept,
    /// The store keeps the record, this long.
    Kept(RecordRetention),
}

/// Now, in Unix milliseconds.
fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl IdentityRuntime {
    /// Before Core is asked for the step that seats `identity`'s member
    /// with the compaction floor `floor`: record the floor in the identity
    /// records' store, while the caller holds the identity's lifecycle
    /// lock. `expected` and `session_id` are the member's seat before the
    /// step, and `registry` is the call's floor registry.
    ///
    /// A process writes a record of its own only after it has read the
    /// records a stopped process left
    /// ([`Self::owe_recorded_compaction_floors`]): a read made later would
    /// meet the record of a step that is under way, find none of its facts
    /// in Core's journal yet, and drop it. The verb reads them before its
    /// first step; where that read failed it is made again here, and the
    /// step is refused typed, with nothing asked of Core, while it fails.
    /// It is refused the same way where the registry owes a removal for
    /// the identity, which only that read can have found: the step's record
    /// would replace the record of the floor that is owed.
    ///
    /// Refused typed, with nothing asked of Core, when the record cannot be
    /// written. A store that keeps no such record says so and the step goes
    /// on: a restart then forgets a removal that is owed, as before
    /// ([`Self::compaction_floor_record_keeping`] keeps the answer). A
    /// head of Core's journal that does not read is recorded as unread: the
    /// removal of such a record is owed whatever the journal holds.
    pub(super) async fn record_compaction_floor_locked(
        &self,
        identity: &AgentIdentity,
        expected: &CapturedIncarnation,
        session_id: Option<&SessionId>,
        registry: &CompactionFloorRegistry,
        operation_id: &str,
        floor: NonZeroU64,
    ) -> Result<(), IdentityRuntimeError> {
        if !self.compaction_floor_records_were_read() {
            Box::pin(self.owe_recorded_compaction_floors(registry)).await;
            if !self.compaction_floor_records_were_read() {
                return Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                    identity: identity.clone(),
                    detail: "nothing was asked of Core: the compaction floor records a stopped \
                             process left could not be read"
                        .to_string(),
                });
            }
        }
        // A removal that is owed keeps its record until it is made. The
        // verb takes an owed floor off before its first step, so one stands
        // here only where the read above found it; this step's record
        // would replace the one that is owed.
        if registry.owed_removal(identity).is_some() {
            return Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: "nothing was asked of Core: an earlier temporary compaction threshold may \
                         still be on the member's seat, and its removal comes first"
                    .to_string(),
            });
        }
        let asked_after = match self.lifecycle_journal_head(identity).await {
            Ok(head) => head,
            Err(error) => {
                tracing::debug!(
                    %identity,
                    %error,
                    "the head of Core's member lifecycle journal did not read before a \
                     compaction floor's step; its record keeps no head"
                );
                None
            }
        };
        // The mob's incarnation is the lifecycle projection's to say; a
        // projection that cannot be prepared leaves it unsaid here, and the
        // step itself answers for it.
        if self.prepare_lifecycle_projection().await.is_err() {
            tracing::debug!(
                %identity,
                "the lifecycle projection is not prepared before a compaction floor's step; its \
                 record names no incarnation of the mob"
            );
        }
        let (store, mob_id) = self.identity_record_store();
        let record = CompactionFloorRecord::new(
            mob_id,
            identity.as_str(),
            floor,
            operation_id,
            unix_ms_now(),
        )
        .with_incarnation(self.lifecycle_mob_incarnation())
        .with_seat(expected.generation, session_id.cloned())
        .with_asked_after(asked_after);
        match store.set_compaction_floor_record(&record).await {
            Ok(retention) => {
                *self
                    .compaction_floor_retention
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = match retention {
                    Some(retention) => FloorRecordKeeping::Kept(retention),
                    None => FloorRecordKeeping::NotKept,
                };
                Ok(())
            }
            Err(error) => Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!(
                    "nothing was asked of Core: the temporary compaction threshold the step puts \
                     on the member's seat could not be recorded ({error})"
                ),
            }),
        }
    }

    /// After `registry`'s entry for `identity` changed: remove the
    /// identity's compaction floor record when the registry holds no floor
    /// for the identity any more, so that no seat carries one. An entry
    /// that is still there (a floor on the seat, or its removal owed) keeps
    /// the record.
    ///
    /// A record that cannot be removed stays, and is logged: the next
    /// process then owes a removal that was made, and seats the member once
    /// more than was needed.
    pub(crate) async fn settle_compaction_floor_record(
        &self,
        registry: &CompactionFloorRegistry,
        identity: &AgentIdentity,
    ) {
        if registry.get(identity).is_some() {
            return;
        }
        let (store, mob_id) = self.identity_record_store();
        if let Err(error) = store
            .clear_compaction_floor_record(&mob_id, identity.as_str())
            .await
        {
            tracing::warn!(
                %identity,
                %error,
                "the record of a compaction floor that is off the member's seat could not be \
                 removed: after a restart its removal is asked for once more"
            );
        }
    }

    /// What the identity records' store answered when this process last
    /// wrote a compaction floor record: how long it keeps one, or that it
    /// keeps none.
    pub(crate) fn compaction_floor_record_keeping(&self) -> FloorRecordKeeping {
        *self
            .compaction_floor_retention
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether this process already read the compaction floor records a
    /// stopped process left ([`Self::owe_recorded_compaction_floors`]): one
    /// atomic read, for a door that asks before every delivery.
    pub(super) fn compaction_floor_records_were_read(&self) -> bool {
        self.compaction_floor_records_read.load(Ordering::Acquire)
    }

    /// Whether anything of the step `record` was written for reached Core,
    /// by what Core journaled of `identity`'s member after the head the
    /// record keeps:
    ///
    /// - a seat of the member: the step's successor, which carries the
    ///   floor, or a seat that came after it;
    /// - the start of the retirement that carries out a rotation of the
    ///   incarnation the record names: Core recorded the rotation and
    ///   finishes it with the successor the step asked for, floor included,
    ///   after a restart too, so the floor will be on the member's seat
    ///   although no seat is journaled yet.
    ///
    /// A retirement of that incarnation that carries out no rotation is no
    /// fact of the step: no successor of it is seated with the floor.
    async fn recorded_floor_step_reach(
        &self,
        identity: &AgentIdentity,
        record: &CompactionFloorRecord,
    ) -> StepReach {
        let seat = self
            .lifecycle_step_reach(identity, record.asked_after, StepFirstFact::Seat)
            .await;
        match (seat, record.generation) {
            (StepReach::NotReached, Some(generation)) => {
                self.lifecycle_step_reach(
                    identity,
                    record.asked_after,
                    StepFirstFact::RetirementStart { generation },
                )
                .await
            }
            (reach, _) => reach,
        }
    }

    /// Once per process, before a door reads `registry` for a removal it
    /// owes (the first delivery, or the first compaction call): read the
    /// compaction floor records a stopped process left in the identity
    /// records' store, and owe the removal of each in `registry`.
    ///
    /// A record is dropped with nothing owed when it names another
    /// incarnation of the mob, or when nothing of its step reached Core
    /// ([`Self::recorded_floor_step_reach`]): the step that would have
    /// seated the member with the floor was never asked. A record this
    /// process's registry already holds an entry for is left to that
    /// entry. A read that fails is logged and made again at the next door.
    pub(crate) async fn owe_recorded_compaction_floors(&self, registry: &CompactionFloorRegistry) {
        if self.compaction_floor_records_were_read() {
            return;
        }
        let _reading = self.compaction_floor_records_reading.lock().await;
        if self.compaction_floor_records_were_read() {
            return;
        }
        let (store, mob_id) = self.identity_record_store();
        let records = match store.compaction_floor_records(&mob_id).await {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the compaction floor records of a stopped process did not read; the next \
                     delivery or compaction call reads them again"
                );
                return;
            }
        };
        if records.is_empty() {
            self.compaction_floor_records_read
                .store(true, Ordering::Release);
            return;
        }
        if self.prepare_lifecycle_projection().await.is_err() {
            tracing::debug!(
                "the lifecycle projection is not prepared at the read of the compaction floor \
                 records; a record's incarnation of the mob is not compared"
            );
        }
        let incarnation = self.lifecycle_mob_incarnation();
        for record in records {
            let Ok(identity) = AgentIdentity::parse(&record.identity) else {
                tracing::warn!(
                    identity = record.identity.as_str(),
                    "a compaction floor record names no identity this runtime can read; it is \
                     left as it is"
                );
                continue;
            };
            if registry.get(&identity).is_some() {
                continue;
            }
            let another_life = matches!(
                (record.incarnation.as_deref(), incarnation.as_deref()),
                (Some(recorded), Some(current)) if recorded != current
            );
            let never_reached_core = !another_life
                && matches!(
                    self.recorded_floor_step_reach(&identity, &record).await,
                    StepReach::NotReached
                );
            if another_life || never_reached_core {
                if let Err(error) = store
                    .clear_compaction_floor_record(&mob_id, identity.as_str())
                    .await
                {
                    tracing::warn!(
                        %identity,
                        %error,
                        "a compaction floor record that owes nothing could not be removed"
                    );
                }
                tracing::info!(
                    %identity,
                    operation_id = record.operation_id.as_str(),
                    another_life,
                    "a compaction floor record a stopped process left owes nothing: it names \
                     another incarnation of the mob, or its step never reached Core"
                );
                continue;
            }
            registry.owe_removal(&identity, &record.operation_id, record.floor);
            tracing::info!(
                %identity,
                operation_id = record.operation_id.as_str(),
                floor = record.floor.get(),
                "a stopped process left a compaction floor that may still be on the member's \
                 seat: its removal is owed to the member's next delivery or the next compaction \
                 call for the identity"
            );
        }
        self.compaction_floor_records_read
            .store(true, Ordering::Release);
    }
}
