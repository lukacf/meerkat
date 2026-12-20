//! WorkGraph-backed scheduling material for parallel live delegation.
//!
//! Every client delegation becomes one item in the mob's shared WorkGraph.
//! The coordinator claims items on behalf of the durable fork it starts, and
//! forks record their own outcome with the ordinary `workgraph_*` tools.
//! Nothing here inspects transcript or result text: every scheduling
//! decision reads WorkGraph status, edges, and readiness facts only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use meerkat::{
    AddEvidenceRequest, ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest,
    WorkEdgeKind, WorkEvidenceRef, WorkGraphService, WorkGraphSnapshot, WorkGraphSnapshotFilter,
    WorkItem, WorkItemId, WorkOwner, WorkOwnerKey, WorkStatus,
};
use meerkat_core::LiveChannelId;
use meerkat_core::ops::OperationId;
use meerkat_runtime::live_execution::LiveDelegationNarrationKind;
use sha2::{Digest, Sha256};

/// Per-channel bound on concurrently running live delegation workers. The
/// generated machine enforces the same bound; the coordinator uses this copy
/// only to decide which queued item to offer next.
pub(super) const LIVE_DELEGATION_CHANNEL_WORKER_CAP: usize =
    meerkat_runtime::live_execution::LIVE_DELEGATION_CHANNEL_WORKER_CAP as usize;

/// Label every voice delegation item carries.
pub(super) const VOICE_WORK_LABEL: &str = "voice";

/// Evidence kind naming the live delegation operation a voice item belongs
/// to, so restart recovery finds the item of an operation it settles.
const OPERATION_EVIDENCE_KIND: &str = "live_delegation_operation";

const WORK_TITLE_CHARS: usize = 200;
const NARRATION_TITLE_CHARS: usize = 120;

/// Carried by the Completed narration, which travels in the result's own
/// commentary event ahead of the result text, so it is in context before the
/// model's first readout (a result cue is skipped once the model has voiced
/// the result). Turbo S S104 R1: the user's request said "read it back to
/// me", the result carried the ode's last line, and the voice summarized it
/// away.
const RESULT_READ_BACK: &str =
    "If the user asked to have it read back, read it back word for word.";
const EVIDENCE_SUMMARY_CHARS: usize = 1024;
const RESULT_CONTEXT_CHARS: usize = 8 * 1024;
const RESULT_EVIDENCE_DIGEST_DOMAIN: &[u8] = b"meerkat.live-delegation-work-result.v1\0";

/// Channel-scoped label so one snapshot can serve one channel's queue.
pub(super) fn channel_work_label(channel_id: &LiveChannelId) -> String {
    format!("live-channel:{channel_id}")
}

/// The WorkGraph item bound to one live delegation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VoiceWorkItem {
    pub id: WorkItemId,
    pub title: String,
}

/// Exact WorkGraph facts about one item after its worker's turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WorkItemDisposition {
    /// The worker closed the item as completed.
    Completed,
    /// The worker closed the item as failed.
    Failed,
    /// The worker closed the item as cancelled.
    Cancelled,
    /// The worker still holds the claim; it never closed the item.
    InProgress,
    /// The worker released the item and it is ready again with no blockers.
    ReleasedReady,
    /// The item waits: it was released behind unresolved `blocks` edges, or
    /// the worker marked it blocked outright. `blockers` are the unfinished
    /// items it depends on, by id and title, in edge order.
    Waiting {
        blockers: Vec<(WorkItemId, String)>,
        explicit_block: bool,
    },
}

impl WorkItemDisposition {
    pub(super) const fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

pub(super) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// Short spoken label for one delegation. Titles are user speech: they are
/// data carried verbatim into a fixed template, never interpreted.
pub(super) fn narration_title(transcript: &str) -> String {
    truncate_chars(transcript, NARRATION_TITLE_CHARS)
}

/// The user's words for a request at the post-close bound: a result merged
/// after the call closed replays on the reopened channel under them, and a
/// read-back request sits at the end of a long request ("... make sure the
/// last line mentions a lantern. Read it back to me."), past the narration
/// bound (S104 on the first post-close framing build).
const POST_CLOSE_REQUEST_CHARS: usize = 400;

pub(super) fn post_close_request(transcript: &str) -> String {
    truncate_chars(transcript, POST_CLOSE_REQUEST_CHARS)
}

/// The user words a delegation's narrations quote: the user's last turn
/// before the delegation, not the whole executor window.
///
/// The executor window holds every user transcript since the previous
/// delegation, so it also holds turns the model already answered natively.
/// Quoted back to the model as `Started voice request: "..."`, those turns
/// read as part of a request the executor owns: S106 r2 labelled the
/// lighthouse request with "the venue for the launch is Lisbon", and "which
/// venue did I mention" was then delegated. The last turn is the open user
/// turn the delegation terminated (`final_transcript`, no represented rows)
/// or, for a delegation that arrived after the model spoke, the last user
/// row it re-presents. A speaker change ends a user turn, so turns before
/// the last one are separated from it by model speech.
///
/// Only the label narrows. The provider marks no difference between a
/// model backchannel ("mm-hm") and a substantive answer (transcript deltas
/// carry only text and a timeline span), so a request the user split
/// around a backchannel still reaches the executor whole, with the
/// assistant's own words as labelled context.
pub(super) fn delegation_title_transcript<'a>(
    final_transcript: &'a str,
    represented_user_rows: &'a [meerkat_core::RepresentedLiveUserRow],
    request_transcript: &'a str,
) -> &'a str {
    let last_turn = represented_user_rows
        .last()
        .map_or(final_transcript, |row| row.text.as_str());
    if last_turn.trim().is_empty() {
        request_transcript
    } else {
        last_turn
    }
}

