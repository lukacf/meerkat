//! Meta's own durable identity records.
//!
//! Two records, each keyed by identity, kept where an earlier Meta never
//! looks (rows of the existing `meta_metadata` table under their own key
//! prefixes; documents of Meta's record family on a host store realm), so a
//! rollback ignores them (the lifecycle projection keeps its cursor and its
//! effect intents in the same places: see `lifecycle_projection`):
//! - the last-published tool record: the visible tools of the identity's
//!   member as of its last build, written from Core's report of each build
//!   and read by `meta/identity/resolved_tools` for a member Core holds
//!   Dormant, which no read materializes;
//! - the rotation intent: a fresh life (`reset`, `delete_identity`) Meta
//!   asked Core to start, a mirror written for a rollback to 0.9.10, whose
//!   roster pass drives the rotation it names to its end, or settles it when
//!   Core already did, kept only while that rollback is supported (until
//!   0.9.12). It is written after Core's answer and never read: Core
//!   finishes a rotation a crash interrupted from its own record.
//!
//! Without a durable store both are kept for this process only.

use std::collections::BTreeSet;
use std::sync::Arc;

use meerkat_core::types::SessionId;

use super::super::first_boot_manifest::{FirstBootLocation, FirstBootManifest};
use super::super::types::{AgentIdentity, DurableAgentSpec};
use super::{IdentityRecords, IdentityRuntime, IdentityRuntimeError};
use crate::runtime::{IdentityRotationIntent, IdentityToolRecord, PersistentMetadataStore};

/// The members the mob must leave to Meta's preparation when it starts
/// (`MobBuilder::with_host_pending_members`), read before the mob is built:
/// each identity with a pending first-boot row. The mob materializes none
/// of them at start, and refuses each one's wake retryable until the
/// roster pass's declaration of it carries the row out: Core ends the mark
/// in the declaration step that carries the request out.
///
/// A rotation a crash interrupted names no member: Core finishes it from its
/// own record (its recovery of an interrupted rotation), so no seed waits for
/// a Meta re-issue.
///
/// Only identities the roster lists are named: the roster pass declares only
/// those, and the mob would hold an unlisted identity for a preparation no
/// pass makes (its retirement would wait on it). Its row waits for a roster
/// that lists it, as before. A hosted identity (placed, or bound to an
/// external runtime) is never named either: its host owns its
/// materialization, Core seats no such member, and no declaration could end
/// its mark.
///
/// A first-boot manifest that cannot be read names every roster identity:
/// which of them it covers is unknown, and the roster pass refuses them all.
pub(crate) async fn host_pending_members_before_build(
    first_boot: Option<&FirstBootLocation>,
    roster: &[DurableAgentSpec],
) -> Vec<meerkat_mob::AgentIdentity> {
    let mut pending = BTreeSet::new();
    let manifest = match first_boot {
        Some(FirstBootLocation::StateDir(state_dir)) => {
            let state_dir = state_dir.clone();
            match tokio::task::spawn_blocking(move || FirstBootManifest::read(&state_dir)).await {
                Ok(read) => read.map_err(|error| error.refusal().to_string()),
                Err(error) => Err(format!("the read did not finish: {error}")),
            }
        }
        Some(FirstBootLocation::HostStore(documents)) => {
            FirstBootManifest::read_host_store(documents)
                .await
                .map_err(|error| error.refusal().to_string())
        }
        None => Ok(None),
    };
    match manifest {
        Ok(Some(manifest)) => {
            pending.extend(manifest.rows().iter().map(|row| row.identity().clone()));
        }
        Ok(None) => {}
        Err(detail) => {
            tracing::error!(
                %detail,
                "the first-boot manifest cannot be read before the mob is built: every roster \
                 identity is left to the roster pass, which refuses them until it reads"
            );
            pending.extend(roster.iter().map(|spec| spec.identity.clone()));
        }
    }
    let listed = roster
        .iter()
        .filter(|spec| !super::durable_spec_is_hosted(spec))
        .map(|spec| &spec.identity)
        .collect::<BTreeSet<_>>();
    pending
        .iter()
        .filter(|identity| listed.contains(identity))
        .map(|identity| crate::member_comms_id::mob_member_id(identity.as_str()))
        .collect()
}

