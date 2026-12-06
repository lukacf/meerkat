//! Product guidance of a session, and the session-document authority seam
//! that decides it.
//!
//! Product guidance is a text of the product's own: a compiled-in skill
//! that tells an agent how to use a family of tools. It is matched to a
//! session by the session's own build (the build's composed tools include
//! the tools the text is for), and no host, operator or caller passes it:
//!
//! - a session a build creates reads it in its first prompt (the build
//!   preloads the skill); when that prompt is pinned to a member's portable
//!   spec, the session's first fresh run start gives it instead, on every
//!   road: that run is the session's birth;
//! - a session that existed before is given it once, as one typed
//!   skill-context block at the head of the input of its next fresh run
//!   start, never inside a run and never on a resumed run;
//! - a compaction that folds that block away returns the guidance to
//!   deferred, so it is given once more;
//! - where the run-start road is closed (a governed runtime, which admits no
//!   content nobody authorized into a turn of a session that already
//!   exists; a build without a skill engine) a text that is due to a
//!   session which existed before is unavailable, with its reason, whether
//!   a build or a run start meets it.
//!
//! `SessionDocumentMachine` decides every one of these facts in its guidance
//! region. Before every decision this module recovers a fresh authority with
//! the session's stored guidance state, applies one input that states a
//! fact, and stores what the authority then holds under
//! [`SESSION_GUIDANCE_STATE_KEY`]. The text, its resolution and its
//! rendering stay with the caller.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{InstructionRunStart, SESSION_GUIDANCE_STATE_KEY, Session};
use crate::generated::session_document as document;
use crate::skills::{SkillKey, SkillName};
use crate::types::InstructionContentDigest;

/// The guidance region's per-session registry key: every decision seeds one
/// fresh authority for its one session.
const SESSION_DOCUMENT_GUIDANCE_KEY: &str = "product_guidance";

/// One product guidance: a builtin skill, with the version of its text and
/// the digest of that text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProductGuidance {
    /// The name of the builtin skill whose body is the guidance.
    pub skill: SkillName,
    /// The version of the text, from 1.
    pub version: u32,
    /// The digest of the text of that version.
    pub content_sha256: InstructionContentDigest,
    // The prompt renderer can wrap and escape the versioned source. This
    // is a build input, not a second durable version for the session.
    rendered_sha256: Option<InstructionContentDigest>,
}

impl ProductGuidance {
    /// The guidance of the builtin skill `skill` at `version`, whose text
    /// has the digest `content_sha256`.
    pub const fn new(
        skill: SkillName,
        version: u32,
        content_sha256: InstructionContentDigest,
    ) -> Self {
        Self {
            skill,
            version,
            content_sha256,
            rendered_sha256: None,
        }
    }

    /// Bind a product's full prompt rendering when the renderer wraps or
    /// escapes its versioned source. Without a wrapper, the source digest
    /// itself identifies the complete rendering.
    #[must_use]
    pub fn with_rendered_digest(mut self, digest: InstructionContentDigest) -> Self {
        self.rendered_sha256 = Some(digest);
        self
    }

    /// Expected digest of the complete bytes the model reads.
    pub(crate) fn rendering_digest(&self) -> &InstructionContentDigest {
        self.rendered_sha256
            .as_ref()
            .unwrap_or(&self.content_sha256)
    }

    /// Whether the actual block has the product's builtin key and all the
    /// bytes whose delivery it would acknowledge.
    #[must_use]
    pub fn matches_rendering(&self, key: &SkillKey, text: &str) -> bool {
        key == &self.skill_key()
            && &InstructionContentDigest::for_body(text) == self.rendering_digest()
    }

    /// The key of the builtin skill that holds the text.
    #[must_use]
    pub fn skill_key(&self) -> SkillKey {
        SkillKey::builtin(self.skill.clone())
    }

    /// The name a session's guidance state holds this guidance under: the
    /// skill's name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.skill.as_str()
    }
}

/// What a build says of the road by which a session that existed before
/// the build is given guidance at a fresh run start. The road is a fact of
/// the build, so the agent the build makes carries it to every run start.
/// It does not decide the first run of a session the build creates: that
/// run is the session's birth and gives the guidance on every road that
/// has a skill engine. The Rust `Default` is the closed road without a
/// skill engine: no default ever opens a road.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum GuidanceBuildRoad {
    /// The road is open: the next fresh run start gives the guidance.
    Open,
    /// The session's runtime is governed: content nobody authorized is not
    /// added to a turn, so the guidance is not given to a session that
    /// already exists.
    GovernedHost,
    /// The build has no skill engine (skills are off, or the surface has
    /// none), so the text cannot be resolved.
    #[default]
    SkillsUnavailable,
}

impl From<GuidanceBuildRoad> for document::GuidanceBuildRoad {
    fn from(road: GuidanceBuildRoad) -> Self {
        match road {
            GuidanceBuildRoad::Open => Self::Open,
            GuidanceBuildRoad::GovernedHost => Self::GovernedHost,
            GuidanceBuildRoad::SkillsUnavailable => Self::SkillsUnavailable,
        }
    }
}

/// How a session was given a guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GuidanceRoad {
    /// In the session's first prompt.
    Birth,
    /// As one skill-context block at the head of the input of a fresh run.
    RunStart,
}

/// Why a guidance that is due has not been given yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GuidanceDeferReason {
    /// The session existed before the text was due; its next fresh run
    /// start gives it, where the road is open.
    AwaitingRunStart,
    /// A compaction folded away the block that carried it; the session's
    /// next fresh run start gives it again, where the road is open.
    Folded,
    /// The session was created without the text in its first prompt (a
    /// first prompt built from a member's portable spec alone, or a fork
    /// whose rows dropped what gave the text): its first fresh run start,
    /// which is its birth, gives it on an open and on a governed road.
    AwaitingFirstRun,
}

/// Why a guidance that is due cannot be given to this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GuidanceUnavailableReason {
    /// The session's runtime is governed and the session existed before
    /// the text was due.
    GovernedHost,
    /// The session's build has no skill engine.
    SkillsUnavailable,
    /// The skill engine could not resolve the text at the run start.
    Unresolved,
}

/// Where a session stands with one guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "status", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionGuidanceStatus {
    /// The session was given the text at the recorded version.
    Given {
        /// How it was given.
        road: GuidanceRoad,
    },
    /// The text at the recorded version is due and will be given.
    Deferred {
        /// Why it has not been given yet.
        reason: GuidanceDeferReason,
    },
    /// The text at the recorded version is due and cannot be given.
    Unavailable {
        /// Why not.
        reason: GuidanceUnavailableReason,
    },
    /// The guidance did not match the session's latest build, and the
    /// session was never given it.
    NotApplicable,
}

impl SessionGuidanceStatus {
    /// Whether the session was given the text.
    #[must_use]
    pub const fn is_given(self) -> bool {
        matches!(self, Self::Given { .. })
    }

    /// Whether the text is due at the session's next fresh run start.
    #[must_use]
    pub const fn is_deferred(self) -> bool {
        matches!(self, Self::Deferred { .. })
    }