/// Constant narration templates. The only variable parts are item titles
/// and counts supplied by the scheduler.
pub(super) fn narration_text(
    kind: LiveDelegationNarrationKind,
    title: &str,
    running_ahead: usize,
    blockers: &[String],
    explicit_block: bool,
) -> String {
    match kind {
        LiveDelegationNarrationKind::Queued => format!(
            "Voice request queued: \"{title}\". {running_ahead} request(s) are running ahead of it; it starts when a slot frees."
        ),
        LiveDelegationNarrationKind::Claimed => {
            format!("Started voice request: \"{title}\".")
        }
        LiveDelegationNarrationKind::Blocked => {
            if blockers.is_empty() {
                if explicit_block {
                    format!(
                        "Voice request \"{title}\" is blocked by its worker and will not continue on its own."
                    )
                } else {
                    format!(
                        "Voice request \"{title}\" is waiting on another request to finish first."
                    )
                }
            } else {
                let names = blockers
                    .iter()
                    .map(|blocker| format!("\"{blocker}\""))
                    .collect::<Vec<_>>()
                    .join(" and ");
                format!("Voice request \"{title}\" is waiting for {names} to finish first.")
            }
        }
        LiveDelegationNarrationKind::Completed => {
            format!("Finished voice request: \"{title}\". The result follows. {RESULT_READ_BACK}")
        }
        LiveDelegationNarrationKind::SourceBusy => format!(
            "Voice request \"{title}\" is waiting for the assistant to finish its current turn before it starts."
        ),
        LiveDelegationNarrationKind::Failed => {
            format!("Voice request \"{title}\" could not be completed.")
        }
        // Never spoken: the provider adapter words its own finished notice
        // (`note_delegation_finished`). This is its plain description.
        LiveDelegationNarrationKind::FinishedPending => {
            format!(
                "Voice request \"{title}\" has finished; its result has not been delivered yet."
            )
        }
    }
}

/// The Failed narration of a worker whose turn completed without an answer
/// while its work item was not closed as completed. Whether the worker acted
/// before it ended is not known, so the sentence does not say the request
/// could not be completed.
pub(super) fn ended_without_answer_narration_text(title: &str) -> String {
    format!("Voice request \"{title}\" ended without an answer; it may have acted before it ended.")
}

/// The host-authored sentence that stands in for the answer a worker did not
/// give: its work item was closed as completed and its turn ended without
/// one. The work was done, and this sentence is released as the result. It is
/// the one result that is not the worker's own text.
pub(super) fn host_sentence_for_missing_answer(title: &str) -> String {
    format!("Voice request \"{title}\" was completed; the worker gave no further answer.")
}

/// Briefing appended to a live delegation fork's instructions. It names the
/// item the fork already holds and the exact tool calls for completion and
/// for waiting on a sibling. No fork ever decides scheduling by reading
/// transcripts: it declares dependencies with `workgraph_link`.
pub(super) fn fork_work_instructions(item: &VoiceWorkItem) -> String {
    let id = item.id.as_str();
    let title = truncate_chars(&item.title, NARRATION_TITLE_CHARS);
    let label = VOICE_WORK_LABEL;
    format!(
        "Live delegation worker briefing. You are a forked worker executing one committed voice request. \
It is tracked as WorkGraph item {id} (\"{title}\") in this mob's shared WorkGraph, and the claim on that item is already yours.\n\
- When the work is done: call workgraph_add_evidence on {id} with a one-paragraph summary of the outcome, then workgraph_close on {id} with status \"completed\" (read the current expected_revision with workgraph_get first).\n\
- If you cannot finish without the result of another voice request that is still queued or running: call workgraph_list with label \"{label}\" to find its item id, call workgraph_link with kind \"blocks\", from_id set to that item and to_id set to {id}, then call workgraph_release on {id} and end your turn with one short sentence. You will be restarted with that request's result once it has finished. Never poll or wait for it inside this turn.\n\
- If the request cannot be done at all: close {id} with status \"failed\" and explain why in your final answer.\n\
Your final answer is spoken to the user by the voice layer, so keep it direct and complete."
    )
}

/// Task text for a worker restarted after waiting on sibling results.
pub(super) fn task_with_waited_results(task: &str, waited: &[(String, String)]) -> String {
    if waited.is_empty() {
        return task.to_string();
    }
    let mut text = String::from("Results of the voice requests this one waited for:\n");
    for (title, result) in waited {
        text.push_str(&format!(
            "- \"{}\": {}\n",
            truncate_chars(title, NARRATION_TITLE_CHARS),
            truncate_chars(result, RESULT_CONTEXT_CHARS)
        ));
    }
    text.push('\n');
    text.push_str(task);
    text
}

/// Task preface for a worker restarted after the requests it waited for
/// ended without a result (failed or cancelled). The worker proceeds with
/// what it has instead of waiting forever on a dependency that will never
/// complete.
pub(super) fn task_after_failed_blockers(task: &str, failed: &[(WorkItemId, String)]) -> String {
    if failed.is_empty() {
        return task.to_string();
    }
    let mut text = String::from(
        "The voice requests this one waited for ended without a result (failed or cancelled):\n",
    );
    for (_, title) in failed {
        text.push_str(&format!(
            "- \"{}\"\n",
            truncate_chars(title, NARRATION_TITLE_CHARS)
        ));
    }
    text.push_str("Proceed without their results; say plainly what is missing if it matters.\n\n");
    text.push_str(task);
    text
}

