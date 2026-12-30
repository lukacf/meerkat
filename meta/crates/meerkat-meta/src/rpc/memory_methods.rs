//! Parameter parsing for memory RPC methods.

use super::*;
use crate::identity_first::runtime::AgentMemoryTarget;
use crate::identity_first::{
    AgentIdentity, AgentMemoryRecallRequest, AgentMemorySelection, NewAgentMemory,
};
use crate::memory::records::ManifestTier;

const MEMORY_SUPPORTED_STORES: [&str; 5] = [
    "knowledge_graph",
    "vector",
    "timeline",
    "todo",
    "top_of_mind",
];
pub(crate) const DEFAULT_AGENT_MEMORY_MAX_ENTRIES: usize = 8;
pub(crate) const MAX_AGENT_MEMORY_MAX_ENTRIES: usize = 64;
const MAX_AGENT_MEMORY_TITLE_BYTES: usize = 200;
const MAX_AGENT_MEMORY_BODY_BYTES: usize = 64 * 1024;
const MAX_AGENT_MEMORY_TAGS: usize = 32;
const MAX_AGENT_MEMORY_TAG_BYTES: usize = 64;
const MAX_AGENT_MEMORY_QUERY_TEXT_BYTES: usize = 16 * 1024;
pub(crate) const DEFAULT_AGENT_MEMORY_MANIFEST_K: usize = 32;
pub(crate) const MAX_AGENT_MEMORY_MANIFEST_K: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MemoryParamsError {
    ParamsMustBeObject,
    EntityRequired,
    TopicRequired,
    StoreMustBeString,
    UnsupportedStore(String),
    FactMustBeString,
    MetadataMustBeJson,
    ConflictMustBeBoolean,
    ConflictReasonMustBeString,
    EntityMustBeString,
    TopicMustBeString,
    QueryMustBeString,
    IdentityRequired,
    RealmMustBeString,
    MemoryIdRequired,
    RecordIdMustBeString,
    TitleRequired,
    BodyRequired,
    TagsMustBeArray,
    TagMustBeString,
    TitleTooLong,
    BodyTooLong,
    TooManyTags,
    TagTooLong,
    SelectionMustBeString,
    UnsupportedSelection(String),
    QueryTextMustBeString,
    QueryTextTooLong,
    QueryTermsMustBeArray,
    QueryTermMustBeString,
    MaxEntriesMustBePositiveInteger,
    MaxEntriesOutOfRange,
    TierMustBeString,
    UnsupportedTier(String),
    KMustBePositiveInteger,
    KOutOfRange,
    KRequiresWorkingSetTier,
    VerdictRequired,
    UnsupportedVerdict(String),
    ExpectedContentHashRequired,
    RationaleMustBeString,
    RationaleTooLong,
    ReviewByMsMustBeTime,
    Index(MemoryIndexError),
}

impl MemoryParamsError {
    pub(super) fn backend_message(error: &LocalJsonMemoryStoreError) -> String {
        match error {
            LocalJsonMemoryStoreError::InvalidConfig(reason)
            | LocalJsonMemoryStoreError::Io(reason)
            | LocalJsonMemoryStoreError::Serialize(reason)
            | LocalJsonMemoryStoreError::InvalidStoreData(reason)
            | LocalJsonMemoryStoreError::ExternalCallFailed(reason) => reason.clone(),
        }
    }