    const fn machine_status(self) -> document::GuidanceStatus {
        match self {
            Self::Given {
                road: GuidanceRoad::Birth,
            } => document::GuidanceStatus::GivenAtBirth,
            Self::Given {
                road: GuidanceRoad::RunStart,
            } => document::GuidanceStatus::GivenAtRunStart,
            Self::Deferred {
                reason: GuidanceDeferReason::AwaitingRunStart,
            } => document::GuidanceStatus::DeferredAwaitingRunStart,
            Self::Deferred {
                reason: GuidanceDeferReason::Folded,
            } => document::GuidanceStatus::DeferredFolded,
            Self::Deferred {
                reason: GuidanceDeferReason::AwaitingFirstRun,
            } => document::GuidanceStatus::DeferredAwaitingFirstRun,
            Self::Unavailable {
                reason: GuidanceUnavailableReason::GovernedHost,
            } => document::GuidanceStatus::UnavailableGovernedHost,
            Self::Unavailable {
                reason: GuidanceUnavailableReason::SkillsUnavailable,
            } => document::GuidanceStatus::UnavailableSkillsUnavailable,
            Self::Unavailable {
                reason: GuidanceUnavailableReason::Unresolved,
            } => document::GuidanceStatus::UnavailableUnresolved,
            Self::NotApplicable => document::GuidanceStatus::NotApplicable,
        }
    }

    const fn from_machine(status: document::GuidanceStatus) -> Self {
        match status {
            document::GuidanceStatus::GivenAtBirth => Self::Given {
                road: GuidanceRoad::Birth,
            },
            document::GuidanceStatus::GivenAtRunStart => Self::Given {
                road: GuidanceRoad::RunStart,
            },
            document::GuidanceStatus::DeferredAwaitingRunStart => Self::Deferred {
                reason: GuidanceDeferReason::AwaitingRunStart,
            },
            document::GuidanceStatus::DeferredFolded => Self::Deferred {
                reason: GuidanceDeferReason::Folded,
            },
            document::GuidanceStatus::DeferredAwaitingFirstRun => Self::Deferred {
                reason: GuidanceDeferReason::AwaitingFirstRun,
            },
            document::GuidanceStatus::UnavailableGovernedHost => Self::Unavailable {
                reason: GuidanceUnavailableReason::GovernedHost,
            },
            document::GuidanceStatus::UnavailableSkillsUnavailable => Self::Unavailable {
                reason: GuidanceUnavailableReason::SkillsUnavailable,
            },
            document::GuidanceStatus::UnavailableUnresolved => Self::Unavailable {
                reason: GuidanceUnavailableReason::Unresolved,
            },
            document::GuidanceStatus::NotApplicable => Self::NotApplicable,
        }
    }
}

/// One guidance of a session: the version and digest its status speaks of,
/// and the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub struct SessionGuidance {
    /// The guidance: the name of its builtin skill.
    pub guidance: String,
    /// The version of the text the status speaks of: the version given, or
    /// the version that is due.
    pub version: u64,
    /// The digest of that text.
    pub content_sha256: String,
    // The document's witness for a run-start delivery. A record from a build
    // that did not record the witness cannot establish that a fork kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rendered_sha256: Option<InstructionContentDigest>,
    /// Where the session stands with it.
    #[serde(flatten)]
    pub status: SessionGuidanceStatus,
}

/// A session's guidance state, as the session-document authority holds it:
/// one record per guidance a build of the session observed, sorted by name.
/// Stored under [`SESSION_GUIDANCE_STATE_KEY`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct SessionGuidanceState {
    #[serde(default)]
    guidance: Vec<SessionGuidance>,
}

impl SessionGuidanceState {
    /// The records, sorted by guidance name.
    #[must_use]
    pub fn guidance(&self) -> &[SessionGuidance] {
        &self.guidance
    }

    /// The record of the guidance named `name`, if a build observed it.
    #[must_use]
    pub fn of(&self, name: &str) -> Option<&SessionGuidance> {
        self.guidance.iter().find(|record| record.guidance == name)
    }
}

/// Why a session's guidance state cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GuidanceStateError {
    /// The stored guidance state does not parse, or the session-document
    /// authority refuses it.
    #[error("the session's recorded guidance state is malformed: {0}")]
    MalformedState(String),
}

/// What a fresh run start did about one guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GuidanceRunStartOutcome {
    /// The guidance was given at this run start.
    Given,
    /// The text could not be resolved: the guidance is unavailable.
    Unresolved,
    /// Nothing was due at this run start.
    NotNeeded,
}

/// A `SessionDocumentMachine` authority recovered with one session's
/// guidance state.
struct GuidanceDocument {
    authority: document::SessionDocumentMachineAuthority,
    key: document::SessionDocumentKey,
}

fn refused(error: document::SessionDocumentError) -> GuidanceStateError {
    GuidanceStateError::MalformedState(format!(
        "the session-document authority refused the guidance step: {error}"
    ))
}

impl GuidanceDocument {
    fn seed(state: Option<&SessionGuidanceState>) -> Result<Self, GuidanceStateError> {
        let mut authority = document::SessionDocumentMachineAuthority::new();
        let key = document::SessionDocumentKey::new(SESSION_DOCUMENT_GUIDANCE_KEY);
        let mut version = BTreeMap::new();
        let mut digest = BTreeMap::new();
        let mut status = BTreeMap::new();
        let mut rendering = BTreeMap::new();
        let records = state
            .map(SessionGuidanceState::guidance)
            .unwrap_or_default();
        for record in records {
            version.insert(record.guidance.clone(), record.version);
            digest.insert(record.guidance.clone(), record.content_sha256.clone());
            rendering.insert(
                record.guidance.clone(),
                record.rendered_sha256.as_ref().map(ToString::to_string),
            );
            status.insert(record.guidance.clone(), record.status.machine_status());
        }
        // The shell states how many records it recovers; the authority
        // refuses maps that hold another number.
        let records = u64::try_from(records.len()).unwrap_or(u64::MAX);
        authority
            .recover_session_guidance(key.clone(), records, version, digest, rendering, status)
            .map_err(refused)?;
        Ok(Self { authority, key })
    }

    /// The guidance state the authority holds now, ready to store.
    fn state(&self) -> Result<SessionGuidanceState, GuidanceStateError> {
        let version = self
            .authority
            .session_guidance_version_for(&self.key)
            .unwrap_or_default();
        let digest = self
            .authority
            .session_guidance_digest_for(&self.key)
            .unwrap_or_default();
        let mut rendering = self
            .authority
            .session_guidance_rendering_for(&self.key)
            .unwrap_or_default();
        let status = self
            .authority
            .session_guidance_status_for(&self.key)
            .unwrap_or_default();
        let mut guidance = Vec::with_capacity(status.len());
        for (name, status) in status {
            let (Some(version), Some(digest)) = (version.get(&name), digest.get(&name)) else {
                return Err(GuidanceStateError::MalformedState(format!(
                    "the session-document authority holds a status of guidance {name} without \
                     its version and digest"
                )));
            };
            let rendered_sha256 = rendering
                .remove(&name)
                .ok_or_else(|| {
                    GuidanceStateError::MalformedState("missing guidance rendering slot".to_owned())
                })?
                .map(InstructionContentDigest::new)
                .transpose()
                .map_err(|error| GuidanceStateError::MalformedState(error.to_string()))?;
            guidance.push(SessionGuidance {
                guidance: name,
                version: *version,
                content_sha256: digest.clone(),
                rendered_sha256,
                status: SessionGuidanceStatus::from_machine(status),
            });
        }
        Ok(SessionGuidanceState { guidance })
    }
}