/// Evidence summary recorded on a voice item that is replaced because the
/// items it depended on ended without completing.
fn failed_blockers_evidence_summary(failed: &[(WorkItemId, String)]) -> String {
    let names = failed
        .iter()
        .map(|(id, title)| {
            format!(
                "{id} (\"{}\")",
                truncate_chars(title, NARRATION_TITLE_CHARS)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    truncate_chars(
        &format!("replaced after its blockers ended without completing: {names}"),
        EVIDENCE_SUMMARY_CHARS,
    )
}

/// One channel's scheduling facts, read from a single WorkGraph snapshot.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct ChannelReadiness {
    /// Items the WorkGraph reports ready to claim.
    pub ready: HashSet<WorkItemId>,
    /// Open items whose every unresolved `blocks` edge comes from an item
    /// that ended Failed or Cancelled. The WorkGraph never reports these
    /// ready (only a Completed blocker satisfies an edge), so the scheduler
    /// restarts them with a replacement item and a preface naming what did
    /// not finish. Keyed by item, in edge order.
    pub blockers_failed: HashMap<WorkItemId, Vec<(WorkItemId, String)>>,
}

/// Text queued on the source member when a fork finishes after its voice
/// channel closed: the result still merges into the canonical conversation.
pub(super) fn post_close_merge_text(title: &str, result: &str) -> String {
    format!(
        "Result of the voice request \"{}\", which finished after the voice call ended. Integrate it into the conversation; do not restart the task.\n\n{}",
        truncate_chars(title, NARRATION_TITLE_CHARS),
        truncate_chars(result, RESULT_CONTEXT_CHARS)
    )
}

fn result_evidence_digest(result: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(RESULT_EVIDENCE_DIGEST_DOMAIN);
    hasher.update((result.len() as u64).to_be_bytes());
    hasher.update(result.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

/// What closing a voice work item came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkItemCloseOutcome {
    /// The item was closed (with its result evidence, when there was one).
    Closed,
    /// The item was already terminal; nothing was written.
    AlreadyTerminal,
    /// The item no longer exists (the store pruned or never kept it);
    /// nothing was written.
    NotFound,
}

/// Which step of closing a voice work item failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkItemClosePhase {
    /// Reading the item.
    Read,
    /// Attaching the result evidence.
    Evidence,
    /// The close itself.
    Close,
}

/// A failed attempt to close a voice work item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkItemCloseFailure {
    pub(super) phase: WorkItemClosePhase,
    /// A stale revision or a store error: another attempt may succeed. A
    /// conflict or an invalid transition will not.
    pub(super) retryable: bool,
    pub(super) message: String,
}

impl WorkItemCloseFailure {
    fn from_error(
        phase: WorkItemClosePhase,
        error: &meerkat::WorkGraphError,
        what: String,
    ) -> Self {
        Self {
            phase,
            retryable: matches!(
                error,
                meerkat::WorkGraphError::StaleRevision { .. } | meerkat::WorkGraphError::Store(_)
            ),
            message: format!("{what}: {error}"),
        }
    }
}

impl std::fmt::Display for WorkItemCloseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The voice items a scheduling decision reads: every voice item of every
/// channel, terminal ones included (blockers may have finished, and may
/// belong to another channel).
fn voice_snapshot_filter() -> WorkGraphSnapshotFilter {
    WorkGraphSnapshotFilter {
        labels: vec![VOICE_WORK_LABEL.to_string()],
        include_terminal: true,
        ..WorkGraphSnapshotFilter::default()
    }
}

/// WorkGraph access scoped the way the mob's members see it.
#[derive(Clone)]
pub(super) struct VoiceWorkGraph {
    service: WorkGraphService,
    /// Namespace snapshots taken to classify a worker's item (test count).
    #[cfg(test)]
    classification_snapshots: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Closes that fail with an injected transient store fault (test hook).
    #[cfg(test)]
    injected_close_faults: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl VoiceWorkGraph {
    pub(super) fn new(service: WorkGraphService) -> Self {
        Self {
            service,
            #[cfg(test)]
            classification_snapshots: std::sync::Arc::default(),
            #[cfg(test)]
            injected_close_faults: std::sync::Arc::default(),
        }
    }

    pub(super) async fn create_item(
        &self,
        channel_id: &LiveChannelId,
        session_id: &meerkat_core::SessionId,
        delegation_ref: &str,
        operation_id: &OperationId,
        transcript: &str,
    ) -> Result<VoiceWorkItem, String> {
        self.create_item_with_evidence(
            channel_id,
            session_id,
            delegation_ref,
            operation_id,
            transcript,
            None,
        )
        .await
    }

    /// Replace `item`, whose blockers ended without completing, with a fresh
    /// item carrying the same request and no dependency edges. The old item
    /// closes Cancelled with the failed blockers recorded as evidence; the
    /// new item references it. The generated machine operation is unchanged:
    /// only the WorkGraph binding of the delegation moves.
    #[allow(
        clippy::too_many_arguments,
        reason = "the replacement carries the delegation's channel, session, provider and operation identity"
    )]
    pub(super) async fn replace_after_failed_blockers(
        &self,
        item: &VoiceWorkItem,
        failed: &[(WorkItemId, String)],
        channel_id: &LiveChannelId,
        session_id: &meerkat_core::SessionId,
        delegation_ref: &str,
        operation_id: &OperationId,
        transcript: &str,
    ) -> Result<VoiceWorkItem, String> {
        self.close(
            &item.id,
            WorkStatus::Cancelled,
            Some(&failed_blockers_evidence_summary(failed)),
        )
        .await
        .map_err(|failure| failure.message)?;
        self.create_item_with_evidence(
            channel_id,
            session_id,
            delegation_ref,
            operation_id,
            transcript,
            Some(
                WorkEvidenceRef::new("superseded_voice_item", item.id.to_string())
                    .with_label("replaced voice item")
                    .with_summary(failed_blockers_evidence_summary(failed)),
            ),
        )
        .await
    }

    async fn create_item_with_evidence(
        &self,
        channel_id: &LiveChannelId,
        session_id: &meerkat_core::SessionId,
        delegation_ref: &str,
        operation_id: &OperationId,
        transcript: &str,
        extra_evidence: Option<WorkEvidenceRef>,
    ) -> Result<VoiceWorkItem, String> {
        let title = truncate_chars(transcript, WORK_TITLE_CHARS);
        let mut labels = BTreeSet::new();
        labels.insert(VOICE_WORK_LABEL.to_string());
        labels.insert(channel_work_label(channel_id));
        let mut evidence_refs = vec![
            WorkEvidenceRef::new("live_delegation", delegation_ref)
                .with_label("provider delegation"),
            WorkEvidenceRef::new("live_channel", channel_id.to_string()).with_label("live channel"),
            WorkEvidenceRef::new("live_session", session_id.to_string())
                .with_label("source session"),
            WorkEvidenceRef::new(OPERATION_EVIDENCE_KIND, operation_id.to_string())
                .with_label("live delegation operation"),
        ];
        evidence_refs.extend(extra_evidence);
        let item = self
            .service
            .create(CreateWorkItemRequest {
                title: title.clone(),
                description: Some(transcript.trim().to_string()),
                labels,
                evidence_refs,
                ..CreateWorkItemRequest::default()
            })
            .await
            .map_err(|error| format!("voice work item creation failed: {error}"))?;
        Ok(VoiceWorkItem { id: item.id, title })
    }

    /// Make the next `count` closes fail with a transient store fault.
    #[cfg(test)]
    pub(super) fn inject_close_faults(&self, count: usize) {
        self.injected_close_faults
            .store(count, std::sync::atomic::Ordering::SeqCst);
    }

    /// Attach evidence under the result digest id of `summary` with content
    /// that differs from what the close would write.
    #[cfg(test)]
    #[allow(clippy::expect_used)]
    pub(super) async fn add_conflicting_result_evidence(&self, item: &WorkItemId, summary: &str) {
        let current = self.get(item).await.expect("item");
        self.service
            .add_evidence(AddEvidenceRequest {
                id: item.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                evidence: WorkEvidenceRef::new(
                    "live_delegation_result",
                    result_evidence_digest(summary),
                )
                .with_label("a different label")
                .with_summary("different content"),
            })
            .await
            .expect("conflicting evidence");
    }

    /// Every voice item in one uncut namespace observation, however many the
    /// mob holds: each scheduling decision reads one consistent snapshot of
    /// the items, their edges and their readiness.
    async fn voice_snapshot(&self) -> Result<WorkGraphSnapshot, String> {
        self.service
            .snapshot_uncut(voice_snapshot_filter())
            .await
            .map_err(|error| error.to_string())
    }

    async fn get(&self, id: &WorkItemId) -> Result<WorkItem, String> {
        self.service
            .get(None, None, id.clone())
            .await
            .map_err(|error| format!("voice work item {id} read failed: {error}"))
    }

    /// Scheduling facts for one channel's queue, read from one snapshot of
    /// the voice items of every channel (blockers may belong to another
    /// channel).
    pub(super) async fn channel_readiness(
        &self,
        channel_id: &LiveChannelId,
    ) -> Result<ChannelReadiness, String> {
        let snapshot = self
            .voice_snapshot()
            .await
            .map_err(|error| format!("voice work readiness snapshot failed: {error}"))?;
        let channel_label = channel_work_label(channel_id);
        let items_by_id = snapshot
            .items
            .iter()
            .map(|item| (item.id.clone(), item))
            .collect::<BTreeMap<_, _>>();
        let ready = snapshot
            .ready_item_ids
            .iter()
            .filter(|id| {
                items_by_id
                    .get(*id)
                    .is_some_and(|item| item.labels.contains(&channel_label))
            })
            .cloned()
            .collect::<HashSet<_>>();
        let mut blockers_failed = HashMap::new();
        for item in snapshot
            .items
            .iter()
            .filter(|item| item.labels.contains(&channel_label) && item.status == WorkStatus::Open)
        {
            let mut failed = Vec::new();
            let mut waiting = false;
            for edge in snapshot
                .edges
                .iter()
                .filter(|edge| edge.kind == WorkEdgeKind::Blocks && edge.to_id == item.id)
            {
                let Some(blocker) = items_by_id.get(&edge.from_id).copied() else {
                    waiting = true;
                    break;
                };
                match meerkat::WorkGraphMachine::terminal_outcome(blocker)
                    .map_err(|error| format!("voice work blocker observation failed: {error}"))?
                {
                    Some(meerkat::WorkItemEnd::Completed) => {}
                    Some(meerkat::WorkItemEnd::Failed | meerkat::WorkItemEnd::Cancelled) => {
                        failed.push((blocker.id.clone(), blocker.title.clone()));
                    }
                    None => {
                        waiting = true;
                        break;
                    }
                }
            }
            if !waiting && !failed.is_empty() {
                blockers_failed.insert(item.id.clone(), failed);
            }
        }
        Ok(ChannelReadiness {
            ready,
            blockers_failed,
        })
    }

    /// The open voice item of `channel_id` that names `operation_id`, if any.
    pub(super) async fn open_item_of_operation(
        &self,
        channel_id: &LiveChannelId,
        operation_id: &OperationId,
    ) -> Result<Option<WorkItemId>, String> {
        let snapshot = self
            .voice_snapshot()
            .await
            .map_err(|error| format!("voice work snapshot failed: {error}"))?;
        let label = channel_work_label(channel_id);
        let operation = operation_id.to_string();
        for item in snapshot.items {
            if item.labels.contains(&label)
                && item.evidence_refs.iter().any(|evidence| {
                    evidence.kind == OPERATION_EVIDENCE_KIND && evidence.id == operation
                })
                && !meerkat::WorkGraphMachine::classify_terminality(&item)
                    .map_err(|error| format!("voice work observation failed: {error}"))?
            {
                return Ok(Some(item.id));
            }
        }
        Ok(None)
    }

    /// Claim `item` for the exact worker about to run it.
    pub(super) async fn claim(
        &self,
        item: &WorkItemId,
        worker_identity: &str,
    ) -> Result<(), String> {
        let current = self.get(item).await?;
        let owner = WorkOwner {
            key: WorkOwnerKey::agent(worker_identity)
                .map_err(|error| format!("voice worker owner key rejected: {error}"))?,
            display_name: Some(worker_identity.to_string()),
        };
        self.service
            .claim(ClaimWorkItemRequest {
                id: item.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                owner,
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .map(|_| ())
            .map_err(|error| format!("voice work item {item} claim failed: {error}"))
    }

    /// Classify the item after its worker's bounded turn ended. The four
    /// simple statuses come from the item alone; only Open and Blocked need
    /// the namespace snapshot, whose readiness (child joins, time windows,
    /// blockers) is one coherent observation of the item and its graph.
    pub(super) async fn disposition_after_worker_turn(
        &self,
        item: &WorkItemId,
    ) -> Result<WorkItemDisposition, String> {
        match self.get(item).await?.status {
            WorkStatus::Completed => return Ok(WorkItemDisposition::Completed),
            WorkStatus::Failed => return Ok(WorkItemDisposition::Failed),
            WorkStatus::Cancelled => return Ok(WorkItemDisposition::Cancelled),
            WorkStatus::InProgress => return Ok(WorkItemDisposition::InProgress),
            WorkStatus::Open | WorkStatus::Blocked => {}
        }
        #[cfg(test)]
        self.classification_snapshots
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let snapshot = self
            .voice_snapshot()
            .await
            .map_err(|error| format!("voice work snapshot failed: {error}"))?;
        let items_by_id = snapshot
            .items
            .iter()
            .map(|item| (item.id.clone(), item))
            .collect::<BTreeMap<_, _>>();
        let current = items_by_id
            .get(item)
            .copied()
            .ok_or_else(|| format!("voice work item {item} is missing from its namespace"))?;
        Ok(match current.status {
            WorkStatus::Completed => WorkItemDisposition::Completed,
            WorkStatus::Failed => WorkItemDisposition::Failed,
            WorkStatus::Cancelled => WorkItemDisposition::Cancelled,
            WorkStatus::InProgress => WorkItemDisposition::InProgress,
            WorkStatus::Open | WorkStatus::Blocked => {
                let blockers = snapshot
                    .edges
                    .iter()
                    .filter(|edge| edge.kind == WorkEdgeKind::Blocks && &edge.to_id == item)
                    .filter_map(|edge| items_by_id.get(&edge.from_id).copied())
                    .filter(|blocker| blocker.status != WorkStatus::Completed)
                    .map(|blocker| (blocker.id.clone(), blocker.title.clone()))
                    .collect::<Vec<_>>();
                let explicit_block = current.status == WorkStatus::Blocked;
                if !explicit_block && blockers.is_empty() && snapshot.ready_item_ids.contains(item)
                {
                    WorkItemDisposition::ReleasedReady
                } else {
                    WorkItemDisposition::Waiting {
                        blockers,
                        explicit_block,
                    }
                }
            }
        })
    }

    /// Close an item the worker left open, attaching the result summary as
    /// self-attested evidence first. A terminal item is left as it is. Safe
    /// to replay: the evidence id is a digest of the result, so evidence a
    /// failed earlier attempt already attached is not added twice, and a
    /// replay after the close finds the item terminal.
    pub(super) async fn close(
        &self,
        item: &WorkItemId,
        status: WorkStatus,
        result_summary: Option<&str>,
    ) -> Result<WorkItemCloseOutcome, WorkItemCloseFailure> {
        #[cfg(test)]
        if self
            .injected_close_faults
            .fetch_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |left| left.checked_sub(1),
            )
            .is_ok()
        {
            return Err(WorkItemCloseFailure::from_error(
                WorkItemClosePhase::Close,
                &meerkat::WorkGraphError::Store("injected transient fault".to_string()),
                format!("voice work item {item} close failed"),
            ));
        }
        let mut current = match self.service.get(None, None, item.clone()).await {
            Ok(current) => current,
            Err(meerkat::WorkGraphError::NotFound { .. }) => {
                return Ok(WorkItemCloseOutcome::NotFound);
            }
            Err(error) => {
                return Err(WorkItemCloseFailure::from_error(
                    WorkItemClosePhase::Read,
                    &error,
                    format!("voice work item {item} read failed"),
                ));
            }
        };
        if meerkat::WorkGraphMachine::classify_terminality(&current).map_err(|error| {
            WorkItemCloseFailure::from_error(
                WorkItemClosePhase::Read,
                &error,
                format!("voice work item {item} terminality unavailable"),
            )
        })? {
            return Ok(WorkItemCloseOutcome::AlreadyTerminal);
        }
        if let Some(summary) = result_summary.filter(|summary| !summary.trim().is_empty()) {
            current = self
                .service
                .add_evidence_idempotent(AddEvidenceRequest {
                    id: item.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: current.revision,
                    evidence: WorkEvidenceRef::new(
                        "live_delegation_result",
                        result_evidence_digest(summary),
                    )
                    .with_label("worker result")
                    .with_summary(truncate_chars(summary, EVIDENCE_SUMMARY_CHARS)),
                })
                .await
                .map_err(|error| {
                    WorkItemCloseFailure::from_error(
                        WorkItemClosePhase::Evidence,
                        &error,
                        format!("voice work item {item} evidence failed"),
                    )
                })?;
        }
        self.service
            .close(CloseWorkItemRequest {
                id: item.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                status,
            })
            .await
            .map(|_| WorkItemCloseOutcome::Closed)
            .map_err(|error| {
                WorkItemCloseFailure::from_error(
                    WorkItemClosePhase::Close,
                    &error,
                    format!("voice work item {item} close failed"),
                )
            })
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    reason = "focused template tests use explicit assertion messages"
)]
mod tests {
    use meerkat::WorkGraphStore as _;

    use super::*;

    async fn voice_workgraph() -> VoiceWorkGraph {
        VoiceWorkGraph::new(WorkGraphService::new(std::sync::Arc::new(
            meerkat::MemoryWorkGraphStore::new(),
        )))
    }

    async fn voice_item(workgraph: &VoiceWorkGraph, transcript: &str) -> WorkItemId {
        workgraph
            .create_item(
                &LiveChannelId::new("schedule-test-channel"),
                &meerkat_core::SessionId::new(),
                &format!("delegation-{transcript}"),
                &OperationId::new(),
                transcript,
            )
            .await
            .expect("voice item")
            .id
    }

    /// `count` voice items on the test channel, each closed as completed.
    async fn closed_voice_items(workgraph: &VoiceWorkGraph, count: usize) {
        for index in 0..count {
            let item = voice_item(workgraph, &format!("finished request {index}")).await;
            workgraph
                .close(&item, WorkStatus::Completed, None)
                .await
                .expect("close the voice item");
        }
    }

    /// A new voice item is offered after a long voice history. The
    /// scheduling snapshot read the 100 least recently updated voice items,
    /// all of them closed, so the new item never became ready and the queue
    /// stalled.
    #[tokio::test]
    async fn a_new_voice_item_is_ready_after_150_closed_voice_items() {
        let workgraph = voice_workgraph().await;
        closed_voice_items(&workgraph, 150).await;
        let item = voice_item(&workgraph, "the new request").await;
        let readiness = workgraph
            .channel_readiness(&LiveChannelId::new("schedule-test-channel"))
            .await
            .expect("channel readiness");
        assert!(readiness.ready.contains(&item), "{readiness:?}");
    }

    /// A new voice item is classified after a long voice history. The
    /// classification snapshot read the 100 least recently updated voice
    /// items and reported the worker's item missing from its namespace.
    #[tokio::test]
    async fn a_new_voice_item_is_classified_after_150_closed_voice_items() {
        let workgraph = voice_workgraph().await;
        closed_voice_items(&workgraph, 150).await;
        let item = voice_item(&workgraph, "the new request").await;
        assert_eq!(
            workgraph.disposition_after_worker_turn(&item).await,
            Ok(WorkItemDisposition::ReleasedReady)
        );
    }

    /// The scheduling reads see every voice item: an open voice item and a
    /// blocker with more newer voice items in front of them than a WorkGraph
    /// page holds are both seen.
    #[tokio::test]
    async fn an_open_voice_item_and_a_blocker_past_the_first_page_are_both_seen() {
        let workgraph = voice_workgraph().await;
        let old_open = voice_item(&workgraph, "the old request").await;
        let blocker = voice_item(&workgraph, "the old blocker").await;
        // As many newer voice items as the largest WorkGraph page (1000).
        for index in 0..1000 {
            voice_item(&workgraph, &format!("newer request {index}")).await;
        }
        let waiting = voice_item(&workgraph, "the waiting request").await;
        workgraph
            .service
            .link(meerkat::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: WorkEdgeKind::Blocks,
                from_id: blocker.clone(),
                to_id: waiting.clone(),
            })
            .await
            .expect("blocks edge");

        let readiness = workgraph
            .channel_readiness(&LiveChannelId::new("schedule-test-channel"))
            .await
            .expect("channel readiness");
        assert!(
            readiness.ready.contains(&old_open),
            "the old open voice item is offered"
        );
        assert_eq!(
            workgraph.disposition_after_worker_turn(&waiting).await,
            Ok(WorkItemDisposition::Waiting {
                blockers: vec![(blocker, "the old blocker".to_string())],
                explicit_block: false,
            }),
            "the old blocker is named"
        );
    }

    /// A memory store that counts the namespace snapshots it serves.
    struct CountingSnapshotStore {
        inner: meerkat::MemoryWorkGraphStore,
        snapshots: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl meerkat::WorkGraphStore for CountingSnapshotStore {
        fn kind(&self) -> meerkat::WorkGraphStoreKind {
            self.inner.kind()
        }

        async fn get_store_time_utc(
            &self,
        ) -> Result<chrono::DateTime<chrono::Utc>, meerkat::WorkGraphError> {
            self.inner.get_store_time_utc().await
        }

        async fn insert_item(
            &self,
            item: meerkat::WorkItem,
            event: meerkat::WorkGraphEvent,
        ) -> Result<meerkat::WorkItem, meerkat::WorkGraphError> {
            self.inner.insert_item(item, event).await
        }

        async fn update_item_cas(
            &self,
            item: meerkat::WorkItem,
            expected_previous_revision: u64,
            event: meerkat::WorkGraphEvent,
        ) -> Result<meerkat::WorkItem, meerkat::WorkGraphError> {
            self.inner
                .update_item_cas(item, expected_previous_revision, event)
                .await
        }

        async fn update_item_and_attention_cas(
            &self,
            item: meerkat::WorkItem,
            expected_previous_revision: u64,
            item_event: meerkat::WorkGraphEvent,
            attention_updates: Vec<(meerkat::WorkAttentionBinding, u64, meerkat::WorkGraphEvent)>,
        ) -> Result<meerkat::WorkItem, meerkat::WorkGraphError> {
            self.inner
                .update_item_and_attention_cas(
                    item,
                    expected_previous_revision,
                    item_event,
                    attention_updates,
                )
                .await
        }

        async fn get_item(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
            id: &meerkat::WorkItemId,
        ) -> Result<Option<meerkat::WorkItem>, meerkat::WorkGraphError> {
            self.inner.get_item(realm_id, namespace, id).await
        }

        async fn list_items(
            &self,
            filter: meerkat::WorkItemFilter,
        ) -> Result<Vec<meerkat::WorkItem>, meerkat::WorkGraphError> {
            self.inner.list_items(filter).await
        }

        async fn read_namespace_snapshot(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
        ) -> Result<meerkat::WorkGraphNamespaceRead, meerkat::WorkGraphError> {
            self.snapshots
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner
                .read_namespace_snapshot(realm_id, namespace)
                .await
        }

        async fn list_attention_matching_bounded(
            &self,
            filter: meerkat::AttentionListRequest,
            observed_at: chrono::DateTime<chrono::Utc>,
            limit: usize,
        ) -> Result<Vec<meerkat::WorkAttentionBinding>, meerkat::WorkGraphError> {
            self.inner
                .list_attention_matching_bounded(filter, observed_at, limit)
                .await
        }

        async fn insert_edge(
            &self,
            edge: meerkat::WorkEdge,
            event: meerkat::WorkGraphEvent,
        ) -> Result<meerkat::WorkEdge, meerkat::WorkGraphError> {
            self.inner.insert_edge(edge, event).await
        }

        async fn list_edges(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
        ) -> Result<Vec<meerkat::WorkEdge>, meerkat::WorkGraphError> {
            self.inner.list_edges(realm_id, namespace).await
        }

        async fn list_events(
            &self,
            filter: meerkat::WorkGraphEventFilter,
        ) -> Result<Vec<meerkat::WorkGraphEvent>, meerkat::WorkGraphError> {
            self.inner.list_events(filter).await
        }

        async fn latest_event_seq(
            &self,
            filter: meerkat::WorkGraphEventFilter,
        ) -> Result<Option<i64>, meerkat::WorkGraphError> {
            self.inner.latest_event_seq(filter).await
        }
    }

    /// A scheduling pass reads every voice item, however many, in one
    /// namespace observation: past 1000 voice items readiness and
    /// classification each read the namespace once, and the oldest item is
    /// seen by both.
    #[tokio::test]
    async fn a_voice_scheduling_pass_reads_every_voice_item_in_one_observation() {
        let store = std::sync::Arc::new(CountingSnapshotStore {
            inner: meerkat::MemoryWorkGraphStore::new(),
            snapshots: std::sync::atomic::AtomicUsize::new(0),
        });
        let workgraph = VoiceWorkGraph::new(WorkGraphService::new(store.clone()));
        let oldest = voice_item(&workgraph, "the oldest request").await;
        for index in 0..1000 {
            voice_item(&workgraph, &format!("newer request {index}")).await;
        }
        let reads = || store.snapshots.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(reads(), 0);

        let readiness = workgraph
            .channel_readiness(&LiveChannelId::new("schedule-test-channel"))
            .await
            .expect("channel readiness");
        assert!(
            readiness.ready.contains(&oldest),
            "the oldest of 1001 voice items is offered"
        );
        assert_eq!(reads(), 1, "readiness reads the namespace once");

        assert_eq!(
            workgraph.disposition_after_worker_turn(&oldest).await,
            Ok(WorkItemDisposition::ReleasedReady)
        );
        assert_eq!(reads(), 2, "classification reads the namespace once");
    }

    /// #1820 follow-up: the four simple statuses come from the item alone. A
    /// terminal or running item is classified with no namespace snapshot,
    /// even when a stale Blocks edge still points at it; only Open and
    /// Blocked read the namespace.
    #[tokio::test]
    async fn a_terminal_or_running_item_is_classified_without_a_namespace_read() {
        let workgraph = voice_workgraph().await;
        let blocker = voice_item(&workgraph, "the stale blocker").await;
        let item = voice_item(&workgraph, "the finished work").await;
        // The worker holds the item before the edge appears: a stale edge
        // a member added while it ran.
        workgraph.claim(&item, "worker-a").await.expect("claim");
        workgraph
            .service
            .link(meerkat::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: WorkEdgeKind::Blocks,
                from_id: blocker.clone(),
                to_id: item.clone(),
            })
            .await
            .expect("stale blocks edge");
        let reads = || {
            workgraph
                .classification_snapshots
                .load(std::sync::atomic::Ordering::SeqCst)
        };
        assert!(matches!(
            workgraph.disposition_after_worker_turn(&item).await,
            Ok(WorkItemDisposition::InProgress)
        ));
        assert_eq!(reads(), 0, "a running item needs no snapshot");
        for (status, expected) in [
            (WorkStatus::Completed, WorkItemDisposition::Completed),
            (WorkStatus::Failed, WorkItemDisposition::Failed),
            (WorkStatus::Cancelled, WorkItemDisposition::Cancelled),
        ] {
            let item = voice_item(&workgraph, &format!("work ending {status:?}")).await;
            workgraph.claim(&item, "worker-b").await.expect("claim");
            workgraph
                .close(&item, status, None)
                .await
                .expect("close the item");
            let disposition = workgraph
                .disposition_after_worker_turn(&item)
                .await
                .expect("disposition");
            assert_eq!(
                std::mem::discriminant(&disposition),
                std::mem::discriminant(&expected),
                "{status:?}"
            );
        }
        assert_eq!(reads(), 0, "terminal items need no snapshot");
        let open = voice_item(&workgraph, "still open").await;
        let _ = workgraph.disposition_after_worker_turn(&open).await;
        assert_eq!(reads(), 1, "an Open item is classified from the snapshot");
    }

    /// A close replayed after its result evidence landed (the earlier
    /// attempt failed at the close) attaches no second evidence ref and
    /// closes the item.
    #[tokio::test]
    async fn a_replayed_close_attaches_the_result_evidence_once() {
        let workgraph = voice_workgraph().await;
        let item = voice_item(&workgraph, "the replayed work").await;
        workgraph.claim(&item, "worker").await.expect("claim");
        let summary = "the worker's result";
        let current = workgraph.get(&item).await.expect("item");
        workgraph
            .service
            .add_evidence(AddEvidenceRequest {
                id: item.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                evidence: WorkEvidenceRef::new(
                    "live_delegation_result",
                    result_evidence_digest(summary),
                )
                .with_label("worker result")
                .with_summary(truncate_chars(summary, EVIDENCE_SUMMARY_CHARS)),
            })
            .await
            .expect("evidence from the failed attempt");
        assert_eq!(
            workgraph
                .close(&item, WorkStatus::Completed, Some(summary))
                .await,
            Ok(WorkItemCloseOutcome::Closed)
        );
        let closed = workgraph.get(&item).await.expect("item");
        assert_eq!(closed.status, WorkStatus::Completed);
        assert_eq!(
            closed
                .evidence_refs
                .iter()
                .filter(|evidence| evidence.kind == "live_delegation_result")
                .count(),
            1
        );
        assert_eq!(
            workgraph
                .close(&item, WorkStatus::Completed, Some(summary))
                .await,
            Ok(WorkItemCloseOutcome::AlreadyTerminal),
            "a second replay finds the item terminal"
        );
    }

    #[test]
    fn narration_templates_are_fixed_and_carry_titles_verbatim() {
        let title = "book the \"late\" flight";
        assert_eq!(
            narration_text(LiveDelegationNarrationKind::Queued, title, 4, &[], false),
            "Voice request queued: \"book the \"late\" flight\". 4 request(s) are running ahead of it; it starts when a slot frees."
        );
        assert_eq!(
            narration_text(LiveDelegationNarrationKind::Claimed, title, 0, &[], false),
            "Started voice request: \"book the \"late\" flight\"."
        );
        assert_eq!(
            narration_text(
                LiveDelegationNarrationKind::Blocked,
                title,
                0,
                &["find the fare".to_string(), "check the visa".to_string()],
                false
            ),
            "Voice request \"book the \"late\" flight\" is waiting for \"find the fare\" and \"check the visa\" to finish first."
        );
        assert_eq!(
            narration_text(LiveDelegationNarrationKind::Blocked, title, 0, &[], true),
            "Voice request \"book the \"late\" flight\" is blocked by its worker and will not continue on its own."
        );
        assert_eq!(
            narration_text(LiveDelegationNarrationKind::Completed, title, 0, &[], false),
            "Finished voice request: \"book the \"late\" flight\". The result follows. If the user asked to have it read back, read it back word for word."
        );
        assert_eq!(
            narration_text(
                LiveDelegationNarrationKind::SourceBusy,
                title,
                0,
                &[],
                false
            ),
            "Voice request \"book the \"late\" flight\" is waiting for the assistant to finish its current turn before it starts."
        );
        assert_eq!(
            narration_text(LiveDelegationNarrationKind::Failed, title, 0, &[], false),
            "Voice request \"book the \"late\" flight\" could not be completed."
        );
        assert_eq!(
            ended_without_answer_narration_text(title),
            "Voice request \"book the \"late\" flight\" ended without an answer; it may have acted before it ended."
        );
        assert_eq!(
            host_sentence_for_missing_answer(title),
            "Voice request \"book the \"late\" flight\" was completed; the worker gave no further answer."
        );
    }

    /// The two sentences for a worker that ended without an answer follow the
    /// narrations' rules: one line, no read-back clause, no delegate named.
    /// Neither says the request could not be completed.
    #[test]
    fn sentences_for_a_worker_without_an_answer_follow_the_narration_rules() {
        let title = "write the ode";
        for text in [
            ended_without_answer_narration_text(title),
            host_sentence_for_missing_answer(title),
        ] {
            assert!(!text.contains(RESULT_READ_BACK), "{text}");
            assert!(!text.contains('\n'), "stays one line: {text}");
            assert!(
                !text.to_lowercase().contains("delegat"),
                "names no delegate: {text}"
            );
            assert!(!text.contains("could not be completed"), "{text}");
        }
    }

    /// Only the Completed narration, which precedes the result text, asks
    /// for a word-for-word read-back when the user asked for one; it stays
    /// on the announcement line, ahead of the newline the result follows.
    #[test]
    fn only_the_completed_narration_carries_the_read_back_clause() {
        let title = "write the ode";
        for kind in [
            LiveDelegationNarrationKind::Queued,
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Blocked,
            LiveDelegationNarrationKind::Completed,
            LiveDelegationNarrationKind::SourceBusy,
            LiveDelegationNarrationKind::Failed,
        ] {
            let text = narration_text(kind, title, 0, &[], false);
            assert_eq!(
                text.contains(RESULT_READ_BACK),
                kind == LiveDelegationNarrationKind::Completed,
                "{kind:?}: {text}"
            );
            assert!(!text.contains('\n'), "{kind:?} stays one line");
            assert!(
                !text.to_lowercase().contains("delegat"),
                "{kind:?} names no delegate"
            );
        }
    }

    fn row(text: &str) -> meerkat_core::RepresentedLiveUserRow {
        meerkat_core::RepresentedLiveUserRow {
            item_id: format!("item:{text}"),
            text: text.to_string(),
        }
    }

    /// S106 r2: the lighthouse request terminated an open user turn; the
    /// window also held the codename and venue turns the model had already
    /// answered ("Okay.", "Got it."). The label quotes only the request.
    #[test]
    fn an_open_turn_delegation_is_labelled_by_that_turn_alone() {
        let request = "Quick note for today: the project codename is Saffron. Just say 'Okay'. \
             And the venue for the launch is Lisbon , got it Ask the executor to write a note \
             about lighthouses";
        let title = delegation_title_transcript(
            "it Ask the executor to write a note about lighthouses",
            &[],
            request,
        );
        assert_eq!(
            title,
            "it Ask the executor to write a note about lighthouses"
        );
        assert!(!title.contains("Lisbon"));
    }

    /// S106 r2 channel 2: a delegation that arrived after the model spoke
    /// re-presents the rows finished since the previous delegation, including
    /// the budget-code question the model answered ("Kestrel."). The label
    /// quotes the last row: the request itself.
    #[test]
    fn a_detached_delegation_is_labelled_by_its_last_represented_row() {
        let rows = [
            row("I typed a budget code while the call was down. What was it"),
            row("Have the executor add one closing sentence about foghorns"),
        ];
        let title = delegation_title_transcript(
            "I typed a budget code while the call was down. What was it Have the executor add one closing sentence about foghorns",
            &rows,
            "I typed a budget code while the call was down. What was it Have the executor add one closing sentence about foghorns",
        );
        assert_eq!(
            title,
            "Have the executor add one closing sentence about foghorns"
        );
    }

    /// A request split around a model backchannel: the label quotes the part
    /// after it, and the executor still receives the whole request, because
    /// nothing on the wire tells a backchannel from an answer.
    #[test]
    fn a_backchannel_split_narrows_only_the_label() {
        let request = "Ask the executor to compare the two vendors and tell me which is cheaper";
        let rows = [
            row("Ask the executor to compare the two vendors"),
            row("and tell me which is cheaper"),
        ];
        let title = delegation_title_transcript(
            "Ask the executor to compare the two vendors and tell me which is cheaper",
            &rows,
            request,
        );
        assert_eq!(title, "and tell me which is cheaper");
        let task =
            super::super::delegation_request_text(&super::super::LiveDelegationExecutorInput {
                request_transcript: request.to_string(),
                assistant_context: "Mm-hm.".to_string(),
            });
        assert!(
            task.contains(request),
            "the executor gets the whole request"
        );
    }

    /// No words in the last turn (a delegation decided before any transcript
    /// landed): the label falls back to the executor request.
    #[test]
    fn an_empty_last_turn_falls_back_to_the_request() {
        assert_eq!(
            delegation_title_transcript("  ", &[], "book a table"),
            "book a table"
        );
        assert_eq!(
            delegation_title_transcript("joined", &[row(" ")], "book a table"),
            "book a table"
        );
    }

    #[test]
    fn titles_truncate_by_characters_not_bytes() {
        let long = "é".repeat(300);
        let title = narration_title(&long);
        assert_eq!(title.chars().count(), NARRATION_TITLE_CHARS);
        assert!(title.ends_with("..."));
        assert_eq!(narration_title("  short  "), "short");
    }

    #[test]
    fn fork_instructions_name_the_item_and_the_dependency_tools() {
        let item = VoiceWorkItem {
            id: WorkItemId::new("wi-1").expect("id"),
            title: "compare vendors".to_string(),
        };
        let text = fork_work_instructions(&item);
        assert!(text.contains("WorkGraph item wi-1"));
        assert!(text.contains("workgraph_close"));
        assert!(text.contains("workgraph_link"));
        assert!(text.contains("workgraph_release"));
        assert!(text.contains("label \"voice\""));
    }

    #[test]
    fn waited_results_are_prepended_only_when_present() {
        assert_eq!(task_with_waited_results("do it", &[]), "do it");
        let text =
            task_with_waited_results("do it", &[("first".to_string(), "answer one".to_string())]);
        assert!(text.starts_with(
            "Results of the voice requests this one waited for:\n- \"first\": answer one\n"
        ));
        assert!(text.ends_with("do it"));
    }
}
