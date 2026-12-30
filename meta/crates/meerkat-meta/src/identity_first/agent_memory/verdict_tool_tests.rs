//! The member's `memory` tool and the usage audit's verdicts: which
//! compositions give the tool the two actions over them, and what a member
//! reads and settles with them.

use std::collections::BTreeSet;
use std::error::Error;

use meerkat_core::agent::AgentToolDispatcher;
use sha2::{Digest, Sha256};

use super::*;
use crate::identity_first::types::AgentAddressability;
use crate::memory::capabilities::{DreamAuditVerdict, MemoryPanelStore, StewardStore};
use crate::memory::records::{MemoryAuthor, MemoryRecord};
use crate::memory::sqlite_store::SqliteAgentMemoryStore;
use crate::memory::verdicts::{ReadResolution, VerdictResolution};

/// sha256 of the description the `memory` tool had at the last release.
const RELEASED_DESCRIPTION_SHA256: &str =
    "ae0e82a99e4a9fc60cee11ae276f8b8d08d3c9f6f05769acf26e0a01d9639ff1";

/// sha256 of the input schema the `memory` tool had at the last release, in
/// canonical JSON ([`canonical`]).
const RELEASED_SCHEMA_SHA256: &str =
    "1b9ef06b09245cbe920c508fb2e5835f82b7095c27654adb7459fcd28b451c48";

/// What the steward's usage audit says of each record it judges here.
const STEWARDS_WORDS: &str = "the replies never leaned on this one";

const GARDENER: &str = "gardener";
const BAKER: &str = "baker";

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in &digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// `value` as JSON with every object's keys sorted and no white space.
fn canonical(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(members) => {
            let mut keys: Vec<&String> = members.keys().collect();
            keys.sort();
            let members: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::Value::String(key.clone()),
                        canonical(&members[key.as_str()])
                    )
                })
                .collect();
            format!("{{{}}}", members.join(","))
        }
        serde_json::Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        scalar => scalar.to_string(),
    }
}

fn member(name: &str) -> Result<AgentIdentity, Box<dyn Error>> {
    AgentIdentity::parse(name)
        .map_err(|err| std::io::Error::other(format!("the identity should parse: {err}")).into())
}

fn scope_of(name: &str) -> MemoryScope {
    MemoryScope::Identity {
        realm: DEFAULT_REALM.to_string(),
        identity: name.to_string(),
    }
}

fn agent(name: &str) -> MemoryAuthor {
    MemoryAuthor::Agent {
        identity: name.to_string(),
    }
}

fn store_in(dir: &std::path::Path) -> Result<Arc<SqliteAgentMemoryStore>, Box<dyn Error>> {
    Ok(Arc::new(SqliteAgentMemoryStore::open(dir)?))
}

/// The `memory` tool of the member `name` over `store`: with the two
/// actions over the usage audit's verdicts when `review` says its
/// composition offers them.
fn memory_tool(
    store: &Arc<SqliteAgentMemoryStore>,
    name: &str,
    review: bool,
) -> Result<RecorderToolDispatcher, Box<dyn Error>> {
    let provider: Arc<dyn AgentMemoryProvider> = store.clone();
    Ok(RecorderToolDispatcher::new(
        None,
        MemoryRecorder::new(provider, AgentMemoryConfig::default(), member(name)?, None)
            .offering_verdict_review(review),
    ))
}

fn memory_def(
    tools: &dyn AgentToolDispatcher,
) -> Result<Arc<meerkat_core::ToolDef>, Box<dyn Error>> {
    tools
        .tools()
        .iter()
        .find(|tool| tool.name.as_ref() == MEMORY_TOOL_NAME)
        .cloned()
        .ok_or_else(|| "the member has a `memory` tool".into())
}