impl Session {
    /// The session's guidance state: `None` when no build of the session
    /// observed a guidance.
    pub fn guidance_state(&self) -> Result<Option<SessionGuidanceState>, GuidanceStateError> {
        let Some(value) = self.metadata.get(SESSION_GUIDANCE_STATE_KEY) else {
            return Ok(None);
        };
        serde_json::from_value::<SessionGuidanceState>(value.clone())
            .map(Some)
            .map_err(|error| GuidanceStateError::MalformedState(error.to_string()))
    }

    fn store_guidance_state(
        &mut self,
        state: &SessionGuidanceState,
    ) -> Result<(), GuidanceStateError> {
        let value = serde_json::to_value(state)
            .map_err(|error| GuidanceStateError::MalformedState(error.to_string()))?;
        self.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, value);
        Ok(())
    }

    /// Whether the guidance named `name` is due at the session's next fresh
    /// run start.
    pub fn guidance_is_deferred(&self, name: &str) -> Result<bool, GuidanceStateError> {
        Ok(self
            .guidance_state()?
            .as_ref()
            .and_then(|state| state.of(name))
            .is_some_and(|record| record.status.is_deferred()))
    }

    /// Tell the session-document authority what a build of this session
    /// observed of `guidance`:
    ///
    /// - `applicable`: the build's composed tools include the tools the
    ///   guidance is for;
    /// - `creates`: the build creates the session (it did not exist
    ///   before);
    /// - `born_with`: the build creates the session and its first prompt
    ///   holds the text;
    /// - `road`: what the build says of the run-start road.
    ///
    /// The authority decides where the session then stands: given at birth;
    /// owed at its first fresh run start when the build creates it without
    /// the text in its first prompt; kept as given when it holds the text
    /// at this digest; deferred to its next fresh run start; unavailable
    /// with the road's reason; or not applicable. Answers the status the
    /// session then has, `None` when it has no record of the guidance. The
    /// authority is asked every time; a session with no record that
    /// observes nothing applicable ends as it began and stores nothing.
    pub fn observe_guidance_at_build(
        &mut self,
        guidance: &ProductGuidance,
        applicable: bool,
        creates: bool,
        born_with: bool,
        road: GuidanceBuildRoad,
    ) -> Result<Option<SessionGuidanceStatus>, GuidanceStateError> {
        let stored = self.guidance_state()?;
        let mut seeded = GuidanceDocument::seed(stored.as_ref())?;
        seeded
            .authority
            .observe_guidance_at_build(
                seeded.key.clone(),
                guidance.name().to_owned(),
                u64::from(guidance.version),
                guidance.content_sha256.as_str().to_owned(),
                applicable,
                born_with,
                road.into(),
                creates,
            )
            .map_err(refused)?;
        let state = seeded.state()?;
        let status = state.of(guidance.name()).map(|record| record.status);
        self.store_guidance_state_if_changed(stored.as_ref(), &state)?;
        Ok(status)
    }

    /// Store `state` when it differs from what the session holds; a session
    /// that held no state and still has no record stores none.
    fn store_guidance_state_if_changed(
        &mut self,
        stored: Option<&SessionGuidanceState>,
        state: &SessionGuidanceState,
    ) -> Result<(), GuidanceStateError> {
        let unchanged = match stored {
            Some(stored) => stored == state,
            None => state.guidance().is_empty(),
        };
        if unchanged {
            return Ok(());
        }
        self.store_guidance_state(state)
    }

    /// A run is about to start, before anything is resolved for its input:
    /// ask the session-document authority what the road of the build whose
    /// agent starts the run closes. At a fresh run start on a road that is
    /// not open it closes a text that is due to a session which existed
    /// before, exactly as a build of that session on that road records it;
    /// the first run of a session created under the guidance is never
    /// closed. Answers whether the state changed.
    pub fn close_guidance_at_run_start(
        &mut self,
        name: &str,
        run_start: InstructionRunStart,
        road: GuidanceBuildRoad,
    ) -> Result<bool, GuidanceStateError> {
        let stored = self.guidance_state()?;
        let mut seeded = GuidanceDocument::seed(stored.as_ref())?;
        seeded
            .authority
            .close_guidance_at_run_start(
                seeded.key.clone(),
                name.to_owned(),
                run_start.into(),
                road.into(),
            )
            .map_err(refused)?;
        let state = seeded.state()?;
        let changed = stored.as_ref().is_some_and(|stored| stored != &state);
        self.store_guidance_state_if_changed(stored.as_ref(), &state)?;
        Ok(changed)
    }

    /// A run start: tell the session-document authority that the guidance
    /// named `name` is in the input of the run that starts. `rendering` is
    /// the digest of its verified complete block, or `None` if the text
    /// could not be resolved. Supply it with the road of the build
    /// whose agent starts the run. The authority gives it only at a fresh
    /// run start and only while it is due on that road (the first run of a
    /// session created under the guidance on every road, any other text on
    /// an open road); any other call changes nothing.
    pub fn give_guidance_at_run_start(
        &mut self,
        name: &str,
        run_start: InstructionRunStart,
        rendering: Option<&InstructionContentDigest>,
        road: GuidanceBuildRoad,
    ) -> Result<GuidanceRunStartOutcome, GuidanceStateError> {
        let stored = self.guidance_state()?;
        let mut seeded = GuidanceDocument::seed(stored.as_ref())?;
        let effects = seeded
            .authority
            .give_guidance_at_run_start(
                seeded.key.clone(),
                name.to_owned(),
                run_start.into(),
                rendering.map(ToString::to_string),
                road.into(),
            )
            .map_err(refused)?;
        let outcome = effects
            .iter()
            .find_map(|effect| match effect {
                document::SessionDocumentEffect::GuidanceGiven => {
                    Some(GuidanceRunStartOutcome::Given)
                }
                document::SessionDocumentEffect::GuidanceUnavailable => {
                    Some(GuidanceRunStartOutcome::Unresolved)
                }
                document::SessionDocumentEffect::GuidanceNotNeeded => {
                    Some(GuidanceRunStartOutcome::NotNeeded)
                }
                _ => None,
            })
            .ok_or_else(|| {
                GuidanceStateError::MalformedState(
                    "the session-document authority answered a guidance run start with no \
                     verdict"
                        .to_string(),
                )
            })?;
        let state = seeded.state()?;
        self.store_guidance_state_if_changed(stored.as_ref(), &state)?;
        Ok(outcome)
    }

    /// A compaction folded away the block that carried the guidance named
    /// `name`: a guidance given at a run start is deferred again. Answers
    /// whether the state changed.
    pub fn fold_guidance(&mut self, name: &str) -> Result<bool, GuidanceStateError> {
        let stored = self.guidance_state()?;
        let mut seeded = GuidanceDocument::seed(stored.as_ref())?;
        seeded
            .authority
            .fold_guidance(seeded.key.clone(), name.to_owned())
            .map_err(refused)?;
        let state = seeded.state()?;
        let changed = stored.as_ref().is_some_and(|stored| stored != &state);
        self.store_guidance_state_if_changed(stored.as_ref(), &state)?;
        Ok(changed)
    }

    /// The names of the guidance this session was given at a run start,
    /// whose block the transcript no longer holds: what a compaction folded
    /// away. A guidance given at birth is in the first prompt and is never
    /// folded.
    pub fn guidance_folded_out_of_the_transcript(&self) -> Result<Vec<String>, GuidanceStateError> {
        let Some(state) = self.guidance_state()? else {
            return Ok(Vec::new());
        };
        Ok(state
            .guidance()
            .iter()
            .filter(|record| {
                record.status
                    == SessionGuidanceStatus::Given {
                        road: GuidanceRoad::RunStart,
                    }
                    && !self.rows_hold_what_gave(record)
            })
            .map(|record| record.guidance.clone())
            .collect())
    }

    /// Whether this session's rows hold what gave it `record`'s text: its
    /// leading System row for a text given at birth, a typed skill-context
    /// block with both the builtin key and the complete verified bytes for
    /// a text given at a run start. A guidance the session was not given
    /// has nothing to hold.
    fn rows_hold_what_gave(&self, record: &SessionGuidance) -> bool {
        match record.status {
            SessionGuidanceStatus::Given {
                road: GuidanceRoad::Birth,
            } => matches!(
                self.messages().first(),
                Some(crate::types::Message::System(_))
            ),
            SessionGuidanceStatus::Given {
                road: GuidanceRoad::RunStart,
            } => {
                let (Ok(skill), Some(rendering)) = (
                    SkillName::parse(&record.guidance),
                    record.rendered_sha256.as_ref(),
                ) else {
                    return false;
                };
                let key = SkillKey::builtin(skill);
                self.messages().iter().any(|message| match message {
                    crate::types::Message::User(user) if user.transcript_role.is_conversational() => {
                        user.content.iter().any(|block| matches!(
                            block,
                            crate::types::ContentBlock::SkillContext { skill_key, text }
                                if *skill_key == key && InstructionContentDigest::for_body(text) == *rendering
                        ))
                    }
                    _ => false,
                })
            }
            SessionGuidanceStatus::Deferred { .. }
            | SessionGuidanceStatus::Unavailable { .. }
            | SessionGuidanceStatus::NotApplicable => true,
        }
    }

    /// A fork carries its source's guidance state with the rows it copied:
    /// this session is the fork, built with its rows, and `source` is the
    /// session it was forked from. The session-document authority decides
    /// each record from one typed fact, whether the fork's rows hold what
    /// gave the text: a text the rows hold
    /// stays given and is not given a second time; a text whose rows the
    /// fork's selection dropped is owed once, at the fork's next fresh run
    /// start. A source without a guidance state leaves the fork without
    /// one, in O(1). A source state that does not parse is copied as it is,
    /// so the fork refuses it as the source does and never reads it as
    /// empty.
    pub(super) fn carry_guidance_state_of_copied_rows(&mut self, source: &Session) {
        let Some(stored) = source.metadata.get(SESSION_GUIDANCE_STATE_KEY) else {
            return;
        };
        let Ok(Some(state)) = source.guidance_state() else {
            self.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, stored.clone());
            return;
        };
        let carried = (|| -> Result<SessionGuidanceState, GuidanceStateError> {
            let mut seeded = GuidanceDocument::seed(Some(&state))?;
            for record in state.guidance() {
                seeded
                    .authority
                    .carry_guidance_at_fork(
                        seeded.key.clone(),
                        record.guidance.clone(),
                        self.rows_hold_what_gave(record),
                    )
                    .map_err(refused)?;
            }
            seeded.state()
        })();
        match carried {
            Ok(carried) => {
                // Storing a state this module built cannot fail to
                // serialize; a failure leaves the source's own value.
                if self.store_guidance_state(&carried).is_err() {
                    self.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, stored.clone());
                }
            }
            Err(_) => self.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, stored.clone()),
        }
    }

    /// A host replaced a system prompt of this session
    /// ([`Session::update_system_prompt`]). `birth_prompt` is the one typed
    /// fact the session-document authority decides from: whether the
    /// replaced prompt is the one the session was born with, which holds a
    /// text given at birth. It returns such a text to deferred, so the
    /// session's next fresh run start gives it once; a replacement of
    /// another prompt, and a text given at a run start (a block of the
    /// transcript, which no prompt replacement touches), change nothing. A
    /// session without a guidance state has none afterwards. A state that
    /// does not parse is left as it is, as a fork copies it: the prompt
    /// update goes through, and the state is refused where it is read.
    pub(super) fn replace_guidance_prompt(&mut self, birth_prompt: bool) {
        let Ok(Some(stored)) = self.guidance_state() else {
            return;
        };
        let replaced = (|| -> Result<SessionGuidanceState, GuidanceStateError> {
            let mut seeded = GuidanceDocument::seed(Some(&stored))?;
            for record in stored.guidance() {
                seeded
                    .authority
                    .replace_guidance_prompt(
                        seeded.key.clone(),
                        record.guidance.clone(),
                        birth_prompt,
                    )
                    .map_err(refused)?;
            }
            seeded.state()
        })();
        if let Ok(state) = replaced
            && state != stored
        {
            // Storing a state this module built cannot fail to serialize; a
            // failure leaves the stored value as it was.
            let _unchanged_on_failure = self.store_guidance_state(&state);
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::types::{ContentBlock, Message, UserMessage};

    const NAME: &str = "work-orders";
    const DIGEST_ONE: &str =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    const DIGEST_TWO: &str =
        "sha256:2222222222222222222222222222222222222222222222222222222222222222";

    fn guidance(version: u32, digest: &str) -> ProductGuidance {
        ProductGuidance::new(
            SkillName::parse(NAME).unwrap(),
            version,
            InstructionContentDigest::new(digest).unwrap(),
        )
    }

    fn v1() -> ProductGuidance {
        guidance(1, DIGEST_ONE)
    }

    fn status(session: &Session) -> Option<SessionGuidanceStatus> {
        session
            .guidance_state()
            .unwrap()
            .and_then(|state| state.of(NAME).map(|record| record.status))
    }

    const GIVEN_AT_BIRTH: SessionGuidanceStatus = SessionGuidanceStatus::Given {
        road: GuidanceRoad::Birth,
    };
    const GIVEN_AT_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Given {
        road: GuidanceRoad::RunStart,
    };
    const AWAITING_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Deferred {
        reason: GuidanceDeferReason::AwaitingRunStart,
    };
    const AWAITING_FIRST_RUN: SessionGuidanceStatus = SessionGuidanceStatus::Deferred {
        reason: GuidanceDeferReason::AwaitingFirstRun,
    };

    fn unavailable(reason: GuidanceUnavailableReason) -> SessionGuidanceStatus {
        SessionGuidanceStatus::Unavailable { reason }
    }

    /// A session a build continued on the open road, which owes it the text.
    fn owed() -> Session {
        let mut session = Session::new();
        let observed = session
            .observe_guidance_at_build(&v1(), true, false, false, GuidanceBuildRoad::Open)
            .unwrap();
        assert_eq!(observed, Some(AWAITING_RUN_START));
        session
    }

    /// The run's input, with or without the block that carries the text.
    fn push_run_input(session: &mut Session, with_block: bool) {
        let mut content = Vec::new();
        if with_block {
            content.push(ContentBlock::SkillContext {
                skill_key: v1().skill_key(),
                text: "the text".to_string(),
            });
        }
        content.push(ContentBlock::Text {
            text: "a request".to_string(),
        });
        session.push(Message::User(UserMessage::with_blocks(content)));
    }

    #[test]
    fn a_session_born_with_the_text_reads_given_at_birth_with_its_version_and_digest() {
        let mut session = Session::new();
        assert_eq!(session.guidance_state().unwrap(), None);
        let observed = session
            .observe_guidance_at_build(&v1(), true, true, true, GuidanceBuildRoad::Open)
            .unwrap();
        assert_eq!(observed, Some(GIVEN_AT_BIRTH));
        let state = session.guidance_state().unwrap().expect("a record");
        let record = state.of(NAME).expect("the record of the guidance");
        assert_eq!(record.version, 1);
        assert_eq!(record.content_sha256, DIGEST_ONE);
        assert_eq!(record.status, GIVEN_AT_BIRTH);
        assert!(!session.guidance_is_deferred(NAME).unwrap());
    }

    #[test]
    fn the_stored_state_is_one_flat_record_per_guidance_and_reads_back() {
        let session = owed();
        let stored = session
            .metadata()
            .get(SESSION_GUIDANCE_STATE_KEY)
            .expect("the state is stored under its key");
        assert_eq!(
            stored,
            &serde_json::json!({
                "guidance": [{
                    "guidance": NAME,
                    "version": 1,
                    "content_sha256": DIGEST_ONE,
                    "status": "deferred",
                    "reason": "awaiting_run_start",
                }]
            })
        );
        let read: SessionGuidanceState = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(Some(read), session.guidance_state().unwrap());
    }

    #[test]
    fn a_continued_session_is_owed_the_text_until_a_fresh_run_start_gives_it_once() {
        let mut session = owed();
        assert!(session.guidance_is_deferred(NAME).unwrap());
        for not_fresh in [InstructionRunStart::ResumeRun, InstructionRunStart::NoRun] {
            assert_eq!(
                session
                    .give_guidance_at_run_start(
                        NAME,
                        not_fresh,
                        Some(&InstructionContentDigest::for_body("the text")),
                        GuidanceBuildRoad::Open
                    )
                    .unwrap(),
                GuidanceRunStartOutcome::NotNeeded,
                "a run start that is not fresh gives nothing"
            );
            assert_eq!(status(&session), Some(AWAITING_RUN_START));
        }
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    GuidanceBuildRoad::Open
                )
                .unwrap(),
            GuidanceRunStartOutcome::Given
        );
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    GuidanceBuildRoad::Open
                )
                .unwrap(),
            GuidanceRunStartOutcome::NotNeeded,
            "the next fresh run start gives nothing"
        );
        // A later build of the same text keeps it given, on every road.
        for road in [
            GuidanceBuildRoad::Open,
            GuidanceBuildRoad::GovernedHost,
            GuidanceBuildRoad::SkillsUnavailable,
        ] {
            assert_eq!(
                session
                    .observe_guidance_at_build(&v1(), true, false, false, road)
                    .unwrap(),
                Some(GIVEN_AT_RUN_START)
            );
        }
    }

    #[test]
    fn a_text_that_does_not_resolve_is_unavailable_until_a_build_observes_it_again() {
        let mut session = owed();
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    None,
                    GuidanceBuildRoad::Open
                )
                .unwrap(),
            GuidanceRunStartOutcome::Unresolved
        );
        assert_eq!(
            status(&session),
            Some(unavailable(GuidanceUnavailableReason::Unresolved))
        );
        assert!(!session.guidance_is_deferred(NAME).unwrap());
        assert_eq!(
            session
                .observe_guidance_at_build(&v1(), true, false, false, GuidanceBuildRoad::Open)
                .unwrap(),
            Some(AWAITING_RUN_START),
            "the next build owes it again"
        );
    }

    #[test]
    fn a_continued_session_reads_why_the_road_is_closed() {
        for (road, reason) in [
            (
                GuidanceBuildRoad::GovernedHost,
                GuidanceUnavailableReason::GovernedHost,
            ),
            (
                GuidanceBuildRoad::SkillsUnavailable,
                GuidanceUnavailableReason::SkillsUnavailable,
            ),
        ] {
            let mut session = Session::new();
            assert_eq!(
                session
                    .observe_guidance_at_build(&v1(), true, false, false, road)
                    .unwrap(),
                Some(unavailable(reason))
            );
            assert!(!session.guidance_is_deferred(NAME).unwrap());
            assert_eq!(
                session
                    .give_guidance_at_run_start(
                        NAME,
                        InstructionRunStart::FreshRun,
                        Some(&InstructionContentDigest::for_body("the text")),
                        GuidanceBuildRoad::Open
                    )
                    .unwrap(),
                GuidanceRunStartOutcome::NotNeeded,
                "a closed road gives nothing at a run start"
            );
            assert_eq!(status(&session), Some(unavailable(reason)));
        }
    }

    #[test]
    fn a_new_version_of_the_text_is_due_again() {
        let mut session = Session::new();
        session
            .observe_guidance_at_build(&v1(), true, true, true, GuidanceBuildRoad::Open)
            .unwrap();
        let observed = session
            .observe_guidance_at_build(
                &guidance(2, DIGEST_TWO),
                true,
                false,
                false,
                GuidanceBuildRoad::Open,
            )
            .unwrap();
        assert_eq!(observed, Some(AWAITING_RUN_START));
        let state = session.guidance_state().unwrap().unwrap();
        let record = state.of(NAME).unwrap();
        assert_eq!(
            (record.version, record.content_sha256.as_str()),
            (2, DIGEST_TWO)
        );
    }

    #[test]
    fn a_build_without_the_tools_stores_nothing_and_takes_nothing_back() {
        let mut session = Session::new();
        assert_eq!(
            session
                .observe_guidance_at_build(&v1(), false, false, false, GuidanceBuildRoad::Open)
                .unwrap(),
            None
        );
        assert!(session.metadata().get(SESSION_GUIDANCE_STATE_KEY).is_none());

        let mut owed = owed();
        assert_eq!(
            owed.observe_guidance_at_build(&v1(), false, false, false, GuidanceBuildRoad::Open)
                .unwrap(),
            Some(SessionGuidanceStatus::NotApplicable),
            "a text that was owed and never given is no longer due"
        );

        let mut given = Session::new();
        given
            .observe_guidance_at_build(&v1(), true, true, true, GuidanceBuildRoad::Open)
            .unwrap();
        assert_eq!(
            given
                .observe_guidance_at_build(&v1(), false, false, false, GuidanceBuildRoad::Open)
                .unwrap(),
            Some(GIVEN_AT_BIRTH),
            "a text that was given stays given"
        );
    }

    #[test]
    fn a_transcript_that_lost_the_block_folds_the_text_back_to_deferred() {
        let mut session = owed();
        push_run_input(&mut session, true);
        session
            .give_guidance_at_run_start(
                NAME,
                InstructionRunStart::FreshRun,
                Some(&InstructionContentDigest::for_body("the text")),
                GuidanceBuildRoad::Open,
            )
            .unwrap();
        assert!(
            session
                .guidance_folded_out_of_the_transcript()
                .unwrap()
                .is_empty(),
            "the transcript holds the block"
        );
        assert!(!session.fold_guidance("another-guidance").unwrap());

        // The same record on a transcript without the block: what a
        // compaction leaves.
        let mut folded = Session::new();
        folded.set_metadata_unchecked(
            SESSION_GUIDANCE_STATE_KEY,
            session
                .metadata()
                .get(SESSION_GUIDANCE_STATE_KEY)
                .unwrap()
                .clone(),
        );
        push_run_input(&mut folded, false);
        assert_eq!(
            folded.guidance_folded_out_of_the_transcript().unwrap(),
            vec![NAME.to_string()]
        );
        assert!(folded.fold_guidance(NAME).unwrap());
        assert_eq!(
            status(&folded),
            Some(SessionGuidanceStatus::Deferred {
                reason: GuidanceDeferReason::Folded,
            })
        );
        assert!(folded.guidance_is_deferred(NAME).unwrap());
        assert!(
            !folded.fold_guidance(NAME).unwrap(),
            "a fold is recorded once"
        );
        assert!(
            folded
                .guidance_folded_out_of_the_transcript()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_text_given_at_birth_is_never_folded() {
        let mut session = Session::new();
        session
            .observe_guidance_at_build(&v1(), true, true, true, GuidanceBuildRoad::Open)
            .unwrap();
        push_run_input(&mut session, false);
        assert!(
            session
                .guidance_folded_out_of_the_transcript()
                .unwrap()
                .is_empty()
        );
        assert!(!session.fold_guidance(NAME).unwrap());
        assert_eq!(status(&session), Some(GIVEN_AT_BIRTH));
    }

    #[test]
    fn a_malformed_state_is_refused_and_never_read_as_empty() {
        for malformed in [
            serde_json::json!("not a state"),
            serde_json::json!({ "guidance": [{ "guidance": NAME, "version": 1 }] }),
            serde_json::json!({
                "guidance": [{
                    "guidance": NAME,
                    "version": 1,
                    "content_sha256": DIGEST_ONE,
                    "status": "a status of a later release",
                }]
            }),
            serde_json::json!({ "guidance": [], "another": true }),
        ] {
            let mut session = Session::new();
            session.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, malformed);
            assert!(matches!(
                session.guidance_state(),
                Err(GuidanceStateError::MalformedState(_))
            ));
            assert!(session.guidance_is_deferred(NAME).is_err());
            assert!(
                session
                    .observe_guidance_at_build(&v1(), true, false, false, GuidanceBuildRoad::Open)
                    .is_err()
            );
        }
    }

    /// A session with its prompt, given the text at a run start: the prompt
    /// is row 0, an earlier exchange rows 1 and 2, the giving run's input
    /// row 3.
    fn given_at_a_run_start() -> Session {
        let mut session = Session::new();
        session.append_system_message("You are a careful assistant.");
        session.push(Message::User(UserMessage::text("an earlier request")));
        session.push(Message::User(UserMessage::text("another earlier request")));
        session
            .observe_guidance_at_build(&v1(), true, false, false, GuidanceBuildRoad::Open)
            .unwrap();
        push_run_input(&mut session, true);
        session
            .give_guidance_at_run_start(
                NAME,
                InstructionRunStart::FreshRun,
                Some(&InstructionContentDigest::for_body("the text")),
                GuidanceBuildRoad::Open,
            )
            .unwrap();
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));
        session
    }

    #[test]
    fn a_fork_whose_rows_hold_the_block_stands_as_given_and_is_owed_nothing() {
        let session = given_at_a_run_start();
        for fork in [session.fork(), session.fork_at(4)] {
            assert_eq!(status(&fork), Some(GIVEN_AT_RUN_START));
            assert!(!fork.guidance_is_deferred(NAME).unwrap());
            assert_eq!(
                fork.guidance_state().unwrap(),
                session.guidance_state().unwrap(),
                "the fork holds the source's record, version and digest included"
            );
        }
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));
    }

    #[test]
    fn a_partial_block_alone_is_not_a_retained_run_start_rendering() {
        let source = given_at_a_run_start();
        let mut folded = Session::new();
        folded.set_metadata_unchecked(
            SESSION_GUIDANCE_STATE_KEY,
            source.metadata()[SESSION_GUIDANCE_STATE_KEY].clone(),
        );
        folded.push(Message::User(UserMessage::with_blocks(vec![
            ContentBlock::SkillContext {
                skill_key: v1().skill_key(),
                text: "the tex".to_owned(),
            },
        ])));
        assert_eq!(
            folded.guidance_folded_out_of_the_transcript().unwrap(),
            [NAME]
        );
        assert!(folded.fold_guidance(NAME).unwrap());
        let state = folded.guidance_state().unwrap().unwrap();
        let record = state.of(NAME).unwrap();
        assert_eq!(record.rendered_sha256, None);
        assert_eq!(record.content_sha256, DIGEST_ONE);
    }

    #[test]
    fn a_legacy_given_record_without_a_rendering_cannot_certify_a_copied_block() {
        let mut legacy = given_at_a_run_start();
        let mut value = legacy.metadata()[SESSION_GUIDANCE_STATE_KEY].clone();
        value["guidance"][0]
            .as_object_mut()
            .unwrap()
            .remove("rendered_sha256");
        legacy.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, value);
        assert_eq!(status(&legacy), Some(GIVEN_AT_RUN_START));
        assert_eq!(
            legacy.guidance_folded_out_of_the_transcript().unwrap(),
            [NAME]
        );
        assert_eq!(status(&legacy.fork()), Some(AWAITING_FIRST_RUN));
    }

    #[test]
    fn a_fork_whose_selection_dropped_the_block_is_owed_the_text_once() {
        let session = given_at_a_run_start();
        // A prefix that ends before the giving run's input.
        let mut fork = session.fork_at(3);
        assert_eq!(status(&fork), Some(AWAITING_FIRST_RUN));
        let state = fork.guidance_state().unwrap().unwrap();
        let record = state.of(NAME).unwrap();
        assert_eq!(
            (record.version, record.content_sha256.as_str()),
            (1, DIGEST_ONE)
        );
        // The fork is a session created now: its first fresh run start gives
        // it, once, on a governed runtime too.
        assert_eq!(
            fork.give_guidance_at_run_start(
                NAME,
                InstructionRunStart::FreshRun,
                Some(&InstructionContentDigest::for_body("the text")),
                GuidanceBuildRoad::GovernedHost
            )
            .unwrap(),
            GuidanceRunStartOutcome::Given
        );
        assert_eq!(
            fork.give_guidance_at_run_start(
                NAME,
                InstructionRunStart::FreshRun,
                Some(&InstructionContentDigest::for_body("the text")),
                GuidanceBuildRoad::GovernedHost
            )
            .unwrap(),
            GuidanceRunStartOutcome::NotNeeded
        );
        assert_eq!(
            status(&session),
            Some(GIVEN_AT_RUN_START),
            "the source is untouched"
        );
    }

    #[test]
    fn a_fork_of_a_session_born_with_the_text_holds_it_while_it_holds_the_prompt() {
        let mut session = Session::new();
        session.append_system_message("You are a careful assistant.");
        session
            .observe_guidance_at_build(&v1(), true, true, true, GuidanceBuildRoad::Open)
            .unwrap();
        push_run_input(&mut session, false);
        for fork in [session.fork(), session.fork_at(1), session.fork_at(2)] {
            assert_eq!(status(&fork), Some(GIVEN_AT_BIRTH));
        }
        assert_eq!(
            status(&session.fork_at(0)),
            Some(AWAITING_FIRST_RUN),
            "a fork without the first prompt is owed the text at its first run"
        );
    }

    #[test]
    fn a_fork_of_a_session_that_was_not_given_the_text_stands_where_its_source_stood() {
        let mut owed = owed();
        push_run_input(&mut owed, false);
        assert_eq!(status(&owed.fork()), Some(AWAITING_RUN_START));
        assert_eq!(status(&owed.fork_at(0)), Some(AWAITING_RUN_START));

        let mut governed = Session::new();
        governed
            .observe_guidance_at_build(&v1(), true, false, false, GuidanceBuildRoad::GovernedHost)
            .unwrap();
        assert_eq!(
            status(&governed.fork()),
            Some(unavailable(GuidanceUnavailableReason::GovernedHost))
        );

        assert_eq!(
            Session::new().fork().guidance_state().unwrap(),
            None,
            "a source without a guidance state leaves its fork without one"
        );
    }

    #[test]
    fn a_fork_of_a_malformed_state_refuses_it_as_its_source_does() {
        let mut session = Session::new();
        session.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, serde_json::json!("torn"));
        for fork in [session.fork(), session.fork_at(0)] {
            assert!(matches!(
                fork.guidance_state(),
                Err(GuidanceStateError::MalformedState(_))
            ));
        }
    }

    /// A host's replacement of the system prompt under `key`: the first one
    /// adopts the row at `target`, a later one names the version it replaces.
    fn replace_prompt(
        session: &mut Session,
        key: &str,
        expected_version: Option<crate::types::SystemPromptVersion>,
        target: Option<usize>,
        content: &str,
    ) {
        session
            .update_system_prompt(crate::SystemPromptUpdateRequest {
                key: crate::types::SystemPromptKey::new(key).unwrap(),
                expected_version,
                target_message_index: target,
                content: content.to_string(),
                actor: Some("host".to_string()),
                expected_parent_revision: None,
            })
            .unwrap();
    }

    /// A session born with the text: its prompt is row 0, and a request
    /// follows.
    fn born_with_the_text() -> Session {
        let mut session = Session::new();
        session.append_system_message("You are a careful assistant.");
        session
            .observe_guidance_at_build(&v1(), true, true, true, GuidanceBuildRoad::Open)
            .unwrap();
        push_run_input(&mut session, false);
        assert_eq!(status(&session), Some(GIVEN_AT_BIRTH));
        session
    }

    #[test]
    fn a_replaced_birth_prompt_owes_a_text_given_at_birth_once() {
        let mut session = born_with_the_text();
        replace_prompt(
            &mut session,
            "primary",
            None,
            Some(0),
            "The host's own prompt.",
        );
        assert_eq!(
            status(&session),
            Some(AWAITING_RUN_START),
            "the prompt that held the text is replaced: the text is due again"
        );
        let state = session.guidance_state().unwrap().unwrap();
        let record = state.of(NAME).unwrap();
        assert_eq!(
            (record.version, record.content_sha256.as_str()),
            (1, DIGEST_ONE)
        );
        // The next fresh run start gives it, once.
        push_run_input(&mut session, true);
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    GuidanceBuildRoad::Open
                )
                .unwrap(),
            GuidanceRunStartOutcome::Given
        );
        // A later version of the same prompt takes nothing back: the text
        // is in a block of the transcript now.
        replace_prompt(
            &mut session,
            "primary",
            Some(crate::types::SystemPromptVersion::INITIAL),
            None,
            "The host's second prompt.",
        );
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    GuidanceBuildRoad::Open
                )
                .unwrap(),
            GuidanceRunStartOutcome::NotNeeded
        );
    }

    #[test]
    fn a_replaced_prompt_changes_nothing_for_a_text_given_at_a_run_start() {
        let mut session = given_at_a_run_start();
        let before = session.guidance_state().unwrap();
        replace_prompt(
            &mut session,
            "primary",
            None,
            Some(0),
            "The host's own prompt.",
        );
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));
        assert_eq!(session.guidance_state().unwrap(), before);
    }

    #[test]
    fn a_replacement_of_another_prompt_keeps_a_text_given_at_birth() {
        let mut session = born_with_the_text();
        // A later ordinary System row, which a host adopts under its own key.
        session.append_system_message("A note the host added later.");
        let later = session.messages().len() - 1;
        replace_prompt(
            &mut session,
            "note",
            None,
            Some(later),
            "The note, rewritten.",
        );
        assert_eq!(
            status(&session),
            Some(GIVEN_AT_BIRTH),
            "the prompt the session was born with still holds the text"
        );
    }

    #[test]
    fn a_replaced_prompt_leaves_a_session_without_a_guidance_state_without_one() {
        let mut session = Session::new();
        session.append_system_message("You are a careful assistant.");
        replace_prompt(
            &mut session,
            "primary",
            None,
            Some(0),
            "The host's own prompt.",
        );
        assert_eq!(session.guidance_state().unwrap(), None);

        // A state that does not parse is left as it is and refused where it
        // is read; the prompt update itself goes through.
        let mut torn = Session::new();
        torn.append_system_message("You are a careful assistant.");
        torn.set_metadata_unchecked(SESSION_GUIDANCE_STATE_KEY, serde_json::json!("torn"));
        replace_prompt(
            &mut torn,
            "primary",
            None,
            Some(0),
            "The host's own prompt.",
        );
        assert!(matches!(
            torn.guidance_state(),
            Err(GuidanceStateError::MalformedState(_))
        ));
    }

    const UNAVAILABLE_GOVERNED_HOST: SessionGuidanceStatus = SessionGuidanceStatus::Unavailable {
        reason: GuidanceUnavailableReason::GovernedHost,
    };

    /// A session a build creates without the text in its first prompt (a
    /// prompt pinned to a member's portable spec) is owed it at its first
    /// fresh run start on a governed runtime too: the road's question
    /// closes nothing, the run start gives it, and it is given once.
    #[test]
    fn a_created_session_is_given_the_text_at_its_first_run_on_a_governed_runtime() {
        let road = GuidanceBuildRoad::GovernedHost;
        let mut session = Session::new();
        let observed = session
            .observe_guidance_at_build(&v1(), true, true, false, road)
            .unwrap();
        assert_eq!(observed, Some(AWAITING_FIRST_RUN));
        assert!(session.guidance_is_deferred(NAME).unwrap());

        // A rebuild before the first run keeps it owed.
        let rebuilt = session
            .observe_guidance_at_build(&v1(), true, false, false, road)
            .unwrap();
        assert_eq!(rebuilt, Some(AWAITING_FIRST_RUN));

        assert!(
            !session
                .close_guidance_at_run_start(NAME, InstructionRunStart::FreshRun, road)
                .unwrap(),
            "a first run is not closed by a governed road"
        );
        push_run_input(&mut session, true);
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    road
                )
                .unwrap(),
            GuidanceRunStartOutcome::Given
        );
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    road
                )
                .unwrap(),
            GuidanceRunStartOutcome::NotNeeded
        );
    }

    /// The three ways a text comes to be due to a session that existed
    /// before: its tools gained the tools the guidance is for; a compaction
    /// folded the block away; a host replaced the first prompt that held
    /// the text.
    fn sessions_owed_a_text_they_existed_before() -> Vec<(&'static str, Session)> {
        let mut folded = given_at_a_run_start();
        assert!(folded.fold_guidance(NAME).unwrap());
        let mut replaced = born_with_the_text();
        replace_prompt(
            &mut replaced,
            "primary",
            None,
            Some(0),
            "The host's own prompt.",
        );
        vec![
            ("gained the tools", owed()),
            ("folded", folded),
            ("first prompt replaced", replaced),
        ]
    }

    /// A governed runtime gives a session that existed before nothing at a
    /// run start, however the text came to be due, and it reads the same
    /// with and without a rebuild of its agent in between: unavailable,
    /// governed host.
    #[test]
    fn a_governed_road_gives_a_session_that_existed_before_nothing_with_or_without_a_rebuild() {
        let road = GuidanceBuildRoad::GovernedHost;
        for rebuild in [false, true] {
            for (case, mut session) in sessions_owed_a_text_they_existed_before() {
                assert!(session.guidance_is_deferred(NAME).unwrap(), "{case}");
                if rebuild {
                    let observed = session
                        .observe_guidance_at_build(&v1(), true, false, false, road)
                        .unwrap();
                    assert_eq!(observed, Some(UNAVAILABLE_GOVERNED_HOST), "{case}");
                }
                // The run start: the road is asked first, then the run.
                let closed = session
                    .close_guidance_at_run_start(NAME, InstructionRunStart::FreshRun, road)
                    .unwrap();
                assert_eq!(closed, !rebuild, "{case}, rebuild {rebuild}");
                assert!(
                    !session.guidance_is_deferred(NAME).unwrap(),
                    "{case}, rebuild {rebuild}: nothing is left to resolve"
                );
                assert_eq!(
                    session
                        .give_guidance_at_run_start(
                            NAME,
                            InstructionRunStart::FreshRun,
                            Some(&InstructionContentDigest::for_body("the text")),
                            road
                        )
                        .unwrap(),
                    GuidanceRunStartOutcome::NotNeeded,
                    "{case}, rebuild {rebuild}"
                );
                assert_eq!(
                    status(&session),
                    Some(UNAVAILABLE_GOVERNED_HOST),
                    "{case}, rebuild {rebuild}"
                );
            }
        }
    }

    /// The run start itself gives a session that existed before nothing on
    /// a governed road, also when the road was not asked first; on an open
    /// road the same sessions are given the text.
    #[test]
    fn the_run_start_gives_by_the_road_of_its_build() {
        for (case, mut session) in sessions_owed_a_text_they_existed_before() {
            let before = session.guidance_state().unwrap();
            assert_eq!(
                session
                    .give_guidance_at_run_start(
                        NAME,
                        InstructionRunStart::FreshRun,
                        Some(&InstructionContentDigest::for_body("the text")),
                        GuidanceBuildRoad::GovernedHost
                    )
                    .unwrap(),
                GuidanceRunStartOutcome::NotNeeded,
                "{case}"
            );
            assert_eq!(session.guidance_state().unwrap(), before, "{case}");

            assert!(
                !session
                    .close_guidance_at_run_start(
                        NAME,
                        InstructionRunStart::FreshRun,
                        GuidanceBuildRoad::Open
                    )
                    .unwrap(),
                "{case}: an open road closes nothing"
            );
            assert_eq!(
                session
                    .give_guidance_at_run_start(
                        NAME,
                        InstructionRunStart::FreshRun,
                        Some(&InstructionContentDigest::for_body("the text")),
                        GuidanceBuildRoad::Open
                    )
                    .unwrap(),
                GuidanceRunStartOutcome::Given,
                "{case}"
            );
        }
    }

    /// A block of a skill of another source that has the guidance's name is
    /// not the product's text: a session given the text at a run start
    /// whose transcript holds only that block has lost it, and its fork is
    /// owed it.
    #[test]
    fn a_block_of_another_sources_skill_of_the_same_name_is_not_the_text() {
        let mut session = Session::new();
        session.append_system_message("You are a careful assistant.");
        session
            .observe_guidance_at_build(&v1(), true, false, false, GuidanceBuildRoad::Open)
            .unwrap();
        session.push(Message::User(UserMessage::with_blocks(vec![
            ContentBlock::SkillContext {
                skill_key: SkillKey::new(
                    crate::skills::SourceUuid::project_local(),
                    SkillName::parse(NAME).unwrap(),
                ),
                text: "a project's own skill of the same name".to_string(),
            },
            ContentBlock::Text {
                text: "a request".to_string(),
            },
        ])));
        session
            .give_guidance_at_run_start(
                NAME,
                InstructionRunStart::FreshRun,
                Some(&InstructionContentDigest::for_body("the text")),
                GuidanceBuildRoad::Open,
            )
            .unwrap();
        assert_eq!(status(&session), Some(GIVEN_AT_RUN_START));

        assert_eq!(
            session.guidance_folded_out_of_the_transcript().unwrap(),
            vec![NAME.to_string()],
            "the transcript holds no block of the builtin skill"
        );
        assert_eq!(status(&session.fork()), Some(AWAITING_FIRST_RUN));
    }

    /// The authority is asked also where nothing is recorded: a session
    /// without a guidance state that observes nothing applicable, starts a
    /// run or folds ends as it began and stores no state.
    #[test]
    fn a_session_without_a_state_asks_the_authority_and_stores_nothing() {
        let mut session = Session::new();
        assert_eq!(
            session
                .observe_guidance_at_build(&v1(), false, false, false, GuidanceBuildRoad::Open)
                .unwrap(),
            None
        );
        assert!(
            !session
                .close_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    GuidanceBuildRoad::GovernedHost
                )
                .unwrap()
        );
        assert_eq!(
            session
                .give_guidance_at_run_start(
                    NAME,
                    InstructionRunStart::FreshRun,
                    Some(&InstructionContentDigest::for_body("the text")),
                    GuidanceBuildRoad::Open
                )
                .unwrap(),
            GuidanceRunStartOutcome::NotNeeded
        );
        assert!(!session.fold_guidance(NAME).unwrap());
        assert_eq!(session.guidance_state().unwrap(), None);
        assert!(
            session.metadata().get(SESSION_GUIDANCE_STATE_KEY).is_none(),
            "no state is stored"
        );
    }
}