    pub(crate) fn message(&self) -> String {
        match self {
            MemoryParamsError::ParamsMustBeObject => "params must be a JSON object".to_string(),
            MemoryParamsError::EntityRequired => "entity must be a non-empty string".to_string(),
            MemoryParamsError::TopicRequired => "topic must be a non-empty string".to_string(),
            MemoryParamsError::StoreMustBeString => {
                "store must be a non-empty string when provided".to_string()
            }
            MemoryParamsError::UnsupportedStore(store) => format!(
                "store '{store}' is unsupported (allowed: knowledge_graph, vector, timeline, todo, top_of_mind)"
            ),
            MemoryParamsError::FactMustBeString => {
                "fact must be a non-empty string when provided".to_string()
            }
            MemoryParamsError::MetadataMustBeJson => {
                "metadata must be a JSON object when provided".to_string()
            }
            MemoryParamsError::ConflictMustBeBoolean => {
                "conflict must be a boolean when provided".to_string()
            }
            MemoryParamsError::ConflictReasonMustBeString => {
                "conflict_reason must be a string when provided".to_string()
            }
            MemoryParamsError::EntityMustBeString => "entity filter must be a string".to_string(),
            MemoryParamsError::TopicMustBeString => "topic filter must be a string".to_string(),
            MemoryParamsError::QueryMustBeString => "query filter must be a string".to_string(),
            MemoryParamsError::IdentityRequired => {
                "identity must be a valid non-empty string".to_string()
            }
            MemoryParamsError::RealmMustBeString => {
                "realm must be a non-empty string when provided".to_string()
            }
            MemoryParamsError::MemoryIdRequired => {
                "memory_id must be a non-empty string".to_string()
            }
            MemoryParamsError::RecordIdMustBeString => {
                "record_id must be a non-empty string when provided".to_string()
            }
            MemoryParamsError::TitleRequired => "title must be a non-empty string".to_string(),
            MemoryParamsError::BodyRequired => "body must be a non-empty string".to_string(),
            MemoryParamsError::TagsMustBeArray => "tags must be an array when provided".to_string(),
            MemoryParamsError::TagMustBeString => {
                "tags must contain only non-empty strings".to_string()
            }
            MemoryParamsError::TitleTooLong => "title must be at most 200 bytes".to_string(),
            MemoryParamsError::BodyTooLong => "body must be at most 65536 bytes".to_string(),
            MemoryParamsError::TooManyTags => "tags must contain at most 32 entries".to_string(),
            MemoryParamsError::TagTooLong => "tags must be at most 64 bytes".to_string(),
            MemoryParamsError::SelectionMustBeString => {
                "selection must be 'always' or 'contextual' when provided".to_string()
            }
            MemoryParamsError::UnsupportedSelection(selection) => {
                format!("selection must be 'always' or 'contextual' (got '{selection}')")
            }
            MemoryParamsError::QueryTextMustBeString => {
                "query_text must be a non-empty string when provided".to_string()
            }
            MemoryParamsError::QueryTextTooLong => {
                "query_text must be at most 16384 bytes".to_string()
            }
            MemoryParamsError::QueryTermsMustBeArray => {
                "query_terms must be an array when provided".to_string()
            }
            MemoryParamsError::QueryTermMustBeString => {
                "query_terms must contain only non-empty strings".to_string()
            }
            MemoryParamsError::MaxEntriesMustBePositiveInteger => {
                "max_entries must be a positive integer when provided".to_string()
            }
            MemoryParamsError::MaxEntriesOutOfRange => {
                "max_entries must be between 1 and 64".to_string()
            }
            MemoryParamsError::TierMustBeString => {
                "tier must be 'working_set' or 'full' when provided".to_string()
            }
            MemoryParamsError::UnsupportedTier(tier) => {
                format!("tier must be 'working_set' or 'full' (got '{tier}')")
            }
            MemoryParamsError::KMustBePositiveInteger => {
                "k must be a positive integer when provided".to_string()
            }
            MemoryParamsError::KOutOfRange => {
                format!("k must be between 1 and {MAX_AGENT_MEMORY_MANIFEST_K}")
            }
            MemoryParamsError::KRequiresWorkingSetTier => {
                "k is only valid with tier 'working_set'".to_string()
            }
            MemoryParamsError::VerdictRequired => {
                "verdict must be 'release' or 'tombstone'".to_string()
            }
            MemoryParamsError::UnsupportedVerdict(verdict) => {
                format!("verdict must be 'release' or 'tombstone' (got '{verdict}')")
            }
            MemoryParamsError::ExpectedContentHashRequired => {
                "expected_content_hash must be the non-empty content_hash of the reviewed record"
                    .to_string()
            }
            MemoryParamsError::RationaleMustBeString => {
                "rationale must be a string when provided".to_string()
            }
            MemoryParamsError::RationaleTooLong => format!(
                "rationale must be at most {} bytes",
                crate::memory::review::MAX_REVIEW_RATIONALE_BYTES
            ),
            MemoryParamsError::ReviewByMsMustBeTime => {
                "review_by_ms must be a time in milliseconds since the Unix epoch (a \
                 non-negative integer), or null to clear the record's review-by time"
                    .to_string()
            }
            MemoryParamsError::Index(MemoryIndexError::EntityRequired) => {
                "entity must be a non-empty string".to_string()
            }
            MemoryParamsError::Index(MemoryIndexError::TopicRequired) => {
                "topic must be a non-empty string".to_string()
            }
            MemoryParamsError::Index(MemoryIndexError::UnsupportedStore(store)) => format!(
                "store '{store}' is unsupported (allowed: knowledge_graph, vector, timeline, todo, top_of_mind)"
            ),
            MemoryParamsError::Index(MemoryIndexError::FactRequiredWhenConflictUnset) => {
                "fact is required unless conflict=true".to_string()
            }
            MemoryParamsError::Index(MemoryIndexError::BackendPersistFailed(error)) => {
                format!(
                    "memory backend persistence failed: {}",
                    Self::backend_message(error)
                )
            }
        }
    }
}

/// What a remember or an update asks of the record's review-by time, by
/// its `review_by_ms` member: absent keeps the time as it is, `null`
/// clears it, and a number sets or moves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReviewByParam {
    #[default]
    Keep,
    Clear,
    Set(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryRememberRpcRequest {
    pub(crate) identity: AgentIdentity,
    pub(crate) realm: String,
    pub(crate) memory: NewAgentMemory,
    pub(crate) review_by: ReviewByParam,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryForgetRpcRequest {
    pub(crate) identity: AgentIdentity,
    pub(crate) realm: String,
    pub(crate) target: AgentMemoryTarget,
}

/// `meta/memory/quarantine/decide`: one review decision over a
/// quarantined record in `identity`'s scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemoryQuarantineDecideRpcRequest {
    pub(crate) identity: AgentIdentity,
    pub(crate) realm: String,
    pub(crate) memory_id: String,
    pub(crate) decision: crate::memory::review::QuarantineDecision,
    pub(crate) expected_content_hash: String,
    pub(crate) rationale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryRecallRpcRequest {
    pub(crate) request: AgentMemoryRecallRequest,
    /// The one record the recall reads, when the request names a
    /// `record_id`: the selection, the query and the bound are then not
    /// consulted.
    pub(crate) record_id: Option<String>,
}

/// `meta/agent_memory/update` — supersede within a record's lineage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryUpdateRpcRequest {
    pub(crate) identity: AgentIdentity,
    pub(crate) realm: String,
    pub(crate) target: AgentMemoryTarget,
    pub(crate) memory: NewAgentMemory,
    pub(crate) review_by: ReviewByParam,
}

/// `meta/agent_memory/manifest` — tiered metadata index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryManifestRpcRequest {
    pub(crate) identity: AgentIdentity,
    pub(crate) realm: String,
    pub(crate) tier: ManifestTier,
}

pub(super) fn parse_memory_stores_params(params: &Value) -> Result<(), MemoryParamsError> {
    if params.is_null() || params.is_object() {
        return Ok(());
    }
    Err(MemoryParamsError::ParamsMustBeObject)
}