/// The mob id the process-only records are keyed by.
const PROCESS_RECORDS_MOB: &str = "";

pub(super) fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// What an identity runtime remembers of the tool records it wrote for one
/// identity ([`IdentityRuntime::write_tools_read_at`]).
#[derive(Debug, Default)]
pub(super) struct WrittenTools {
    /// How many times what was remembered was dropped
    /// ([`IdentityRuntime::forget_written_tools`]).
    drops: u64,
    /// The record last written from tools read since the latest drop.
    record: Option<IdentityToolRecord>,
}

/// When the tools of an identity's member were read, or are about to be
/// ([`IdentityRuntime::tools_read_mark`]): a record written from them is
/// remembered only when nothing was dropped for the identity since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToolsReadMark(u64);

/// How a bounded wait for a member's session ended ([`answer_within`]).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SessionAnswer<T> {
    /// The session answered.
    Answered(T),
    /// The runtime's foreground operations closed first: a drain or a
    /// shutdown began.
    Closing,
    /// The session did not answer within the bound.
    Missed,
}

/// Wait for `read`, a read a member's session answers, at most `bound`, and
/// no longer than the runtime's foreground operations stay open (`closed`
/// turns true when a drain or a shutdown closes them). An answer that is
/// ready is taken first.
pub(super) async fn answer_within<T>(
    read: impl std::future::Future<Output = T>,
    closed: &mut tokio::sync::watch::Receiver<bool>,
    bound: std::time::Duration,
) -> SessionAnswer<T> {
    tokio::select! {
        biased;
        answer = read => SessionAnswer::Answered(answer),
        _ = closed.wait_for(|closed| *closed) => SessionAnswer::Closing,
        () = tokio::time::sleep(bound) => SessionAnswer::Missed,
    }
}

impl IdentityRuntime {
    /// Keep Meta's identity records in `store`, keyed by `mob_id`: the
    /// metadata store the runtime's composition opened for its mob.
    pub(crate) fn set_identity_records(
        &self,
        store: Arc<dyn PersistentMetadataStore>,
        mob_id: String,
    ) {
        *self
            .identity_records
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(IdentityRecords { store, mob_id });
    }