/// One `memory` call: the text it answers and whether that is an error.
async fn call(
    tool: &dyn AgentToolDispatcher,
    args: serde_json::Value,
) -> Result<(String, bool), meerkat_core::error::ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).map_err(|err| {
        meerkat_core::error::ToolError::InvalidArguments {
            name: MEMORY_TOOL_NAME.to_string(),
            reason: err.to_string(),
        }
    })?;
    let outcome = tool
        .dispatch(meerkat_core::types::ToolCallView {
            id: "call-1",
            name: MEMORY_TOOL_NAME,
            args: &raw,
        })
        .await?;
    let text = outcome
        .result
        .content
        .iter()
        .filter_map(|block| match block {
            meerkat_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok((text, outcome.result.is_error))
}

/// `count` records of the member `name`, in the order they were written.
async fn written(
    store: &SqliteAgentMemoryStore,
    name: &str,
    what: &str,
    count: usize,
) -> Result<Vec<String>, Box<dyn Error>> {
    let identity = member(name)?;
    let mut revisions = Vec::with_capacity(count);
    for nth in 0..count {
        revisions.push(
            store
                .remember(
                    DEFAULT_REALM,
                    &identity,
                    NewAgentMemory {
                        title: format!("{what} {nth}"),
                        body: format!("{what} {nth} is looked after in its own week."),
                        tags: Vec::new(),
                    },
                )
                .await?
                .memory_id,
        );
    }
    Ok(revisions)
}

/// One dream run's dead-weight verdicts on `revisions`.
async fn judged_dead_weight(
    store: &SqliteAgentMemoryStore,
    run_id: &str,
    revisions: &[String],
) -> Result<(), Box<dyn Error>> {
    store
        .save_dream_audit_verdicts(
            DEFAULT_REALM,
            run_id,
            revisions
                .iter()
                .map(|revision| {
                    (
                        revision.clone(),
                        "dead_weight".to_string(),
                        STEWARDS_WORDS.to_string(),
                    )
                })
                .collect(),
        )
        .await?;
    Ok(())
}

async fn stored(
    store: &SqliteAgentMemoryStore,
    revision: &str,
) -> Result<MemoryRecord, Box<dyn Error>> {
    store
        .record_by_id(DEFAULT_REALM, revision)
        .await?
        .ok_or_else(|| format!("no stored revision {revision}").into())
}

/// The resolution of the one verdict on `revision`.
fn resolution_of(
    store: &SqliteAgentMemoryStore,
    revision: &str,
) -> Result<(Option<ReadResolution>, Option<u64>), Box<dyn Error>> {
    let rows = store.verdict_rows_in_tests(DEFAULT_REALM)?;
    let on_the_revision: Vec<&DreamAuditVerdict> = rows
        .iter()
        .filter(|row| row.record_id == revision)
        .collect();
    let [row] = on_the_revision.as_slice() else {
        return Err(format!("one verdict stands on {revision}").into());
    };
    Ok((ReadResolution::of_verdict(row), row.resolved_at_ms))
}

/// Every page of a member's `verdicts`, read to the end by the cursor each
/// page answers: the records of each page.
async fn read_through(
    tool: &dyn AgentToolDispatcher,
    page_size: Option<usize>,
) -> Result<Vec<Vec<serde_json::Value>>, Box<dyn Error>> {
    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut args = serde_json::json!({ "action": "verdicts" });
        if let Some(page_size) = page_size {
            args["max_entries"] = page_size.into();
        }
        if let Some(cursor) = cursor.take() {
            args["cursor"] = cursor.into();
        }
        let (text, is_error) = call(tool, args).await?;
        assert!(!is_error, "{text}");
        assert!(
            !text.contains(STEWARDS_WORDS),
            "the steward's own words about a record are not shown to the member"
        );
        if !text.starts_with('{') {
            // The plain sentence that says no record is under a verdict.
            return Ok(pages);
        }
        let page: serde_json::Value = serde_json::from_str(&text)?;
        pages.push(
            page["records"]
                .as_array()
                .ok_or("a page lists its records")?
                .clone(),
        );
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => return Ok(pages),
        }
    }
}

fn ids_of(pages: &[Vec<serde_json::Value>]) -> Vec<String> {
    pages
        .iter()
        .flatten()
        .filter_map(|record| record["memory_id"].as_str().map(str::to_string))
        .collect()
}

fn build_context(name: &str) -> Result<AgentBuildContext, Box<dyn Error>> {
    Ok(AgentBuildContext {
        identity: member(name)?,
        active_peers: Vec::new(),
        managed_edges: Vec::new(),
        runtime_services: Default::default(),
    })
}