pub(crate) fn parse_agent_memory_remember_params(
    params: &Value,
) -> Result<AgentMemoryRememberRpcRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let identity = parse_agent_memory_identity(object)?;
    let realm = parse_agent_memory_realm(object)?;
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::TitleRequired)?
        .to_string();
    if title.len() > MAX_AGENT_MEMORY_TITLE_BYTES {
        return Err(MemoryParamsError::TitleTooLong);
    }
    let body = object
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::BodyRequired)?
        .to_string();
    if body.len() > MAX_AGENT_MEMORY_BODY_BYTES {
        return Err(MemoryParamsError::BodyTooLong);
    }
    let tags = match object.get("tags") {
        None => Vec::new(),
        Some(value) => {
            let tags = value.as_array().ok_or(MemoryParamsError::TagsMustBeArray)?;
            if tags.len() > MAX_AGENT_MEMORY_TAGS {
                return Err(MemoryParamsError::TooManyTags);
            }
            tags.iter()
                .map(|tag| {
                    let tag = tag
                        .as_str()
                        .ok_or(MemoryParamsError::TagMustBeString)?
                        .trim();
                    if tag.is_empty() {
                        return Err(MemoryParamsError::TagMustBeString);
                    }
                    if tag.len() > MAX_AGENT_MEMORY_TAG_BYTES {
                        return Err(MemoryParamsError::TagTooLong);
                    }
                    Ok(tag.to_string())
                })
                .collect::<Result<Vec<_>, _>>()?
        }
    };
    Ok(AgentMemoryRememberRpcRequest {
        identity,
        realm,
        memory: NewAgentMemory { title, body, tags },
        review_by: parse_review_by_ms(object)?,
    })
}

/// What a request asks of the record's review-by time ([`ReviewByParam`]).
/// A `review_by_ms` that is neither a time nor `null` is refused before
/// anything is written.
fn parse_review_by_ms(
    object: &serde_json::Map<String, Value>,
) -> Result<ReviewByParam, MemoryParamsError> {
    match object.get("review_by_ms") {
        None => Ok(ReviewByParam::Keep),
        Some(Value::Null) => Ok(ReviewByParam::Clear),
        Some(value) => value
            .as_u64()
            .map(ReviewByParam::Set)
            .ok_or(MemoryParamsError::ReviewByMsMustBeTime),
    }
}

pub(crate) fn parse_agent_memory_update_params(
    params: &Value,
) -> Result<AgentMemoryUpdateRpcRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let identity = parse_agent_memory_identity(object)?;
    let realm = parse_agent_memory_realm(object)?;
    let memory_target = parse_agent_memory_target(object)?;
    // Same title/body/tags shape and caps as remember, wire-compatibly.
    let remember = parse_agent_memory_remember_params(params)?;
    Ok(AgentMemoryUpdateRpcRequest {
        identity,
        realm,
        target: memory_target,
        memory: remember.memory,
        review_by: remember.review_by,
    })
}

/// The record a request addresses: its `memory_id` (one revision's id, with
/// the meaning it has always had), its `record_id` (the record's id), or
/// both. A request that names neither is refused as one that names no
/// `memory_id`.
fn parse_agent_memory_target(
    object: &serde_json::Map<String, Value>,
) -> Result<AgentMemoryTarget, MemoryParamsError> {
    let named = |member: &str, refusal: MemoryParamsError| match object.get(member) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| Some(value.to_string()))
            .ok_or(refusal),
    };
    let memory_id = named("memory_id", MemoryParamsError::MemoryIdRequired)?;
    let record_id = named("record_id", MemoryParamsError::RecordIdMustBeString)?;
    match (memory_id, record_id) {
        (Some(memory_id), Some(record_id)) => Ok(AgentMemoryTarget::Both {
            memory_id,
            record_id,
        }),
        (Some(memory_id), None) => Ok(AgentMemoryTarget::Revision(memory_id)),
        (None, Some(record_id)) => Ok(AgentMemoryTarget::Record(record_id)),
        (None, None) => Err(MemoryParamsError::MemoryIdRequired),
    }
}

pub(crate) fn parse_agent_memory_manifest_params(
    params: &Value,
) -> Result<AgentMemoryManifestRpcRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let identity = parse_agent_memory_identity(object)?;
    let realm = parse_agent_memory_realm(object)?;
    let tier_name = match object.get("tier") {
        None => "working_set".to_string(),
        Some(value) => {
            let tier = value
                .as_str()
                .ok_or(MemoryParamsError::TierMustBeString)?
                .trim()
                .to_ascii_lowercase();
            match tier.as_str() {
                "working_set" | "full" => tier,
                _ => return Err(MemoryParamsError::UnsupportedTier(tier)),
            }
        }
    };
    let k = match object.get("k") {
        None => None,
        Some(value) => {
            let k = value
                .as_u64()
                .filter(|k| *k > 0)
                .ok_or(MemoryParamsError::KMustBePositiveInteger)?;
            let k = usize::try_from(k).map_err(|_| MemoryParamsError::KOutOfRange)?;
            if k > MAX_AGENT_MEMORY_MANIFEST_K {
                return Err(MemoryParamsError::KOutOfRange);
            }
            Some(k)
        }
    };
    let tier = match tier_name.as_str() {
        "full" => {
            if k.is_some() {
                return Err(MemoryParamsError::KRequiresWorkingSetTier);
            }
            ManifestTier::Full
        }
        _ => ManifestTier::WorkingSet(k.unwrap_or(DEFAULT_AGENT_MEMORY_MANIFEST_K)),
    };
    Ok(AgentMemoryManifestRpcRequest {
        identity,
        realm,
        tier,
    })
}

