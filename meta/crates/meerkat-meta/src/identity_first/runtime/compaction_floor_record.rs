//! The durable record of a compaction floor: what a maintenance rebuild
//! (`meta/compact_member`) writes before it puts its temporary floor on a
//! member's seat, so that a process that stops before the floor is off
//! again leaves the removal owed to the next one.
//!
//! The record is written by hand, like a lifecycle effect intent, and it is
//! reconciled against Core's member lifecycle journal the same way: the
//! step that seats the member with the floor reads the journal's head
//! before it asks Core, the record keeps that head, and a process that
//! finds the record reads whether Core journaled a seat of the member after
//! it. A record the journal says never reached Core is dropped; every other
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
    /// step.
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
        operation_id: &str,
        floor: NonZeroU64,
    ) -> Result<(), IdentityRuntimeError> {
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

    /// Once per process, before a door reads `registry` for a removal it
    /// owes (the first delivery, or the first compaction call): read the
    /// compaction floor records a stopped process left in the identity
    /// records' store, and owe the removal of each in `registry`.
    ///
    /// A record is dropped with nothing owed when it names another
    /// incarnation of the mob, or when Core's journal holds no seat of the
    /// member after the head the record keeps: the step that would have
    /// seated the member with the floor never reached Core. A record this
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
                    self.lifecycle_step_reach(&identity, record.asked_after, StepFirstFact::Seat)
                        .await,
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