fn durable_spec(name: &str) -> Result<DurableAgentSpec, Box<dyn Error>> {
    Ok(DurableAgentSpec {
        identity: member(name)?,
        profile: meerkat_mob::ProfileName::from("default"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: Default::default(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    })
}

fn draft() -> AgentBuildDraft {
    AgentBuildDraft {
        compaction_curator: Default::default(),
        model: None,
        system_prompt: None,
        additional_instructions: Vec::new(),
        labels: Default::default(),
        app_context: None,
        external_tools: Vec::new(),
        local_external_tools: Default::default(),
        provider_params: None,
    }
}

/// The `memory` tool an agent built by `customizer` is given.
async fn built_memory_def(
    customizer: AgentMemoryCustomizer,
) -> Result<Arc<meerkat_core::ToolDef>, Box<dyn Error>> {
    let mut draft = draft();
    customizer
        .customize_build(
            &build_context(GARDENER)?,
            &durable_spec(GARDENER)?,
            &mut draft,
        )
        .await?;
    let tools = draft
        .local_external_tools
        .dispatcher()
        .ok_or("the build carries the recorder")?;
    memory_def(tools.as_ref())
}

/// The tool is the one the last release shipped, with the one argument
/// every `memory` tool has gained since: `review_by`, a string. Without
/// that argument the input schema is the released one, digest for digest.
fn assert_is_the_released_tool(def: &meerkat_core::ToolDef) -> Result<(), Box<dyn Error>> {
    assert_eq!(def.name.as_ref(), "memory");
    assert_eq!(
        sha256_hex(def.description.as_bytes()),
        RELEASED_DESCRIPTION_SHA256,
        "the description is the one the last release had"
    );
    let mut schema = def.input_schema.clone();
    let review_by = schema
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|properties| properties.remove("review_by"))
        .ok_or("the `memory` tool takes `review_by`")?;
    assert_eq!(review_by["type"], "string");
    assert_eq!(
        sha256_hex(canonical(&schema).as_bytes()),
        RELEASED_SCHEMA_SHA256,
        "without `review_by`, the input schema is the one the last release had"
    );
    let provenance = def
        .provenance
        .as_ref()
        .ok_or("the `memory` tool names its source")?;
    assert_eq!(provenance.kind, meerkat_core::types::ToolSourceKind::Memory);
    assert_eq!(provenance.source_id.as_str(), "mobkit_agent_memory");
    Ok(())
}

/// Authored writes and nothing else: a provider that keeps no usage-audit
/// verdicts.
struct KeepsNoVerdicts;

#[async_trait]
impl AgentMemoryProvider for KeepsNoVerdicts {
    async fn recall(
        &self,
        _request: AgentMemoryRecallRequest,
    ) -> Result<Vec<AgentMemoryRecord>, AgentMemoryError> {
        Ok(Vec::new())
    }

    fn supports_authored_writes(&self) -> bool {
        true
    }
}

/// A composition that says nothing of the usage audit's verdicts builds the
/// `memory` tool the last release built: the same name, description and
/// provenance, and the same input schema but for `review_by`, the argument
/// every `memory` tool takes for review-by times. The two actions and their
/// arguments are answered as a tool without them answers a name it does not
/// know.
#[tokio::test]
async fn without_the_verdict_actions_the_memory_tool_is_the_released_tool()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let provider: Arc<dyn AgentMemoryProvider> = store.clone();

    assert_is_the_released_tool(&memory_tool_def())?;
    let tool = memory_tool(&store, GARDENER, false)?;
    assert_is_the_released_tool(memory_def(&tool)?.as_ref())?;
    assert_is_the_released_tool(
        built_memory_def(AgentMemoryCustomizer::new(
            provider.clone(),
            AgentMemoryConfig::default(),
        ))
        .await?
        .as_ref(),
    )?;
    assert_is_the_released_tool(
        built_memory_def(
            AgentMemoryCustomizer::new(provider, AgentMemoryConfig::default())
                .with_verdict_review(false),
        )
        .await?
        .as_ref(),
    )?;
    // A provider that keeps no verdicts is given the released tool, whatever
    // its composition offers.
    assert_is_the_released_tool(
        built_memory_def(
            AgentMemoryCustomizer::new(Arc::new(KeepsNoVerdicts), AgentMemoryConfig::default())
                .with_verdict_review(true),
        )
        .await?
        .as_ref(),
    )?;

    for action in ["verdicts", "keep"] {
        let (text, is_error) = call(&tool, serde_json::json!({ "action": action })).await?;
        assert!(is_error);
        assert_eq!(
            text,
            format!(
                "unknown action '{action}' (expected remember, update, forget, recall, or \
                 propose_to_mob)"
            )
        );
    }
    for (argument, args) in [
        (
            "cursor",
            serde_json::json!({ "action": "recall", "cursor": "1:mem-1" }),
        ),
        (
            "reason",
            serde_json::json!({
                "action": "remember", "title": "Watering day",
                "body": "The beds are watered on Tuesdays.", "reason": "it is so",
            }),
        ),
    ] {
        let refused = call(&tool, args).await;
        let Err(meerkat_core::error::ToolError::InvalidArguments { reason, .. }) = &refused else {
            return Err(format!("`{argument}` is no argument of the tool: {refused:?}").into());
        };
        assert!(
            reason.contains(&format!("unknown field `{argument}`")),
            "{reason}"
        );
    }
    let (text, _) = call(&tool, serde_json::json!({ "action": "recall" })).await?;
    assert_eq!(text, "No matching memory records.", "nothing was stored");
    Ok(())
}