pub(crate) fn parse_agent_memory_forget_params(
    params: &Value,
) -> Result<AgentMemoryForgetRpcRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let identity = parse_agent_memory_identity(object)?;
    let realm = parse_agent_memory_realm(object)?;
    let memory_target = parse_agent_memory_target(object)?;
    Ok(AgentMemoryForgetRpcRequest {
        identity,
        realm,
        target: memory_target,
    })
}

pub(crate) fn parse_memory_quarantine_decide_params(
    params: &Value,
) -> Result<MemoryQuarantineDecideRpcRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let identity = parse_agent_memory_identity(object)?;
    let realm = parse_agent_memory_realm(object)?;
    let memory_id = object
        .get("memory_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::MemoryIdRequired)?
        .to_string();
    let verdict = object
        .get("verdict")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or(MemoryParamsError::VerdictRequired)?;
    let decision = crate::memory::review::QuarantineDecision::parse(verdict)
        .ok_or_else(|| MemoryParamsError::UnsupportedVerdict(verdict.to_string()))?;
    let expected_content_hash = object
        .get("expected_content_hash")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::ExpectedContentHashRequired)?
        .to_string();
    let rationale = match object.get("rationale") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let rationale = value
                .as_str()
                .ok_or(MemoryParamsError::RationaleMustBeString)?
                .trim();
            if rationale.len() > crate::memory::review::MAX_REVIEW_RATIONALE_BYTES {
                return Err(MemoryParamsError::RationaleTooLong);
            }
            (!rationale.is_empty()).then(|| rationale.to_string())
        }
    };
    Ok(MemoryQuarantineDecideRpcRequest {
        identity,
        realm,
        memory_id,
        decision,
        expected_content_hash,
        rationale,
    })
}

pub(crate) fn parse_agent_memory_recall_params(
    params: &Value,
) -> Result<AgentMemoryRecallRpcRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let identity = parse_agent_memory_identity(object)?;
    let realm = parse_agent_memory_realm(object)?;
    let selection = match object.get("selection") {
        None => AgentMemorySelection::Contextual,
        Some(value) => {
            let selection = value
                .as_str()
                .ok_or(MemoryParamsError::SelectionMustBeString)?
                .trim()
                .to_ascii_lowercase();
            match selection.as_str() {
                "always" => AgentMemorySelection::Always,
                "contextual" => AgentMemorySelection::Contextual,
                _ => return Err(MemoryParamsError::UnsupportedSelection(selection)),
            }
        }
    };
    let max_entries = match object.get("max_entries") {
        None => DEFAULT_AGENT_MEMORY_MAX_ENTRIES,
        Some(value) => {
            let entries = value
                .as_u64()
                .ok_or(MemoryParamsError::MaxEntriesMustBePositiveInteger)?;
            if entries == 0 {
                return Err(MemoryParamsError::MaxEntriesMustBePositiveInteger);
            }
            let entries =
                usize::try_from(entries).map_err(|_| MemoryParamsError::MaxEntriesOutOfRange)?;
            if entries > MAX_AGENT_MEMORY_MAX_ENTRIES {
                return Err(MemoryParamsError::MaxEntriesOutOfRange);
            }
            entries
        }
    };
    let query_terms = match object.get("query_terms") {
        None => Vec::new(),
        Some(value) => value
            .as_array()
            .ok_or(MemoryParamsError::QueryTermsMustBeArray)?
            .iter()
            .map(|term| {
                let term = term
                    .as_str()
                    .ok_or(MemoryParamsError::QueryTermMustBeString)?
                    .trim();
                if term.is_empty() {
                    return Err(MemoryParamsError::QueryTermMustBeString);
                }
                Ok(term.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
    };
    let query_text = match object.get("query_text") {
        None => None,
        Some(value) => {
            let query_text = value
                .as_str()
                .ok_or(MemoryParamsError::QueryTextMustBeString)?
                .trim();
            if query_text.is_empty() {
                return Err(MemoryParamsError::QueryTextMustBeString);
            }
            if query_text.len() > MAX_AGENT_MEMORY_QUERY_TEXT_BYTES {
                return Err(MemoryParamsError::QueryTextTooLong);
            }
            Some(query_text.to_string())
        }
    };

    let record_id = match object.get("record_id") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(MemoryParamsError::RecordIdMustBeString)?
                .to_string(),
        ),
    };

    Ok(AgentMemoryRecallRpcRequest {
        request: AgentMemoryRecallRequest {
            identity,
            realm,
            query_text,
            query_terms,
            selection,
            max_entries,
        },
        record_id,
    })
}

// ---------------------------------------------------------------------------
// Answers of the agent memory methods
//
// Each answer holds the members it has always held, with the values they
// have always had: `memory_id` (the manifest's `id`) is the id of one
// revision. Where the provider keeps record ids, the optional member
// `record_id` names the record that revision belongs to: the id that stays
// the same across updates. The stdio gateway and the Console build their
// answers here, so both answer alike.
// ---------------------------------------------------------------------------

/// `answer` with the member `record_id`, when there is one to name.
fn with_record_id(mut answer: Value, record_id: Option<&str>) -> Value {
    if let (Some(record_id), Some(members)) = (record_id, answer.as_object_mut()) {
        members.insert(
            "record_id".to_string(),
            Value::String(record_id.to_string()),
        );
    }
    answer
}

/// Each of `answers` with the `record_id` of the revision its `member`
/// names.
///
/// The identity runtime is named `identity_runtime` in this file, as in the
/// other handler files: the handlers' source guard reads a value named
/// `runtime` as the runtime that serves mobs.
async fn with_record_ids(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    realm: &str,
    answers: Vec<Value>,
    member: &str,
) -> Vec<Value> {
    let revisions: Vec<String> = answers
        .iter()
        .filter_map(|answer| answer[member].as_str().map(str::to_string))
        .collect();
    // An answer without the member cannot be matched with its record id:
    // then none is named.
    let record_ids = if revisions.len() == answers.len() {
        identity_runtime
            .agent_memory_record_ids(realm, &revisions)
            .await
    } else {
        None
    };
    match record_ids {
        Some(record_ids) => answers
            .into_iter()
            .zip(record_ids)
            .map(|(answer, record_id)| with_record_id(answer, Some(&record_id)))
            .collect(),
        None => answers,
    }
}

