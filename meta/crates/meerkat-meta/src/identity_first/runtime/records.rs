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
    /// does. A failed write is logged; the record stays as it was.
    ///
    /// A candidate launch records no build: the record is kept in the
    /// metadata store it shares with the authoritative launch, and stays as
    /// that launch's last build wrote it. A candidate builds no member, so
    /// Core reports none to it; this holds for any report that reaches it.
    pub(crate) async fn record_built_tools(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
    ) {
        if self.is_candidate_launch() {
            tracing::warn!(
                %identity,
                "candidate launch census: a build of the identity's member is not recorded; \
                 its tool record stays as the authoritative launch's last build wrote it"
            );
            return;
        }
        if let Err(error) = self.write_built_tools(identity, session_id, tools).await {
            tracing::warn!(
                %identity,
                %error,
                "the visible tools of the identity's build could not be recorded; \
                 resolved_tools answers its previous record until the next build"
            );
        }
    }

    /// [`Self::record_built_tools`], answering the record written or the
    /// store's error.
    pub(crate) async fn write_built_tools(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        tools: Vec<String>,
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
        store.set_identity_tool_record(&record).await?;
        Ok(record)
    }

    /// Warm `identity`: ask Core to materialize its member (Core's wake, the
    /// operator's cause, through the build preparation), delivering no input
    /// and adding nothing to its transcript, then write its live tools to its
    /// tool record. Answers the record once the member is live and the record
    /// is written, or the wake's typed refusal. Idempotent: a member already
    /// live is not built again, and its record is written again from its live
    /// session.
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
        let snapshot = crate::mob_handle_runtime::live_resolved_tools_for_session(
            session_service,
            identity.as_str(),
            session_id.clone(),
        )
        .await
        .map_err(|error| {
            IdentityRuntimeError::Internal(format!(
                "reading the warmed member's live tools: {error}"
            ))
        })?
        .ok_or_else(|| {
            not_live("the member was released before its live tools were read; retry the warm")
        })?;
        self.write_built_tools(identity, &session_id, snapshot.tools)
            .await
            .map_err(|error| IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!("writing the identity's tool record: {error}"),
            })
    }

    /// Warm `identity` (`meta/identity/warm`): ask Core to materialize its
    /// member, delivering no input and adding nothing to its transcript, then
    /// write its live tools to its tool record, as a tracked foreground
    /// operation, so a shutdown waits for it. Answers the record once the
    /// member is live and the record is written, or the wake's typed refusal.
    /// Idempotent: a member already live is not built again.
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
    /// not be read. It wakes no member and calls no customizer.
    pub(crate) async fn mounted_tools(
        &self,
        identity: &AgentIdentity,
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
        let sessions = self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.member_session_service());
        if let Some(sessions) = sessions.as_ref() {
            match sessions.tool_catalog_view(&session_id).await {
                Ok(Some(view)) => {
                    return Mounted::Live(
                        view.entries
                            .into_iter()
                            .map(|entry| LiveTool {
                                reached: entry.visibility
                                    != meerkat_core::ToolCatalogVisibility::Hidden,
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
                            .collect(),
                    );
                }
                // A service that reports no catalog view answers the names
                // its session shows; whether each can be called is not
                // known.
                Ok(None) => {
                    if let Ok(Some(snapshot)) =
                        crate::mob_handle_runtime::live_resolved_tools_for_session(
                            Some(sessions),
                            identity.as_str(),
                            session_id.clone(),
                        )
                        .await
                    {
                        return Mounted::Live(
                            snapshot
                                .tools
                                .into_iter()
                                .map(|name| LiveTool {
                                    name,
                                    reached: true,
                                    callable: LiveCallable::NotKnown,
                                })
                                .collect(),
                        );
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