/// A composition that offers the two actions gives the tool one more
/// sentence of description, the two action names and their two arguments,
/// and changes nothing else of it.
#[tokio::test]
async fn with_the_verdict_actions_the_memory_tool_gains_them_and_nothing_else()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let provider: Arc<dyn AgentMemoryProvider> = store.clone();
    let released = memory_tool_def();

    let tool = memory_tool(&store, GARDENER, true)?;
    let def = memory_def(&tool)?;
    let built = built_memory_def(
        AgentMemoryCustomizer::new(provider, AgentMemoryConfig::default())
            .with_verdict_review(true),
    )
    .await?;
    assert_eq!(built.description, def.description);
    assert_eq!(built.input_schema, def.input_schema);

    assert_eq!(def.name, released.name);
    let (provenance, released_provenance) = (
        def.provenance.as_ref().ok_or("the tool names its source")?,
        released
            .provenance
            .as_ref()
            .ok_or("the tool names its source")?,
    );
    assert_eq!(provenance.kind, released_provenance.kind);
    assert_eq!(
        provenance.source_id.as_str(),
        released_provenance.source_id.as_str()
    );
    assert_eq!(
        def.description,
        format!(
            "{} `verdicts` lists, in pages, the records of yours that the memory steward's usage \
             audit judged dead weight (put into your turns while no reply depended on them), \
             each whole with its usage figures; pass its `next_cursor` back as `cursor` to read \
             on. Answer each one: `update` it, `forget` it, or `keep` it with a `reason`. Each \
             of the three settles the verdict.",
            released.description
        )
    );

    let properties = &def.input_schema["properties"];
    assert_eq!(
        properties["action"]["enum"],
        serde_json::json!([
            "remember",
            "update",
            "forget",
            "recall",
            "propose_to_mob",
            "verdicts",
            "keep"
        ])
    );
    assert_eq!(
        properties["cursor"],
        serde_json::json!({
            "type": "string",
            "description": "Where the last `verdicts` page ended: its `next_cursor`, as it was \
                            given. Omit to read from the start."
        })
    );
    assert_eq!(
        properties["reason"],
        serde_json::json!({
            "type": "string",
            "description": "Why the record is kept (required for keep)."
        })
    );
    // Without what the two actions add, the schema is the released one.
    let mut without = def.input_schema.clone();
    let released_properties = &released.input_schema["properties"];
    for argument in ["cursor", "reason"] {
        without["properties"]
            .as_object_mut()
            .ok_or("the schema lists properties")?
            .remove(argument);
    }
    without["properties"]["action"]["enum"] = released_properties["action"]["enum"].clone();
    // `review_by` is reworded with them: where the tool has the verdicts,
    // its words say that an update which names only a time settles none.
    for reworded in ["memory_id", "max_entries", "review_by"] {
        assert_ne!(
            without["properties"][reworded]["description"],
            released_properties[reworded]["description"],
            "`{reworded}` says what it is in the two actions"
        );
        without["properties"][reworded]["description"] =
            released_properties[reworded]["description"].clone();
    }
    assert_eq!(without, released.input_schema);
    Ok(())
}