/// The answer of `meta/agent_memory/remember`: the record as written.
pub(crate) async fn agent_memory_remember_answer(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    realm: &str,
    record: &crate::identity_first::AgentMemoryRecord,
) -> Value {
    let answer = serde_json::to_value(record).unwrap_or(Value::Null);
    with_record_ids(identity_runtime, realm, vec![answer], "memory_id")
        .await
        .pop()
        .unwrap_or(Value::Null)
}

/// The answer of `meta/agent_memory/recall`: the records the request
/// selects, or the one record its `record_id` names. A record that holds a
/// review-by time carries it as `review_by_ms`; one that holds none is the
/// record it always was.
pub(crate) async fn agent_memory_recall_answer(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    recall: AgentMemoryRecallRpcRequest,
) -> Result<Value, crate::identity_first::AgentMemoryError> {
    let realm = recall.request.realm.clone();
    let identity = recall.request.identity.clone();
    let records = match &recall.record_id {
        Some(record_id) => identity_runtime
            .recall_agent_memory_record(&realm, &identity, record_id)
            .await?
            .into_iter()
            .collect(),
        None => identity_runtime.recall_agent_memory(recall.request).await?,
    };
    let times = review_by_times(identity_runtime, &realm, &identity).await?;
    let answers = records
        .iter()
        .map(|record| {
            with_review_by_ms(
                serde_json::to_value(record).unwrap_or(Value::Null),
                times.get(&record.memory_id),
            )
        })
        .collect();
    let records = with_record_ids(identity_runtime, &realm, answers, "memory_id").await;
    Ok(serde_json::json!({ "records": records }))
}

/// The review-by times of the records of `identity`'s own memory that hold
/// one, by the id of each record's active revision: the id a recalled
/// record and a manifest row carry.
async fn review_by_times(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    realm: &str,
    identity: &AgentIdentity,
) -> Result<std::collections::HashMap<String, u64>, crate::identity_first::AgentMemoryError> {
    Ok(identity_runtime
        .agent_memory_review_by(realm, identity)
        .await?
        .into_iter()
        .map(|time| (time.revision_id, time.review_by_ms))
        .collect())
}

/// `answer` with the member `review_by_ms`, when its record holds a time.
fn with_review_by_ms(mut answer: Value, review_by_ms: Option<&u64>) -> Value {
    if let (Some(review_by_ms), Some(members)) = (review_by_ms, answer.as_object_mut()) {
        members.insert("review_by_ms".to_string(), serde_json::json!(review_by_ms));
    }
    answer
}

/// The answer of `meta/agent_memory/manifest`: the metadata rows of the
/// tier the request names. A row of a record that holds a review-by time
/// carries it as `review_by_ms`; a row of a record that holds none is the
/// row it always was, so an identity whose records hold no times gets the
/// answer it always got.
pub(crate) async fn agent_memory_manifest_answer(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    manifest: AgentMemoryManifestRpcRequest,
) -> Result<Value, crate::identity_first::AgentMemoryError> {
    let rows = identity_runtime
        .manifest_agent_memory(&manifest.realm, &manifest.identity, manifest.tier)
        .await?;
    let times = review_by_times(identity_runtime, &manifest.realm, &manifest.identity).await?;
    let answers = rows
        .iter()
        .map(|row| {
            with_review_by_ms(
                serde_json::to_value(row).unwrap_or(Value::Null),
                times.get(&row.id),
            )
        })
        .collect();
    let records = with_record_ids(identity_runtime, &manifest.realm, answers, "id").await;
    Ok(serde_json::json!({ "records": records }))
}

/// The second step of a remember or an update that names `review_by_ms`:
/// set, move or clear the review-by time of the record `memory_id` names in
/// `identity`'s memory, as `author`, and say in `answer` what became of it.
/// A request that names no `review_by_ms` gets `answer` as it is.
///
/// The record write is done by then and stays done, and what became of its
/// time is never passed over in silence. The answer carries `review_by_ms`,
/// the time the record holds now (`null` once cleared), or, where the time
/// could not be stored, `review_by_not_stored` with the reason in words and
/// `review_by_not_stored_kind` with the reason as a token
/// ([`ReviewByNotStored`]).
pub(crate) async fn with_review_by_applied(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    realm: &str,
    identity: &AgentIdentity,
    memory_id: &str,
    review_by: ReviewByParam,
    author: crate::memory::records::MemoryAuthor,
    mut answer: Value,
) -> Value {
    use crate::identity_first::{AgentMemoryError, ReviewByOutcome};

    let review_by_ms = match review_by {
        ReviewByParam::Keep => return answer,
        ReviewByParam::Clear => None,
        ReviewByParam::Set(at_ms) => Some(at_ms),
    };
    let outcome = identity_runtime
        .set_agent_memory_review_by(realm, identity, memory_id, review_by_ms, author)
        .await;
    let not_stored = match outcome {
        Ok(ReviewByOutcome::Set { review_by_ms, .. }) => {
            if let Some(object) = answer.as_object_mut() {
                object.insert("review_by_ms".to_string(), serde_json::json!(review_by_ms));
            }
            return answer;
        }
        Ok(ReviewByOutcome::Held { reason }) => (ReviewByNotStored::Held, reason),
        Ok(ReviewByOutcome::LaterStorage {
            stored_version,
            known_version,
        }) => (
            ReviewByNotStored::StorageOfALaterVersion,
            crate::identity_first::agent_memory::review_by_later_storage_sentence(
                stored_version,
                known_version,
            ),
        ),
        Err(err @ AgentMemoryError::Unsupported(_)) => {
            (ReviewByNotStored::NotSupported, err.to_string())
        }
        Err(err @ AgentMemoryError::InvalidRecord(_)) => {
            (ReviewByNotStored::Refused, err.to_string())
        }
        Err(err) => (ReviewByNotStored::Failed, err.to_string()),
    };
    if let Some(object) = answer.as_object_mut() {
        let (kind, reason) = not_stored;
        object.insert(
            "review_by_not_stored".to_string(),
            serde_json::json!(reason),
        );
        object.insert(
            "review_by_not_stored_kind".to_string(),
            serde_json::json!(kind.token()),
        );
    }
    answer
}