    /// The store the identity records go to and the mob id they are keyed
    /// by: the durable store, or this process's own.
    pub(super) fn identity_record_store(&self) -> (Arc<dyn PersistentMetadataStore>, String) {
        match &*self
            .identity_records
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            Some(records) => (Arc::clone(&records.store), records.mob_id.clone()),
            None => (
                Arc::clone(&self.process_identity_records) as Arc<dyn PersistentMetadataStore>,
                PROCESS_RECORDS_MOB.to_string(),
            ),
        }
    }

    /// Write `identity`'s rotation record after Core's answer to a rotation
    /// that may have started (`verb`, from `from_generation`), as 0.9.10
    /// leaves its record at rest: a rollback to 0.9.10 drives that rotation
    /// to its end, or settles it when Core already did. Nothing reads it
    /// here. A process that stops after Core journaled the rotation and
    /// before this write leaves no record: a rollback's Core 0.9.10 finishes
    /// that rotation from its own record (RecoverMemberRotationIntent), as
    /// this Core does. A failed write is logged.
    pub(super) async fn record_rotation_intent(
        &self,
        identity: &AgentIdentity,
        verb: &'static str,
        from_generation: Option<u64>,
    ) {
        let (store, mob_id) = self.identity_record_store();
        if let Err(error) = store
            .set_identity_rotation_intent(&IdentityRotationIntent {
                mob_id,
                identity: identity.as_str().to_string(),
                verb: verb.to_string(),
                from_generation,
                recorded_at_ms: unix_ms_now(),
            })
            .await
        {
            tracing::warn!(
                %identity,
                %error,
                "the record of a rotation that may have started could not be written; Core \
                 finishes the rotation from its own record"
            );
        }
    }

    /// Remove `identity`'s rotation record once Core carried its rotation out,
    /// as 0.9.10 leaves it at rest. A failed removal is logged: the record
    /// stays until the identity's next rotation replaces or removes it.
    pub(super) async fn clear_rotation_intent(&self, identity: &AgentIdentity) {
        let (store, mob_id) = self.identity_record_store();
        if let Err(error) = store
            .clear_identity_rotation_intent(&mob_id, identity.as_str())
            .await
        {
            tracing::warn!(
                %identity,
                %error,
                "the identity's finished rotation could not be removed from its records; the \
                 identity's next rotation replaces the record"
            );
        }
    }

    /// Record the visible tools of `identity`'s member as of the build Core
    /// just reported: the next build replaces the record, and a read never
    /// does. With `remember`, the record may be remembered as what the
    /// member offers ([`Self::write_tools_read_at`]): Core read the tools
    /// right before it reported them. A caller that cannot place that read
    /// passes `false`, and the record is written and not remembered: the
    /// report of a build held for unpublished tools, and a report that may
    /// be an earlier build's. A failed write is logged; the record stays as
    /// it was. A candidate launch records none ([`Self::write_tools`]).
    pub(crate) async fn record_built_tools(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
        remember: bool,
    ) {
        let read_at = remember.then(|| self.tools_read_mark(identity));
        self.record_tools(identity, session_id, tools, read_at)
            .await;
    }

    /// Record `tools`, read from `identity`'s member on `session_id` at
    /// `read_at`, as [`Self::record_built_tools`] records a report's
    /// ([`Self::write_tools_read_at`]).
    pub(crate) async fn record_tools_read_at(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
        read_at: ToolsReadMark,
    ) {
        self.record_tools(identity, session_id, tools, Some(read_at))
            .await;
    }

    /// The one place the report of a build and a read of a member's tools
    /// are recorded through. A failed write is logged; a candidate launch
    /// writes none ([`Self::write_tools`]).
    async fn record_tools(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
        read_at: Option<ToolsReadMark>,
    ) {
        if let Err(error) = self.write_tools(identity, session_id, tools, read_at).await {
            tracing::warn!(
                %identity,
                %error,
                "the visible tools of the identity's build could not be recorded; \
                 resolved_tools answers its previous record until the next build"
            );
        }
    }

    /// Test builds only: [`Self::write_tools_read_at`] for tools read just
    /// now. The mark is taken at the call, so the record is remembered
    /// unless something is dropped for the identity while it is written.
    #[cfg(test)]
    pub(crate) async fn write_built_tools(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
    ) -> Result<IdentityToolRecord, crate::runtime::MetadataStoreError> {
        let read_at = self.tools_read_mark(identity);
        self.write_tools_read_at(identity, session_id, tools, read_at)
            .await
    }

    /// The mark a caller takes before it reads the tools of `identity`'s
    /// member, and hands to [`Self::write_tools_read_at`] with what it read.
    pub(crate) fn tools_read_mark(&self, identity: &AgentIdentity) -> ToolsReadMark {
        ToolsReadMark(
            self.lock_written_tools()
                .get(identity)
                .map_or(0, |written| written.drops),
        )
    }

    /// Forget the tool record this runtime remembers writing for `identity`:
    /// a build of its member is being prepared, or its customizer tools were
    /// published, so that record is no longer what the member offers. A warm
    /// of the member in a run answers no record until one is written from
    /// tools read after this ([`Self::tool_record_of_session`]). The store
    /// keeps the record, which `meta/identity/resolved_tools` answers for a
    /// dormant member.
    pub(crate) fn forget_written_tools(&self, identity: &AgentIdentity) {
        let mut written = self.lock_written_tools();
        let written = written.entry(identity.clone()).or_default();
        written.drops = written.drops.saturating_add(1);
        written.record = None;
    }

    fn lock_written_tools(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<AgentIdentity, WrittenTools>> {
        self.written_tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Write `tools`, read from `identity`'s member on `session_id` at
    /// `read_at`, to the identity's tool record, answering the record written
    /// or the store's error. Once the store has taken the record, this
    /// runtime remembers it as the one it last wrote for the identity: what a
    /// warm answers at once for a member inside a run
    /// ([`Self::tool_record_of_session`]). It does not remember it:
    /// - when what it remembered was dropped since `read_at`
    ///   ([`Self::forget_written_tools`]): the tools were read before the
    ///   member was built again or its customizer tools were published, so
    ///   the record written from them is no longer what the member offers;
    /// - while no build preparer is bound to it: only a preparer tells it
    ///   that a member is built again, so without one it could not know
    ///   later whether a record it wrote is still of the member as built.
    pub(crate) async fn write_tools_read_at(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
        read_at: ToolsReadMark,
    ) -> Result<IdentityToolRecord, crate::runtime::MetadataStoreError> {
        self.write_tools(identity, session_id, tools, Some(read_at))
            .await
    }

    /// [`Self::write_tools_read_at`]; with no `read_at` the record is
    /// written and never remembered.
    ///
    /// This is the one place a tool record is written, and a candidate
    /// launch writes none here: the record is kept in the metadata store it
    /// shares with the authoritative launch, and stays as that launch last
    /// wrote it. The answer is then the record as it would have been
    /// written, and this runtime remembers none. A candidate builds no
    /// member, so Core reports no build to it and no tools are read for it
    /// after a publication, and a warm is refused at its doors; this holds
    /// for any call that reaches it, a host's own call of a warm included.
    async fn write_tools(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
        read_at: Option<ToolsReadMark>,
    ) -> Result<IdentityToolRecord, crate::runtime::MetadataStoreError> {
        let (store, mob_id) = self.identity_record_store();
        let previous = match store.identity_tool_record(&mob_id, identity.as_str()).await {
            Ok(previous) => previous,
            Err(error) => {
                tracing::debug!(
                    %identity,
                    %error,
                    "the identity's previous tool record could not be read; this build's \
                     record starts a new count"
                );
                None
            }
        };
        let mut tools = tools;
        tools.sort();
        tools.dedup();
        let record = IdentityToolRecord {
            mob_id,
            identity: identity.as_str().to_string(),
            session_id: session_id.clone(),
            tools,
            record_revision: previous
                .map_or(1, |previous| previous.record_revision.saturating_add(1)),
            published_at_ms: unix_ms_now(),
        };
        if self.is_candidate_launch() {
            tracing::warn!(
                %identity,
                "candidate launch census: the tools of the identity's member are not recorded; \
                 its tool record stays as the authoritative launch last wrote it"
            );
            return Ok(record);
        }
        store.set_identity_tool_record(&record).await?;
        if let Some(read_at) = read_at
            && self.member_build_preparer().is_some()
        {
            let mut written = self.lock_written_tools();
            let written = written.entry(identity.clone()).or_default();
            if ToolsReadMark(written.drops) == read_at {
                written.record = Some(record.clone());
            }
        }
        Ok(record)
    }

    /// Warm `identity`: ask Core to materialize its member (Core's wake, the
    /// operator's cause, through the build preparation), delivering no input
    /// and adding nothing to its transcript, then write its live tools to its
    /// tool record. Answers the record once the member is live and the record
    /// is written, or the wake's typed refusal. Idempotent: a member already
    /// live is not built again, and its record is written again from its live
    /// session.
    ///
    /// A warm never waits for a run of the member. The member's session
    /// answers the read of its live tools between two of its commands, and a
    /// run is one command, so a member the runtime machine reports inside a
    /// run answers the tool record this runtime remembers writing for it,
    /// when that record is of the member's session
    /// ([`Self::tool_record_of_session`]): nothing is read from its session
    /// or from the store, and nothing is written, and the first warm that
    /// finds the member idle writes the record again. For any other member
    /// (one that is not in a run, or one in a run for which no such record
    /// answers: the report of its build is written once its session has
    /// answered) the read is given
    /// [`LIVE_TOOLS_READ_BOUND`](crate::mob_handle_runtime::LIVE_TOOLS_READ_BOUND).
    /// A session that does not answer within it is asked for no longer: when
    /// the machine reports a run by then (one that opened after the machine
    /// was asked) and such a record is remembered, the record answers, as for
    /// any member in a run; otherwise the warm is refused, retryable, and no
    /// tool record is written. A member this warm itself built stays built.
    /// The wait also ends, refused, as soon as the runtime's foreground
    /// operations close: a warm holds no drain and no shutdown.
    ///
    /// A candidate launch refuses a warm at its doors. A host that calls
    /// this itself on a candidate, for a member that is live there, is
    /// answered the record as it would be written, and none is written
    /// ([`Self::write_tools`]).
    pub(crate) async fn warm(
        &self,
        identity: &AgentIdentity,
        session_service: Option<&Arc<dyn meerkat_mob::MobSessionService>>,
    ) -> Result<IdentityToolRecord, IdentityRuntimeError> {
        self.materialize(identity).await?;
        let not_live = |detail: &str| IdentityRuntimeError::IdentityWakeRetryable {
            identity: identity.clone(),
            session_id: None,
            detail: detail.to_string(),
        };
        let session_id = self
            .core_live_member(identity)
            .await?
            .and_then(|live| live.session_id)
            .ok_or_else(|| {
                not_live("Core holds no session for the identity's member after its wake")
            })?;
        if crate::mob_handle_runtime::session_run_is_open(session_service, &session_id).await
            && let Some(record) = self.tool_record_of_session(identity, &session_id)
        {
            return Ok(record);
        }
        let bound = crate::mob_handle_runtime::LIVE_TOOLS_READ_BOUND;
        let mut closed = self.foreground_cancel.subscribe();
        let read_at = self.tools_read_mark(identity);
        let read = crate::mob_handle_runtime::live_resolved_tools_for_session(
            session_service,
            identity.as_str(),
            session_id.clone(),
        );
        let snapshot = match answer_within(read, &mut closed, bound).await {
            SessionAnswer::Answered(snapshot) => snapshot
                .map_err(|error| {
                    IdentityRuntimeError::Internal(format!(
                        "reading the warmed member's live tools: {error}"
                    ))
                })?
                .ok_or_else(|| {
                    not_live(
                        "the member was released before its live tools were read; retry the warm",
                    )
                })?,
            SessionAnswer::Closing => {
                return Err(IdentityRuntimeError::Internal(
                    "identity runtime is shutting down".to_string(),
                ));
            }
            SessionAnswer::Missed => {
                let run_open =
                    crate::mob_handle_runtime::session_run_is_open(session_service, &session_id)
                        .await;
                if run_open && let Some(record) = self.tool_record_of_session(identity, &session_id)
                {
                    return Ok(record);
                }
                let waited = bound.as_secs();
                let detail = if !run_open {
                    format!(
                        "the member's session did not answer the read of its live tools within \
                         {waited}s, and the runtime reports no open run of it; ask again. No \
                         tool record was written"
                    )
                } else if self.member_build_preparer().is_some() {
                    format!(
                        "the member is in a run and this process has written no tool record of \
                         its session since the member was last built or its tools were last \
                         published; ask again after the run. The read of its live tools was \
                         given {waited}s, the run outlasted them, and no tool record was written"
                    )
                } else {
                    format!(
                        "the member is in a run, and this runtime is not told when its members \
                         are built, so it answers no tool record while a run is open; ask again \
                         after the run. The read of its live tools was given {waited}s, the run \
                         outlasted them, and no tool record was written"
                    )
                };
                return Err(IdentityRuntimeError::IdentityWakeRetryable {
                    identity: identity.clone(),
                    session_id: Some(session_id),
                    detail,
                });
            }
        };
        self.write_tools_read_at(identity, &session_id, snapshot.tools, read_at)
            .await
            .map_err(|error| IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!("writing the identity's tool record: {error}"),
            })
    }

    /// What a warm answers at once for `identity`'s member inside a run on
    /// `session_id`: the tool record this runtime remembers writing for the
    /// identity last ([`Self::write_tools_read_at`]), when it is of that
    /// session. The member's session takes no read until the run has ended,
    /// so nothing is read from it; the store is not read either, and nothing
    /// is written. `None` otherwise, and no record is made up for a member
    /// whose live tools cannot be read now:
    /// - this runtime remembers no record for the identity (it wrote none,
    ///   or wrote it while no build preparer was bound to it), or the one it
    ///   remembers is of another session;
    /// - what it remembered was dropped and nothing was written from tools
    ///   read since ([`Self::forget_written_tools`]): the member was built
    ///   again, or its customizer tools were published;
    /// - the store holds a record this runtime did not write. That one is
    ///   another process's (the launch before this one, whose record a
    ///   restart finds for the same session; a second process over the same
    ///   state directory), and is never answered.
    pub(crate) fn tool_record_of_session(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
    ) -> Option<IdentityToolRecord> {
        self.lock_written_tools()
            .get(identity)
            .and_then(|written| written.record.as_ref())
            .filter(|record| record.session_id == *session_id)
            .cloned()
    }

    /// Warm `identity` (`meta/identity/warm`): ask Core to materialize its
    /// member, delivering no input and adding nothing to its transcript, then
    /// write its live tools to its tool record, as a tracked foreground
    /// operation, so a shutdown waits for it. Answers the record once the
    /// member is live and the record is written, or the wake's typed refusal.
    /// Idempotent: a member already live is not built again. A run of the
    /// member is not waited for: a member inside a run answers the record
    /// this runtime remembers writing for its session, at once, and nothing
    /// is written; where it remembers none the call gives up, refused and
    /// retryable, after the bound of its read. A candidate launch writes no
    /// tool record: called on one for a member that is live there, this
    /// answers the record as it would be written.
    pub async fn warm_tracked(
        self: &Arc<Self>,
        identity: &AgentIdentity,
        session_service: Option<Arc<dyn meerkat_mob::MobSessionService>>,
    ) -> Result<IdentityToolRecord, IdentityRuntimeError> {
        let runtime = Arc::clone(self);
        let identity = identity.clone();
        self.run_tracked_foreground(async move {
            runtime.warm(&identity, session_service.as_ref()).await
        })
        .await
    }

    /// The `meta/identity/resolved_tools` answer for `identity`, whose
    /// status names `session_id` (`supplied` is the id the caller used, which
    /// the answer echoes). A member live in this process answers its live
    /// session's tools. A member Core holds Dormant answers the tools its last
    /// build on this session had, from its tool record, or the typed
    /// `no_build_recorded` answer when no build of it on this session is
    /// recorded yet. No read wakes the member or calls the customizer.
    pub(crate) async fn resolved_tools_answer(
        &self,
        identity: &AgentIdentity,
        supplied: &str,
        session_id: SessionId,
        session_service: Option<&Arc<dyn meerkat_mob::MobSessionService>>,
    ) -> Result<serde_json::Value, String> {
        use crate::mob_handle_runtime::{
            ResolvedToolsSnapshot, ResolvedToolsSource, live_resolved_tools_for_session,
            resolved_tools_answer,
        };
        if let Some(snapshot) =
            live_resolved_tools_for_session(session_service, supplied, session_id.clone())
                .await
                .map_err(|error| error.to_string())?
        {
            return Ok(resolved_tools_answer(&snapshot, ResolvedToolsSource::Live));
        }
        let record = self
            .last_built_tools(identity)
            .await
            .map_err(|error| error.to_string())?
            .filter(|record| record.session_id == session_id);
        let (tools, source) = match record {
            Some(record) => (
                record.tools,
                ResolvedToolsSource::Recorded {
                    record_revision: record.record_revision,
                    published_at_ms: record.published_at_ms,
                },
            ),
            None => (Vec::new(), ResolvedToolsSource::NoBuildRecorded),
        };
        Ok(resolved_tools_answer(
            &ResolvedToolsSnapshot {
                identity: supplied.to_string(),
                session_id: session_id.to_string(),
                tools,
            },
            source,
        ))
    }

    /// What `identity`'s member has mounted, for the read of an agent's
    /// tools: the tools of its session in this process, each with whether
    /// the model can reach it and whether it can be called; or, for a
    /// member that is not materialized here, the tools of its last recorded
    /// build on its session with that build's time; or nothing, for an
    /// agent with no session, with no recorded build, or whose state could
    /// not be read. Only the currently seated session may answer live:
    /// status can also name the last binding of a retired member. It wakes
    /// no member and calls no customizer.
    pub(crate) async fn mounted_tools(
        &self,
        identity: &AgentIdentity,
        live_session: Option<&SessionId>,
    ) -> crate::identity_creation::Mounted {
        use crate::identity_creation::{LiveCallable, LiveTool, Mounted};
        let session_id = match self.status(identity).await {
            Ok(status) => match status.session_id {
                Some(session_id) => session_id,
                None => return Mounted::None,
            },
            Err(error) => {
                tracing::debug!(
                    %identity,
                    %error,
                    "an agent's status could not be read for the read of its tools"
                );
                return Mounted::None;
            }
        };
        if live_session == Some(&session_id)
            && let Some(bridge) = self.bridge.as_ref()
            && let Some(sessions) = bridge.member_session_service()
            && let Some(registration) = bridge.member_registration(&session_id).await
            && registration.session_id() == &session_id
        {
            match sessions.tool_catalog_view(&session_id).await {
                Ok(Some(view)) => {
                    let tools = view
                        .entries
                        .into_iter()
                        .map(|entry| LiveTool {
                            reached: matches!(
                                entry.visibility,
                                meerkat_core::ToolCatalogVisibility::Visible
                                    | meerkat_core::ToolCatalogVisibility::Deferred
                            ),
                            callable: match entry.callability {
                                meerkat_core::ToolCallability::Callable => LiveCallable::Yes,
                                meerkat_core::ToolCallability::Unavailable(reason) => {
                                    LiveCallable::No(
                                        serde_json::to_value(reason)
                                            .ok()
                                            .and_then(|token| token.as_str().map(str::to_owned))
                                            .unwrap_or_else(|| reason.to_string()),
                                    )
                                }
                            },
                            name: entry.name.into_string(),
                        })
                        .collect();
                    return self.checked_live_tools(&registration, tools).await;
                }
                // A service that reports no catalog view answers the names
                // its session shows; whether each can be called is not
                // known.
                Ok(None) => {
                    if let Ok(Some(snapshot)) =
                        crate::mob_handle_runtime::live_resolved_tools_for_session(
                            Some(&sessions),
                            identity.as_str(),
                            session_id.clone(),
                        )
                        .await
                    {
                        let tools = snapshot
                            .tools
                            .into_iter()
                            .map(|name| LiveTool {
                                name,
                                reached: true,
                                callable: LiveCallable::NotKnown,
                            })
                            .collect();
                        return self.checked_live_tools(&registration, tools).await;
                    }
                }
                // The session is not live in this process.
                Err(meerkat_core::service::SessionError::NotFound { .. }) => {}
                Err(error) => {
                    tracing::debug!(
                        %identity,
                        %error,
                        "a member's live tools could not be read for the read of its tools"
                    );
                }
            }
        }
        match self.last_built_tools(identity).await {
            Ok(Some(record)) if record.session_id == session_id => Mounted::Recorded {
                names: record.tools,
                as_of_ms: record.published_at_ms,
            },
            _ => Mounted::None,
        }
    }

    /// A release followed by a wake can keep the same identity, session
    /// and generation. Only the original runtime registration can attest
    /// to tools read from its dispatcher. Never publish its answer for
    /// a successor, even one that reused the same durable epoch.
    pub(crate) async fn checked_live_tools(
        &self,
        registration: &meerkat_runtime::RuntimeSessionRegistrationWitness,
        tools: Vec<crate::identity_creation::LiveTool>,
    ) -> crate::identity_creation::Mounted {
        use crate::identity_creation::Mounted;
        if let Some(bridge) = self.bridge.as_ref()
            && bridge
                .member_registration(registration.session_id())
                .await
                .as_ref()
                == Some(registration)
        {
            Mounted::Live(tools)
        } else {
            Mounted::None
        }
    }

    /// `identity`'s last-published tool record, if a build of it was ever
    /// recorded. Read-only: no wake, no customizer call.
    pub(crate) async fn last_built_tools(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<IdentityToolRecord>, IdentityRuntimeError> {
        let (store, mob_id) = self.identity_record_store();
        store
            .identity_tool_record(&mob_id, identity.as_str())
            .await
            .map_err(|error| IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!("reading the identity's tool record: {error}"),
            })
    }
}