/// A member with 300 records, 40 of them under an open dead-weight verdict,
/// reads all 40 through its own tool, in pages, each record whole with its
/// usage and none of the steward's own words. It answers "keep" on one, and
/// that verdict is settled with its reason and its name; it forgets a
/// second, and that verdict is settled in the write that forgets the
/// record. Another member reads neither and settles neither.
#[tokio::test]
async fn a_member_reads_its_open_verdicts_in_pages_keeps_one_and_forgets_one()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let beds = written(&store, GARDENER, "Bed", 300).await?;
    let loaves = written(&store, BAKER, "Loaf", 2).await?;
    let judged: Vec<String> = beds.iter().step_by(7).take(40).cloned().collect();
    assert_eq!(judged.len(), 40);
    judged_dead_weight(&store, "dream-1", &judged).await?;
    judged_dead_weight(&store, "dream-1", &loaves[..1]).await?;
    let gardener = memory_tool(&store, GARDENER, true)?;
    let baker = memory_tool(&store, BAKER, true)?;

    // The default page is the configured recall bound; a call names its own.
    let by_default = read_through(&gardener, None).await?;
    assert_eq!(
        by_default.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![8; 5]
    );
    let pages = read_through(&gardener, Some(16)).await?;
    assert_eq!(
        pages.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![16, 16, 8]
    );
    let shown = ids_of(&pages);
    assert_eq!(
        shown,
        ids_of(&by_default),
        "the same records in the same order"
    );
    assert_eq!(shown.len(), 40);
    assert_eq!(
        shown.iter().cloned().collect::<BTreeSet<_>>(),
        judged.iter().cloned().collect::<BTreeSet<_>>()
    );
    for record in pages.iter().flatten() {
        let id = record["memory_id"]
            .as_str()
            .ok_or("a record names its id")?;
        let nth = beds
            .iter()
            .position(|revision| revision == id)
            .ok_or("a record of the gardener's")?;
        assert_eq!(record["title"], format!("Bed {nth}"));
        assert_eq!(
            record["body"],
            format!("Bed {nth} is looked after in its own week.")
        );
        assert_eq!(record["kind"], "fact");
        assert!(record["created_at_ms"].as_u64().is_some());
        assert!(record["updated_at_ms"].as_u64().is_some());
        assert_eq!(record["usage"]["injected_count"], 0);
        assert_eq!(record["usage"]["turn_injections"], 0);
        assert_eq!(record["usage"]["explicit_recall_count"], 0);
        assert_eq!(record["verdict"]["verdict"], "dead_weight");
        assert_eq!(record["verdict"]["times_judged"], 1);
        assert!(record["verdict"]["first_judged_at_ms"].as_u64().is_some());
    }

    let (kept, forgotten, untouched) = (&shown[0], &shown[1], &shown[2]);
    let (text, is_error) = call(
        &gardener,
        serde_json::json!({
            "action": "keep", "memory_id": kept,
            "reason": "keep, because the bed is still sown each spring",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(
        text,
        format!("Kept memory {kept}: its open verdict is settled with your reason.")
    );
    assert_eq!(
        resolution_of(&store, kept)?.0,
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "keep, because the bed is still sown each spring".to_string(),
            resolved_by: agent(GARDENER),
        }))
    );

    let (text, is_error) = call(
        &gardener,
        serde_json::json!({ "action": "forget", "memory_id": forgotten }),
    )
    .await?;
    assert!(!is_error, "{text}");
    let record = stored(&store, forgotten).await?;
    assert_eq!(
        resolution_of(&store, forgotten)?,
        (
            Some(ReadResolution::Typed(VerdictResolution::Tombstoned {
                resolved_by: Some(agent(GARDENER)),
            })),
            Some(record.updated_at_ms)
        ),
        "settled by the write that forgot the record"
    );

    // Another member is shown its own one record, and neither keeps nor
    // forgets a record of the gardener's.
    assert_eq!(ids_of(&read_through(&baker, Some(16)).await?), loaves[..1]);
    for action in ["keep", "forget"] {
        let (text, is_error) = call(
            &baker,
            serde_json::json!({
                "action": action, "memory_id": untouched, "reason": "it is mine to keep",
            }),
        )
        .await?;
        assert!(is_error, "{action}: {text}");
        assert_eq!(
            text,
            format!("memory {untouched} was not found in your scope")
        );
    }
    assert_eq!(resolution_of(&store, untouched)?, (None, None));

    let left = ids_of(&read_through(&gardener, Some(32)).await?);
    assert_eq!(left, shown[2..], "the two that were answered are gone");
    Ok(())
}