/// Why a review-by time that a remember or an update named was not stored:
/// the `review_by_not_stored_kind` of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewByNotStored {
    /// The write gate holds what the author writes for review.
    Held,
    /// The realm's storage of the times is of a later version than this
    /// build knows.
    StorageOfALaterVersion,
    /// The memory provider keeps no review-by times.
    NotSupported,
    /// The store refused the time: the record takes none as it stands, or
    /// the time is one the store does not keep.
    Refused,
    /// The store could not be read or written.
    Failed,
}

impl ReviewByNotStored {
    /// The token of the answer.
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::StorageOfALaterVersion => "storage_of_a_later_version",
            Self::NotSupported => "not_supported",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }
}

/// The answer of `meta/agent_memory/update`.
pub(crate) fn agent_memory_update_answer(
    revised: &crate::identity_first::runtime::RevisedAgentMemory,
) -> Value {
    with_record_id(
        serde_json::json!({
            "memory_id": revised.memory_id,
            "supersedes": revised.supersedes,
        }),
        revised.record_id.as_deref(),
    )
}

/// The answer of `meta/agent_memory/forget`.
pub(crate) fn agent_memory_forget_answer(
    forgotten: &crate::identity_first::runtime::ForgottenAgentMemory,
) -> Value {
    with_record_id(
        serde_json::to_value(&forgotten.result).unwrap_or(Value::Null),
        forgotten.record_id.as_deref(),
    )
}

/// The refusal of a memory request that names a target. A request whose
/// `memory_id` and `record_id` name different records is refused invalid
/// params with `data.kind` `memory_target_mismatch`; every other refusal is
/// the provider's own, as [`agent_memory_rpc_error`] answers it.
pub(crate) fn agent_memory_target_rpc_error(
    operation: &str,
    error: crate::identity_first::runtime::AgentMemoryTargetError,
) -> JsonRpcError {
    match error {
        crate::identity_first::runtime::AgentMemoryTargetError::Mismatch {
            memory_id,
            record_id,
        } => JsonRpcError {
            code: -32602,
            message: format!(
                "agent memory {operation} failed: memory_id '{memory_id}' and record_id \
                 '{record_id}' name different records; name the record by one of them"
            ),
            data: Some(serde_json::json!({
                "kind": "memory_target_mismatch",
                "memory_id": memory_id,
                "record_id": record_id,
            })),
        },
        crate::identity_first::runtime::AgentMemoryTargetError::Memory(error) => {
            agent_memory_rpc_error(operation, error)
        }
    }
}

pub(super) fn parse_agent_memory_identity(
    object: &serde_json::Map<String, Value>,
) -> Result<AgentIdentity, MemoryParamsError> {
    object
        .get("identity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::IdentityRequired)
        .and_then(|value| {
            AgentIdentity::parse(value).map_err(|_| MemoryParamsError::IdentityRequired)
        })
}

pub(super) fn parse_agent_memory_realm(
    object: &serde_json::Map<String, Value>,
) -> Result<String, MemoryParamsError> {
    match object.get("realm") {
        None => Ok("default".to_string()),
        Some(value) => {
            let realm = value
                .as_str()
                .ok_or(MemoryParamsError::RealmMustBeString)?
                .trim();
            if realm.is_empty() {
                return Err(MemoryParamsError::RealmMustBeString);
            }
            Ok(realm.to_string())
        }
    }
}

fn parse_memory_store_field(value: &Value) -> Result<String, MemoryParamsError> {
    let store = value.as_str().ok_or(MemoryParamsError::StoreMustBeString)?;
    let canonical = store.trim().to_ascii_lowercase();
    if canonical.is_empty() {
        return Err(MemoryParamsError::StoreMustBeString);
    }
    if MEMORY_SUPPORTED_STORES.contains(&canonical.as_str()) {
        Ok(canonical)
    } else {
        Err(MemoryParamsError::UnsupportedStore(canonical))
    }
}

pub(super) fn parse_memory_index_params(
    params: &Value,
) -> Result<MemoryIndexRequest, MemoryParamsError> {
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let entity = object
        .get("entity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::EntityRequired)?;
    let topic = object
        .get("topic")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(MemoryParamsError::TopicRequired)?;
    let store = match object.get("store") {
        None => None,
        Some(value) => Some(parse_memory_store_field(value)?),
    };
    let fact = match object.get("fact") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or(MemoryParamsError::FactMustBeString)?
                .trim()
                .to_string(),
        ),
    };
    if fact.as_deref().is_some_and(str::is_empty) {
        return Err(MemoryParamsError::FactMustBeString);
    }
    let metadata = match object.get("metadata") {
        None => None,
        Some(value) => {
            if !value.is_object() {
                return Err(MemoryParamsError::MetadataMustBeJson);
            }
            Some(value.clone())
        }
    };
    let conflict = match object.get("conflict") {
        None => None,
        Some(value) => Some(
            value
                .as_bool()
                .ok_or(MemoryParamsError::ConflictMustBeBoolean)?,
        ),
    };
    let conflict_reason = match object.get("conflict_reason") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or(MemoryParamsError::ConflictReasonMustBeString)?
                .to_string(),
        ),
    };

    Ok(MemoryIndexRequest {
        entity: entity.to_string(),
        topic: topic.to_string(),
        store,
        fact,
        metadata,
        conflict,
        conflict_reason,
    })
}

pub(super) fn parse_memory_query_params(
    params: &Value,
) -> Result<MemoryQueryRequest, MemoryParamsError> {
    if params.is_null() {
        return Ok(MemoryQueryRequest {
            entity: None,
            topic: None,
            store: None,
            query: None,
        });
    }
    let object = params
        .as_object()
        .ok_or(MemoryParamsError::ParamsMustBeObject)?;
    let entity = match object.get("entity") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or(MemoryParamsError::EntityMustBeString)?
                .to_string(),
        ),
    };
    let topic = match object.get("topic") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or(MemoryParamsError::TopicMustBeString)?
                .to_string(),
        ),
    };
    let store = match object.get("store") {
        None => None,
        Some(value) => Some(parse_memory_store_field(value)?),
    };
    let query = match object.get("query") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or(MemoryParamsError::QueryMustBeString)?
                .to_string(),
        ),
    };
    Ok(MemoryQueryRequest {
        entity,
        topic,
        store,
        query,
    })
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::error::Error;

    #[test]
    fn agent_memory_recall_defaults_to_contextual_selection() -> Result<(), Box<dyn Error>> {
        let parsed = parse_agent_memory_recall_params(&json!({
            "identity": "identity:luka",
            "query_text": "Where is my passport?",
            "query_terms": ["passport"]
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;

        assert_eq!(parsed.request.selection, AgentMemorySelection::Contextual);
        assert_eq!(parsed.request.realm, "default");
        assert_eq!(
            parsed.request.query_text,
            Some("Where is my passport?".to_string())
        );
        assert_eq!(parsed.request.query_terms, vec!["passport".to_string()]);
        Ok(())
    }

    #[test]
    fn memory_quarantine_decide_params_bind_scope_verdict_and_content() -> Result<(), Box<dyn Error>>
    {
        let parsed = parse_memory_quarantine_decide_params(&json!({
            "identity": " lead:main ",
            "memory_id": "mem-1",
            "verdict": "release",
            "expected_content_hash": "abc123",
            "rationale": "  confirmed with the reader  "
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;
        assert_eq!(parsed.identity.as_str(), "lead:main");
        assert_eq!(parsed.realm, "default");
        assert_eq!(parsed.memory_id, "mem-1");
        assert_eq!(
            parsed.decision,
            crate::memory::review::QuarantineDecision::Release
        );
        assert_eq!(parsed.expected_content_hash, "abc123");
        assert_eq!(
            parsed.rationale.as_deref(),
            Some("confirmed with the reader")
        );

        let base = json!({
            "identity": "lead:main",
            "memory_id": "mem-1",
            "verdict": "tombstone",
            "expected_content_hash": "abc123"
        });
        let with = |key: &str, value: serde_json::Value| {
            let mut params = base.clone();
            params[key] = value;
            parse_memory_quarantine_decide_params(&params).err()
        };
        assert_eq!(
            parse_memory_quarantine_decide_params(&base)
                .map_err(|err| std::io::Error::other(err.message()))?
                .rationale,
            None
        );
        assert_eq!(
            with("verdict", json!("hold")),
            Some(MemoryParamsError::UnsupportedVerdict("hold".to_string()))
        );
        assert_eq!(
            with("verdict", json!(1)),
            Some(MemoryParamsError::VerdictRequired)
        );
        assert_eq!(
            with("expected_content_hash", json!(" ")),
            Some(MemoryParamsError::ExpectedContentHashRequired)
        );
        assert_eq!(
            with("rationale", json!(7)),
            Some(MemoryParamsError::RationaleMustBeString)
        );
        assert_eq!(
            with(
                "rationale",
                json!("r".repeat(crate::memory::review::MAX_REVIEW_RATIONALE_BYTES + 1))
            ),
            Some(MemoryParamsError::RationaleTooLong)
        );
        assert_eq!(
            with("memory_id", json!("")),
            Some(MemoryParamsError::MemoryIdRequired)
        );
        Ok(())
    }

    #[test]
    fn agent_memory_recall_rejects_empty_query_text() {
        let err = parse_agent_memory_recall_params(&json!({
            "identity": "identity:luka",
            "query_text": "   "
        }))
        .err();

        assert_eq!(err, Some(MemoryParamsError::QueryTextMustBeString));
    }

    #[test]
    fn agent_memory_recall_preserves_explicit_always_selection() -> Result<(), Box<dyn Error>> {
        let parsed = parse_agent_memory_recall_params(&json!({
            "identity": "identity:luka",
            "selection": "always"
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;

        assert_eq!(parsed.request.selection, AgentMemorySelection::Always);
        Ok(())
    }

    #[test]
    fn memory_query_params_accept_legacy_query_string() -> Result<(), Box<dyn Error>> {
        let parsed = parse_memory_query_params(&json!({
            "query": "recipient consent",
            "store": "todo"
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;

        assert_eq!(parsed.query, Some("recipient consent".to_string()));
        assert_eq!(parsed.store, Some("todo".to_string()));
        assert_eq!(parsed.entity, None);
        assert_eq!(parsed.topic, None);
        Ok(())
    }

    #[test]
    fn memory_query_params_reject_non_string_query() {
        let err = parse_memory_query_params(&json!({ "query": 42 })).err();
        assert_eq!(err, Some(MemoryParamsError::QueryMustBeString));
    }

    #[test]
    fn agent_memory_update_parses_full_shape() -> Result<(), Box<dyn Error>> {
        let parsed = parse_agent_memory_update_params(&json!({
            "identity": "identity:luka",
            "realm": "team",
            "memory_id": "mem-1",
            "title": "Weekly standup",
            "body": "Corrected standup time.",
            "tags": ["team"]
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;

        assert_eq!(parsed.identity.as_str(), "identity:luka");
        assert_eq!(parsed.realm, "team");
        assert_eq!(
            parsed.target,
            AgentMemoryTarget::Revision("mem-1".to_string())
        );
        assert_eq!(parsed.memory.title, "Weekly standup");
        assert_eq!(parsed.memory.body, "Corrected standup time.");
        assert_eq!(parsed.memory.tags, vec!["team".to_string()]);
        Ok(())
    }

    #[test]
    fn agent_memory_update_requires_memory_id_and_body() {
        let missing_id = parse_agent_memory_update_params(&json!({
            "identity": "identity:luka",
            "title": "T",
            "body": "B"
        }))
        .err();
        assert_eq!(missing_id, Some(MemoryParamsError::MemoryIdRequired));

        let missing_body = parse_agent_memory_update_params(&json!({
            "identity": "identity:luka",
            "memory_id": "mem-1",
            "title": "T"
        }))
        .err();
        assert_eq!(missing_body, Some(MemoryParamsError::BodyRequired));
    }

    #[test]
    fn agent_memory_manifest_defaults_to_working_set() -> Result<(), Box<dyn Error>> {
        let parsed = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka"
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;

        assert_eq!(parsed.realm, "default");
        assert_eq!(
            parsed.tier,
            ManifestTier::WorkingSet(DEFAULT_AGENT_MEMORY_MANIFEST_K)
        );

        let with_k = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka",
            "tier": "working_set",
            "k": 4
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;
        assert_eq!(with_k.tier, ManifestTier::WorkingSet(4));

        let full = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka",
            "tier": "full"
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;
        assert_eq!(full.tier, ManifestTier::Full);
        Ok(())
    }

    #[test]
    fn agent_memory_manifest_rejects_bad_tier_and_k() {
        let bad_tier = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka",
            "tier": "vector"
        }))
        .err();
        assert_eq!(
            bad_tier,
            Some(MemoryParamsError::UnsupportedTier("vector".to_string()))
        );

        let zero_k = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka",
            "k": 0
        }))
        .err();
        assert_eq!(zero_k, Some(MemoryParamsError::KMustBePositiveInteger));

        let huge_k = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka",
            "k": 100000
        }))
        .err();
        assert_eq!(huge_k, Some(MemoryParamsError::KOutOfRange));

        let k_with_full = parse_agent_memory_manifest_params(&json!({
            "identity": "identity:luka",
            "tier": "full",
            "k": 8
        }))
        .err();
        assert_eq!(
            k_with_full,
            Some(MemoryParamsError::KRequiresWorkingSetTier)
        );
    }

    #[test]
    fn agent_memory_forget_requires_memory_id() {
        let err = parse_agent_memory_forget_params(&json!({
            "identity": "identity:luka"
        }))
        .err();

        assert_eq!(err, Some(MemoryParamsError::MemoryIdRequired));
    }

    #[test]
    fn agent_memory_forget_parses_identity_realm_and_memory_id() -> Result<(), Box<dyn Error>> {
        let parsed = parse_agent_memory_forget_params(&json!({
            "identity": "identity:luka",
            "realm": "team",
            "memory_id": "mem-1"
        }))
        .map_err(|err| std::io::Error::other(err.message()))?;

        assert_eq!(parsed.identity.as_str(), "identity:luka");
        assert_eq!(parsed.realm, "team");
        assert_eq!(
            parsed.target,
            AgentMemoryTarget::Revision("mem-1".to_string())
        );
        Ok(())
    }

    /// A request names the record it addresses by `memory_id`, by
    /// `record_id` or by both; one that names neither is refused as one
    /// without a `memory_id`, and a `record_id` that is no text is refused.
    #[test]
    fn agent_memory_requests_name_their_target_by_memory_id_or_record_id() {
        let forget = |params: Value| parse_agent_memory_forget_params(&params);
        assert_eq!(
            forget(json!({"identity": "identity:desk", "record_id": " mem-1 "}))
                .map(|parsed| parsed.target),
            Ok(AgentMemoryTarget::Record("mem-1".to_string()))
        );
        assert_eq!(
            forget(
                json!({"identity": "identity:desk", "memory_id": "mem-2", "record_id": "mem-1"})
            )
            .map(|parsed| parsed.target),
            Ok(AgentMemoryTarget::Both {
                memory_id: "mem-2".to_string(),
                record_id: "mem-1".to_string(),
            })
        );
        assert_eq!(
            forget(json!({"identity": "identity:desk"})).err(),
            Some(MemoryParamsError::MemoryIdRequired)
        );
        assert_eq!(
            forget(json!({"identity": "identity:desk", "memory_id": "mem-2", "record_id": 7}))
                .err(),
            Some(MemoryParamsError::RecordIdMustBeString)
        );
        let update = parse_agent_memory_update_params(&json!({
            "identity": "identity:desk",
            "record_id": "mem-1",
            "title": "T",
            "body": "B"
        }));
        assert_eq!(
            update.map(|parsed| parsed.target),
            Ok(AgentMemoryTarget::Record("mem-1".to_string()))
        );
        let recall = parse_agent_memory_recall_params(&json!({
            "identity": "identity:desk",
            "record_id": "mem-1"
        }));
        assert_eq!(
            recall.map(|parsed| parsed.record_id),
            Ok(Some("mem-1".to_string()))
        );
    }
}