/// Reading the open verdicts is no recall: it leaves the usage counters of
/// the records it shows as they were, so the next audit judges what the
/// member used, not what it reviewed.
#[tokio::test]
async fn reading_the_open_verdicts_marks_no_recall() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let beds = written(&store, GARDENER, "Bed", 1).await?;
    judged_dead_weight(&store, "dream-1", &beds).await?;
    let gardener = memory_tool(&store, GARDENER, true)?;

    assert_eq!(ids_of(&read_through(&gardener, None).await?), beds);
    assert_eq!(
        stored(&store, &beds[0])
            .await?
            .usage
            .counts()
            .ok_or("missing counters")?
            .explicit_recall_count,
        0
    );

    let (_, is_error) = call(
        &gardener,
        serde_json::json!({ "action": "recall", "memory_id": beds[0] }),
    )
    .await?;
    assert!(!is_error);
    assert_eq!(
        stored(&store, &beds[0])
            .await?
            .usage
            .counts()
            .ok_or("missing counters")?
            .explicit_recall_count,
        1
    );
    Ok(())
}

/// A `keep` names its record and its reason, and a `verdicts` call a cursor
/// a page answered: each call that does not is told what it lacks, and
/// settles nothing.
#[tokio::test]
async fn a_keep_names_its_record_and_its_reason() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let beds = written(&store, GARDENER, "Bed", 1).await?;
    judged_dead_weight(&store, "dream-1", &beds).await?;
    let gardener = memory_tool(&store, GARDENER, true)?;

    for (args, told) in [
        (
            serde_json::json!({ "action": "keep", "reason": "it is so" }),
            "`memory_id` is required for action \"keep\"",
        ),
        (
            serde_json::json!({ "action": "keep", "memory_id": beds[0] }),
            "`reason` is required for action \"keep\"",
        ),
        (
            serde_json::json!({ "action": "keep", "memory_id": beds[0], "reason": "  " }),
            "`reason` is required for action \"keep\"",
        ),
        (
            serde_json::json!({ "action": "keep", "memory_id": beds[0], "reason": "x".repeat(401) }),
            "at most 400 bytes",
        ),
        (
            serde_json::json!({ "action": "verdicts", "cursor": "not a cursor" }),
            "`cursor`",
        ),
        (
            serde_json::json!({ "action": "review" }),
            "unknown action 'review' (expected remember, update, forget, recall, \
             propose_to_mob, verdicts, or keep)",
        ),
    ] {
        let (text, is_error) = call(&gardener, args).await?;
        assert!(is_error, "{text}");
        assert!(text.contains(told), "{text}");
    }
    assert_eq!(resolution_of(&store, &beds[0])?, (None, None));

    // A record with no open verdict is kept as it is: no error, and
    // nothing is settled.
    let other = written(&store, GARDENER, "Hedge", 1).await?;
    let (text, is_error) = call(
        &gardener,
        serde_json::json!({ "action": "keep", "memory_id": other[0], "reason": "it is so" }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(
        text,
        format!(
            "Memory {} has no open verdict: nothing was settled.",
            other[0]
        )
    );
    Ok(())
}

/// A write gate that holds every write an agent authors for review, as the
/// store's gate does for a session that read untrusted content.
struct HoldsWhatAnAgentWrites;

impl crate::memory::taint::LlmWriteGate for HoldsWhatAnAgentWrites {
    fn quarantine_reason(
        &self,
        author: &MemoryAuthor,
        _kind: crate::memory::staged::StagedBatchKind,
        _evidence: &[crate::memory::records::EvidenceRef],
    ) -> Option<String> {
        matches!(author, MemoryAuthor::Agent { .. })
            .then(|| "session tainted by an untrusted page".to_string())
    }
}

/// A keep is the keeper's judgment of its own record, and the rule that
/// holds what a session writes after it read untrusted content covers it.
/// Such a member's `update` is held for review and settles nothing, and its
/// `keep` is not applied: the verdict stays open, on the list a person
/// reads, the member is told that and why, and no record is written.
#[tokio::test]
async fn a_keep_from_a_session_that_read_untrusted_content_is_not_applied()
-> Result<(), Box<dyn Error>> {
    use crate::memory::capabilities::TaintableStore as _;
    use crate::memory::records::RecordStatus;

    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let beds = written(&store, GARDENER, "Bed", 2).await?;
    judged_dead_weight(&store, "dream-1", &beds).await?;
    let before = stored(&store, &beds[1]).await?;
    store.set_llm_write_gate(Arc::new(HoldsWhatAnAgentWrites));
    let gardener = memory_tool(&store, GARDENER, true)?;

    // The gate is in force for this member: its update is held, the judged
    // revision stays the record's content and its verdict stays open.
    let (text, is_error) = call(
        &gardener,
        serde_json::json!({
            "action": "update", "memory_id": beds[0], "body": "Bed 0 is dug over in autumn.",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(text.contains("QUARANTINED"), "{text}");
    assert_eq!(stored(&store, &beds[0]).await?.status, RecordStatus::Active);
    assert_eq!(resolution_of(&store, &beds[0])?, (None, None));

    // Its keep is not applied, and it is told so and why.
    let (text, is_error) = call(
        &gardener,
        serde_json::json!({
            "action": "keep", "memory_id": beds[1], "reason": "the bed is still sown each spring",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(text.contains("NOT APPLIED"), "{text}");
    assert!(
        text.contains("session tainted by an untrusted page"),
        "the member is told why: {text}"
    );
    assert_eq!(
        resolution_of(&store, &beds[1])?,
        (None, None),
        "the verdict stays open"
    );

    // The record the keep was about is what it was: its content, its trust
    // and its status. No record was written for the keep.
    let after = stored(&store, &beds[1]).await?;
    assert_eq!(after.status, RecordStatus::Active);
    assert_eq!(after.title, before.title);
    assert_eq!(after.body, before.body);
    assert_eq!(after.trust, before.trust);
    assert_eq!(after.updated_at_ms, before.updated_at_ms);

    // The member still reads both records under their open verdicts.
    let (text, is_error) = call(&gardener, serde_json::json!({ "action": "verdicts" })).await?;
    assert!(!is_error, "{text}");
    for bed in &beds {
        assert!(text.contains(bed.as_str()), "{bed} is still listed: {text}");
    }
    Ok(())
}

/// The two actions are operations on the member's own scope, the pinned
/// one: `verdicts` reads it and `keep` writes it. A tool without them names
/// no operation for either.
#[test]
fn the_verdict_actions_are_operations_on_the_members_own_scope() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = store_in(dir.path())?;
    let recorder = |review: bool| -> Result<MemoryRecorder, Box<dyn Error>> {
        let provider: Arc<dyn AgentMemoryProvider> = store.clone();
        Ok(MemoryRecorder::new(
            provider,
            AgentMemoryConfig::default(),
            member(GARDENER)?,
            Some("allotment".to_string()),
        )
        .offering_verdict_review(review))
    };
    let own = scope_of(GARDENER).operation_scope_ref();

    let with = recorder(true)?;
    assert_eq!(
        with.operation_target("verdicts"),
        Ok(meerkat_core::ToolOperationTarget::MemoryOperation {
            scope: own.clone(),
            operation: meerkat_core::MemoryOperation::Read,
        })
    );
    assert_eq!(
        with.operation_target("keep"),
        Ok(meerkat_core::ToolOperationTarget::MemoryOperation {
            scope: own,
            operation: meerkat_core::MemoryOperation::Write,
        })
    );
    let without = recorder(false)?;
    for action in ["verdicts", "keep"] {
        assert_eq!(
            without.operation_target(action),
            Err(format!(
                "unknown action '{action}' (expected remember, update, forget, recall, or \
                 propose_to_mob)"
            ))
        );
    }
    Ok(())
}
