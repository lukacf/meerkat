//! The console audit log: one append-only row per console change, naming
//! who made it and how it ended.
//!
//! A row records the actor the console resolved from the connection (its
//! kind, its console principal, a person's verified issuer and subject, the
//! assurance, and a digest of the person's login, never token bytes), the
//! method, the change's target (the identifiers among its params, never
//! content), the outcome (`committed`, `refused` or `failed`, with the
//! JSON-RPC code or HTTP status and the typed kind of an error) and the
//! owner's receipt (the identifiers in its answer). A row is bounded
//! whatever the caller sends: at most 16 `id` fields beyond the change's
//! known identifiers in its target and in its receipt, no key longer than
//! 64 bytes, no value longer than 256 bytes, and at most 4 KiB in all, the
//! known identifiers kept first; a row that left anything out says so
//! (`truncated`). The console writes the row once the owner answered, and
//! nothing reads the log to decide anything: each owner's own record stays
//! the authority for what happened.
//!
//! The log keeps two record sets, each bounded on its own
//! ([`ConsoleAuditSet`]): the console's changes, and MCP app tool calls, so
//! however many tool calls an app makes, no change row gives way to them.
//!
//! The log is the host's: one log for all its mobs. A row that names a
//! member names it by its mob and its identity: the `mob_id` among the
//! change's params (none for a member of the default mob, as every row
//! written before rows named a mob) beside the member field, and a row
//! keeps that mob at least as long as it keeps the member ([`Hold::Mob`]).
//!
//! The log lives in the realm's metadata store
//! ([`crate::runtime::PersistentMetadataStore`]) as pages of rows, one realm
//! document per page, and lasts as long as the store keeps its realm
//! documents: for the life of the process or across restarts, which every
//! read reports. A store that keeps no realm documents keeps no log
//! ([`ConsoleAuditLog::over`] answers `None`). Each set numbers its rows
//! from 1, and a store that keeps its documents never reuses a number:
//! pruning never removes the page the next row goes to. A log a process
//! keeps in memory starts again from 1 when the process does. Each set is
//! bounded by count and by age ([`ConsoleAuditLimits`]); whole pages are
//! pruned, so up to one page more than a bound is kept. A row is read back
//! exactly as it was stored, so the rows a newer build wrote stay readable.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::runtime::{MetadataStoreError, PersistentMetadataStore, RecordRetention};

/// The key prefix of the change rows' pages among the realm documents: the
/// page number follows, zero-padded, so the keys sort as the pages do.
const PAGE_PREFIX: &str = "console-audit/page/";

/// The key prefix of the tool call rows' pages, as [`PAGE_PREFIX`].
const TOOL_CALL_PAGE_PREFIX: &str = "console-audit/tool-calls/page/";

/// Rows per page: page `n` holds the rows numbered `n * 64 + 1` to
/// `(n + 1) * 64`.
const ROWS_PER_PAGE: u64 = 64;

/// The page format this build writes and reads.
const PAGE_VERSION: u32 = 1;

/// The most rows one read answers.
pub(crate) const CONSOLE_AUDIT_MAX_PAGE: usize = 500;

/// The rows one read answers when it names no limit.
pub(crate) const CONSOLE_AUDIT_DEFAULT_PAGE: usize = 100;

/// The most `id` fields (`id` and `*_id`) a row's target or receipt keeps
/// beyond the change's known identifiers ([`Hold`]).
const MAX_ID_FIELDS: usize = 16;

/// The longest key a row keeps; a field with a longer one is left out.
const MAX_KEY_BYTES: usize = 64;

/// The longest value a row keeps; a longer one is cut.
const MAX_VALUE_BYTES: usize = 256;

/// The most bytes one row takes, encoded with its number and time.
const MAX_ROW_BYTES: usize = 4096;

/// The JSON-RPC codes of an owner that failed: whether anything changed is
/// not known. A durable decision write whose commit the approval store
/// cannot confirm (`ErrorCode::ApprovalCommitUnknown`, `-32035`) is one: it
/// may have committed. Every other error is a refusal.
const FAILURE_CODES: [i64; 3] = [-32603, -32000, -32035];

/// The fields that name what a change is of, besides its `id` fields.
const TARGET_NAMED: &[&str] = &[
    "identity",
    "agent_identity",
    "realm",
    "role",
    "principal",
    "name",
    "decision",
    "action",
    "operation",
    "enabled",
    "expected_revision",
];

/// The known target ids: the `id` and `*_id` params the console's changes
/// read, besides the member target fields and `rule_id` ([`Hold::Target`]).
/// A row holds them as named fields, so invented `*_id` keys never push
/// them out: `id` (a Flow Editor flow), `run_id` (a flow run, its labels, a
/// member's run), `flow_id`, `session_id` and `resume_session_id` (a
/// session a member attaches or resumes), `source_member_id` and
/// `from_member_id` (a fork's source), `local_member_id`,
/// `remote_member_id`, `remote_mob_id` and `remote_peer_id` (cross-mob
/// wiring), `schedule_id`, `memory_id`, `pending_id` and
/// `approver_id` (a gating decision), `operation_id` (a topology
/// operation), `binding_id` (a WorkGraph binding), `subscription_id`,
/// `source_id` and `batch_id` (announcements), `blob_id` and `decision_id`
/// (a durable decision withdraw).
const TARGET_IDS: &[&str] = &[
    "id",
    "run_id",
    "flow_id",
    "session_id",
    "resume_session_id",
    "source_member_id",
    "from_member_id",
    "local_member_id",
    "remote_member_id",
    "remote_mob_id",
    "remote_peer_id",
    "schedule_id",
    "memory_id",
    "pending_id",
    "approver_id",
    "operation_id",
    "binding_id",
    "subscription_id",
    "source_id",
    "batch_id",
    "blob_id",
    "decision_id",
];

/// The fields of an owner's answer that a receipt keeps besides its `id`
/// fields; the audit token of a quarantine decision is one, read from the
/// decision ([`audit_receipt`]).
const RECEIPT_NAMED: &[&str] = &[
    "revision",
    "generation",
    "agent_identity",
    "supersedes",
    "audit_token",
];

/// How firmly a row holds a field against its bounds. A caller can send any
/// number of `id` fields, so the fields that name what a change is of hold
/// over them, and the member a change targets and the access rule it edits
/// hold longest: no invented field pushes them out of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Hold {
    /// An `id` field that is none of the change's known identifiers: at
    /// most [`MAX_ID_FIELDS`] of them are kept, and they give way first.
    Other,
    /// A field that names what a change is of (`realm`, `role`, `name`,
    /// ..., and the known target ids, [`TARGET_IDS`]), or a known field of
    /// the owner's receipt.
    Named,
    /// The member a change targets (the fields the console's access check
    /// judges) or the access rule it edits.
    Target,
    /// The mob of the change (`mob_id`). With a member field it is half of
    /// the member's key, so it holds longest: a row never names a member
    /// and leaves out its mob, which would read as the member of that name
    /// in the default mob.
    Mob,
}

/// The target field that names the mob of a change, and so of the member
/// the change targets.
pub(crate) const TARGET_MOB_FIELD: &str = "mob_id";

/// How firmly a target holds its field `key`.
fn target_hold(key: &str) -> Hold {
    if key == TARGET_MOB_FIELD {
        Hold::Mob
    } else if key == "rule_id"
        || crate::http_console::CONSOLE_RPC_MEMBER_TARGET_FIELDS.contains(&key)
    {
        Hold::Target
    } else if TARGET_NAMED.contains(&key) || TARGET_IDS.contains(&key) {
        Hold::Named
    } else {
        Hold::Other
    }
}

/// How firmly a receipt holds its field `key`.
fn receipt_hold(key: &str) -> Hold {
    if RECEIPT_NAMED.contains(&key) {
        Hold::Named
    } else {
        Hold::Other
    }
}

/// When a field gives way to a row's bound, the lowest first: the caller's
/// other `id` fields, then the caller's named fields, then the owner's
/// receipt (its other `id` fields before its named ones), then the member a
/// change targets and the access rule it edits, and the mob of the change
/// last.
fn give_way_order(in_receipt: bool, hold: Hold) -> u8 {
    match (in_receipt, hold) {
        (false, Hold::Other) => 0,
        (false, Hold::Named) => 1,
        (true, Hold::Other) => 2,
        (true, Hold::Named | Hold::Target | Hold::Mob) => 3,
        (false, Hold::Target) => 4,
        (false, Hold::Mob) => 5,
    }
}

/// The two record sets of the log, each with a bound of its own, so neither
/// pushes the other's rows out. A read names the one it reads (`log`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConsoleAuditSet {
    /// The console's changes: on `/console/rpc`, its multipart route and
    /// the Flow Editor's RPC.
    Changes,
    /// MCP app tool calls (`/console/mcp-apps/call-tool`): an app may call
    /// its tools as often as it likes.
    ToolCalls,
}

impl ConsoleAuditSet {
    /// The key prefix of the set's pages.
    fn page_prefix(self) -> &'static str {
        match self {
            Self::Changes => PAGE_PREFIX,
            Self::ToolCalls => TOOL_CALL_PAGE_PREFIX,
        }
    }
}

/// The bounds of one record set of the console audit log: the most rows it
/// keeps and the oldest a row may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleAuditLimits {
    /// The most rows the set keeps, give or take one page of 64 rows. At
    /// least 1: a runtime refuses a log that would keep no row when it is
    /// built.
    pub max_entries: u64,
    /// How old the newest row of a page may be for the set to keep the
    /// page.
    pub max_age: Duration,
}

impl ConsoleAuditLimits {
    /// Keep at most `max_entries` rows (at least 1), none older than
    /// `max_age` (each give or take one page of 64 rows).
    pub fn new(max_entries: u64, max_age: Duration) -> Self {
        Self {
            max_entries,
            max_age,
        }
    }
}

impl Default for ConsoleAuditLimits {
    /// 20000 rows, none older than 365 days.
    fn default() -> Self {
        Self::new(20_000, Duration::from_hours(365 * 24))
    }
}

/// The actor of one console change, as the console resolved the connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ConsoleAuditActor {
    /// `person`, `service`, `token_principal` or `anonymous`, as
    /// `meta/console/whoami` names it.
    pub(crate) kind: &'static str,
    /// The console principal the access policy keys (the token's email, or
    /// its subject); absent for an anonymous caller of an open console.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) principal: Option<String>,
    /// A person's verified OIDC issuer: with `subject`, the person's
    /// qualified principal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) issuer: Option<String>,
    /// A person's verified OIDC `sub`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subject: Option<String>,
    /// The assurance the console established for the caller.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) assurance: Option<meerkat_core::ApprovalAssurance>,
    /// `sha256:` and a hex SHA-256 naming the person's login: the login the
    /// token's signed `sid` names, else the token itself. Never the login
    /// or the token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) login_scope_digest: Option<String>,
    /// Public credential identifier, never its secret, digest or name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mcp_token_id: Option<String>,
}

/// How a console change ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConsoleAuditOutcome {
    /// The owner answered with a result.
    Committed,
    /// The change was refused: a typed refusal, invalid params, a denied
    /// access check, a read-only console.
    Refused,
    /// The owner failed (`-32603`, `-32000`, an HTTP 5xx): whether anything
    /// changed is not known.
    Failed,
}

/// The identifiers a row keeps of a change's params or of its owner's
/// answer, and whether any were left out or cut.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Identifiers {
    pub(crate) fields: Map<String, Value>,
    pub(crate) truncated: bool,
}

/// One console change to record: the row without its number and time.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ConsoleAuditEntry {
    pub(crate) actor: ConsoleAuditActor,
    /// The console method, or the route of a console change that is no
    /// JSON-RPC call (`/console/mcp-apps/call-tool`).
    pub(crate) method: String,
    /// The identifiers among the change's params ([`audit_target`]).
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub(crate) target: Map<String, Value>,
    pub(crate) outcome: ConsoleAuditOutcome,
    /// The JSON-RPC code (or the HTTP status of a route change) of a refusal
    /// or a failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code: Option<i64>,
    /// The typed kind of a refusal or a failure (`error.data.kind`, or the
    /// `error` of a route's answer), when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<String>,
    /// The identifiers in the owner's answer ([`audit_receipt`]).
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub(crate) receipt: Map<String, Value>,
    /// The row left out or cut something the change or its answer named.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) truncated: bool,
}

impl ConsoleAuditEntry {
    /// The change `actor` asked for with `method` on `target`, ended by the
    /// JSON-RPC answer `answer`: committed with the receipt of its result, or
    /// refused or failed with its error's code and kind.
    pub(crate) fn answered(
        actor: ConsoleAuditActor,
        method: String,
        target: Identifiers,
        answer: &Value,
    ) -> Self {
        let (outcome, code, kind, receipt) =
            match answer.get("error").filter(|error| !error.is_null()) {
                None => (
                    ConsoleAuditOutcome::Committed,
                    None,
                    None,
                    answer.get("result").map(audit_receipt).unwrap_or_default(),
                ),
                Some(error) => {
                    let code = error.get("code").and_then(Value::as_i64);
                    let kind = error
                        .get("data")
                        .and_then(|data| data.get("kind"))
                        .and_then(Value::as_str)
                        .map(bounded);
                    let outcome = if code.is_some_and(|code| FAILURE_CODES.contains(&code)) {
                        ConsoleAuditOutcome::Failed
                    } else {
                        ConsoleAuditOutcome::Refused
                    };
                    (outcome, code, kind, Identifiers::default())
                }
            };
        Self {
            actor,
            method,
            target: target.fields,
            outcome,
            code,
            kind,
            truncated: target.truncated || receipt.truncated,
            receipt: receipt.fields,
        }
        .within_row_bound()
    }

    /// The change `actor` asked for on the route `method` with `target`,
    /// ended by an HTTP answer with `status` and the JSON body `body`
    /// (`null` for a success, whose body the row does not read): committed
    /// on a success; failed on a server error, and on any error once the
    /// change was `dispatched` to its owner (whether anything changed is
    /// not known); refused otherwise, with the status as its code and the
    /// body's `error` as its kind.
    pub(crate) fn answered_http(
        actor: ConsoleAuditActor,
        method: String,
        target: Identifiers,
        status: u16,
        body: &Value,
        dispatched: bool,
    ) -> Self {
        let (outcome, code, kind) = if (200..300).contains(&status) {
            (ConsoleAuditOutcome::Committed, None, None)
        } else {
            let outcome = if status >= 500 || dispatched {
                ConsoleAuditOutcome::Failed
            } else {
                ConsoleAuditOutcome::Refused
            };
            let kind = body.get("error").and_then(Value::as_str).map(bounded);
            (outcome, Some(i64::from(status)), kind)
        };
        Self {
            actor,
            method,
            target: target.fields,
            outcome,
            code,
            kind,
            receipt: Map::new(),
            truncated: target.truncated,
        }
        .within_row_bound()
    }

    /// This entry, made to fit [`MAX_ROW_BYTES`] with its number and time: a
    /// field at a time gives way, in [`give_way_order`] (the caller's other
    /// `id` fields, then the caller's named fields, then the owner's
    /// receipt, and the member a change targets and the access rule it
    /// edits last; the last key first among equals), and the row says it was
    /// cut.
    fn within_row_bound(mut self) -> Self {
        /// The most a row's number and time add to its encoding.
        const NUMBER_AND_TIME_BYTES: usize = 64;
        loop {
            let size = serde_json::to_string(&self).map_or(usize::MAX, |encoded| encoded.len());
            if size.saturating_add(NUMBER_AND_TIME_BYTES) <= MAX_ROW_BYTES {
                return self;
            }
            let next = self
                .target
                .keys()
                .map(|key| (give_way_order(false, target_hold(key)), false, key))
                .chain(
                    self.receipt
                        .keys()
                        .map(|key| (give_way_order(true, receipt_hold(key)), true, key)),
                )
                .min_by(|(order, _, key), (other_order, _, other_key)| {
                    order.cmp(other_order).then_with(|| other_key.cmp(key))
                })
                .map(|(_, in_receipt, key)| (in_receipt, key.clone()));
            // Only the actor, the method and the outcome are left, each
            // bounded on its own.
            let Some((in_receipt, key)) = next else {
                return self;
            };
            if in_receipt {
                self.receipt.remove(&key);
            } else {
                self.target.remove(&key);
            }
            self.truncated = true;
        }
    }
}

/// One row of the log as stored and read: its number, the time it was
/// written (epoch milliseconds) and its other fields as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ConsoleAuditRow {
    pub(crate) seq: u64,
    pub(crate) at_ms: u64,
    #[serde(flatten)]
    pub(crate) fields: Map<String, Value>,
}

/// One read of the log: the rows of one record set after a cursor, oldest
/// first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ConsoleAuditPage {
    /// The record set read.
    pub(crate) log: ConsoleAuditSet,
    pub(crate) records: Vec<ConsoleAuditRow>,
    /// The cursor of the next read: the last row's `seq`, or the cursor this
    /// read started from when it found none.
    pub(crate) next_after_seq: u64,
    /// The oldest row the set keeps; `None` while it keeps none.
    pub(crate) oldest_available_seq: Option<u64>,
    /// The newest row the set has written, 0 before the first.
    pub(crate) latest_seq: u64,
    /// More rows follow this read.
    pub(crate) has_more: bool,
    /// The cursor named rows the set does not keep (pruned, or never
    /// written): this read starts at the oldest row kept, and the reader
    /// resynchronizes.
    pub(crate) gap: bool,
    /// How long the log keeps its rows: `process` (the metadata store keeps
    /// them for the life of the gateway process, so the log holds the rows
    /// since the gateway started) or `durable` (across restarts).
    pub(crate) retention: RecordRetention,
}

/// One stored page.
#[derive(Debug, Serialize, Deserialize)]
struct StoredPage {
    v: u32,
    rows: Vec<ConsoleAuditRow>,
}

/// The realm's console audit log over its metadata store: its two record
/// sets ([`ConsoleAuditSet`]), each bounded on its own.
pub(crate) struct ConsoleAuditLog {
    store: Arc<dyn PersistentMetadataStore>,
    /// How long the store keeps the log's pages.
    retention: RecordRetention,
    changes: RecordSet,
    tool_calls: RecordSet,
    /// Whether an append that closes a page removes the pages past the
    /// set's limits. Not for the log of a launch that does not speak for
    /// its composition: it appends its own rows and removes no page of
    /// the launch that does.
    prunes: bool,
}

/// One record set of the log: its bounds and where it stands.
struct RecordSet {
    set: ConsoleAuditSet,
    limits: ConsoleAuditLimits,
    /// The set's position, read from the store at first use. The set's
    /// appends and reads are serialized on it, so a read never sees a
    /// prune half done.
    state: tokio::sync::Mutex<AppendState>,
    // At most one page can wait in the log. Other writers wait for
    // capacity or help commit, never discard a row on overflow.
    submit: tokio::sync::mpsc::Sender<Append>,
}

impl RecordSet {
    fn new(set: ConsoleAuditSet, limits: ConsoleAuditLimits) -> Self {
        let (submit, waiting) = tokio::sync::mpsc::channel(ROWS_PER_PAGE as usize);
        Self {
            set,
            limits,
            submit,
            state: tokio::sync::Mutex::new(AppendState {
                next_seq: None,
                pruned_below: 0,
                waiting,
            }),
        }
    }

    /// The realm document key of the set's page `page`.
    fn page_key(&self, page: u64) -> String {
        format!("{}{page:020}", self.set.page_prefix())
    }
}

struct Append {
    row: ConsoleAuditRow,
    reply: tokio::sync::oneshot::Sender<Result<ConsoleAuditRow, MetadataStoreError>>,
}

/// Cursor and pending appends share the set's original serialization lock.
struct AppendState {
    waiting: tokio::sync::mpsc::Receiver<Append>,
    /// The next row's number; `None` until it is read from the store.
    next_seq: Option<u64>,
    /// Every page below this one was pruned, or found removed, by this log.
    /// A store may still list them (a host store realm lists every key it
    /// wrote in the process that removed it): they count for nothing and
    /// are never removed again.
    pruned_below: u64,
}

impl std::fmt::Debug for ConsoleAuditLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleAuditLog")
            .field("retention", &self.retention)
            .field("changes", &self.changes.limits)
            .field("tool_calls", &self.tool_calls.limits)
            .finish_non_exhaustive()
    }
}

/// The realm document key of the change rows' page `page`.
#[cfg(test)]
fn page_key(page: u64) -> String {
    format!("{PAGE_PREFIX}{page:020}")
}

fn page_of(seq: u64) -> u64 {
    seq.saturating_sub(1) / ROWS_PER_PAGE
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

impl ConsoleAuditLog {
    /// The log over `store`, each of its record sets bounded by `limits`;
    /// `None` when the store keeps no realm documents.
    pub(crate) fn over(
        store: Arc<dyn PersistentMetadataStore>,
        limits: ConsoleAuditLimits,
    ) -> Option<Self> {
        let retention = store.realm_document_retention()?;
        Some(Self {
            store,
            retention,
            changes: RecordSet::new(ConsoleAuditSet::Changes, limits),
            tool_calls: RecordSet::new(ConsoleAuditSet::ToolCalls, limits),
            prunes: true,
        })
    }

    /// This log as the log of a launch that does not speak for its
    /// composition (a candidate): its rows are appended as any launch's,
    /// and no page is removed for the limits. The pages are the
    /// authoritative launch's, whose own appends prune them.
    pub(crate) fn pruning_nothing(mut self) -> Self {
        self.prunes = false;
        self
    }

    /// Whether this log removes the pages past its limits.
    #[cfg(test)]
    pub(crate) fn prunes(&self) -> bool {
        self.prunes
    }

    /// This log with its MCP app tool calls bounded by `limits` instead.
    pub(crate) fn with_tool_call_limits(mut self, limits: ConsoleAuditLimits) -> Self {
        self.tool_calls = RecordSet::new(ConsoleAuditSet::ToolCalls, limits);
        self
    }

    fn records(&self, set: ConsoleAuditSet) -> &RecordSet {
        match set {
            ConsoleAuditSet::Changes => &self.changes,
            ConsoleAuditSet::ToolCalls => &self.tool_calls,
        }
    }

    /// The page numbers the store lists for `records`, ascending, from
    /// `from` on.
    async fn pages(&self, records: &RecordSet, from: u64) -> Result<Vec<u64>, MetadataStoreError> {
        let prefix = records.set.page_prefix();
        let mut pages = self
            .store
            .realm_document_keys(prefix)
            .await?
            .iter()
            .filter_map(|key| key.strip_prefix(prefix)?.parse::<u64>().ok())
            .filter(|page| *page >= from)
            .collect::<Vec<_>>();
        pages.sort_unstable();
        pages.dedup();
        Ok(pages)
    }

    /// The rows of `records`' page `page`; `None` when the store holds no
    /// such page.
    async fn stored_page(
        &self,
        records: &RecordSet,
        page: u64,
    ) -> Result<Option<Vec<ConsoleAuditRow>>, MetadataStoreError> {
        let key = records.page_key(page);
        let Some(document) = self.store.realm_document(&key).await? else {
            return Ok(None);
        };
        let stored: StoredPage = serde_json::from_str(&document)
            .map_err(|error| MetadataStoreError::Decode(format!("{key}: {error}")))?;
        if stored.v != PAGE_VERSION {
            return Err(MetadataStoreError::Decode(format!(
                "{key}: page format {} is not {PAGE_VERSION}",
                stored.v
            )));
        }
        Ok(Some(stored.rows))
    }

    async fn read_page(
        &self,
        records: &RecordSet,
        page: u64,
    ) -> Result<Vec<ConsoleAuditRow>, MetadataStoreError> {
        Ok(self.stored_page(records, page).await?.unwrap_or_default())
    }

    async fn write_page(
        &self,
        records: &RecordSet,
        page: u64,
        rows: Vec<ConsoleAuditRow>,
    ) -> Result<(), MetadataStoreError> {
        let key = records.page_key(page);
        let document = serde_json::to_string(&StoredPage {
            v: PAGE_VERSION,
            rows,
        })
        .map_err(|error| MetadataStoreError::Io(format!("encode {key}: {error}")))?;
        self.store.set_realm_document(&key, Some(&document)).await
    }

    /// The next row's number in `records`, read from the store the first
    /// time.
    async fn next_seq(
        &self,
        records: &RecordSet,
        state: &mut AppendState,
    ) -> Result<u64, MetadataStoreError> {
        if let Some(seq) = state.next_seq {
            return Ok(seq);
        }
        let mut newest_seq = None;
        for page in self
            .pages(records, state.pruned_below)
            .await?
            .into_iter()
            .rev()
        {
            if let Some(rows) = self.stored_page(records, page).await? {
                newest_seq = Some(
                    rows.iter()
                        .map(|row| row.seq)
                        .max()
                        .unwrap_or(page * ROWS_PER_PAGE),
                );
                break;
            }
        }
        let seq = newest_seq.map_or(1, |seq| seq.saturating_add(1));
        state.next_seq = Some(seq);
        Ok(seq)
    }

    /// Append `entry` as the next row of the record set `set`. A row that
    /// cannot be written is logged and dropped: the change it records
    /// stands as its owner answered it.
    pub(crate) async fn record_in(
        &self,
        set: ConsoleAuditSet,
        entry: ConsoleAuditEntry,
    ) -> Option<ConsoleAuditRow> {
        match self.append_in(set, entry, now_ms()).await {
            Ok(row) => Some(row),
            Err(error) => {
                tracing::warn!(%error, "a console audit row could not be written");
                None
            }
        }
    }

    /// [`Self::record_in`] the change rows.
    #[cfg(test)]
    pub(crate) async fn record(&self, entry: ConsoleAuditEntry) -> Option<ConsoleAuditRow> {
        self.record_in(ConsoleAuditSet::Changes, entry).await
    }

    /// Append `entry` as the next change row, written at `at_ms`.
    #[cfg(test)]
    async fn append(
        &self,
        entry: ConsoleAuditEntry,
        at_ms: u64,
    ) -> Result<ConsoleAuditRow, MetadataStoreError> {
        self.append_in(ConsoleAuditSet::Changes, entry, at_ms).await
    }

    /// Append `entry` as the next row of the record set `set`, written at
    /// `at_ms`.
    async fn append_in(
        &self,
        set: ConsoleAuditSet,
        entry: ConsoleAuditEntry,
        at_ms: u64,
    ) -> Result<ConsoleAuditRow, MetadataStoreError> {
        let fields = match serde_json::to_value(&entry) {
            Ok(Value::Object(fields)) => fields,
            Ok(other) => {
                return Err(MetadataStoreError::Io(format!(
                    "a console audit row encodes as {other}, not an object"
                )));
            }
            Err(error) => {
                return Err(MetadataStoreError::Io(format!(
                    "encode a console audit row: {error}"
                )));
            }
        };
        let records = self.records(set);
        let (reply, mut answer) = tokio::sync::oneshot::channel();
        let offer = records.submit.send(Append {
            row: ConsoleAuditRow {
                seq: 0,
                at_ms,
                fields,
            },
            reply,
        });
        tokio::pin!(offer);
        let mut submitted = false;
        loop {
            // An idle log writes immediately. During a burst, any caller
            // can drain the next page, including a caller waiting for a
            // queue slot. No timer, background worker or abandoned leader.
            tokio::select! {
                biased;
                result = &mut answer => return result.map_err(|_| {
                    MetadataStoreError::Io("audit page writer stopped".into())
                })?,
                queued = &mut offer, if !submitted => {
                    queued.map_err(|_| MetadataStoreError::Io("audit log closed".into()))?;
                    submitted = true;
                }
                mut state = records.state.lock() => {
                    let Ok(first) = state.waiting.try_recv() else { continue };
                    let mut batch = vec![first];
                    let saved = self.append_page(records, &mut state, &mut batch).await;
                    for item in batch {
                        let _ = item.reply.send(saved.clone().map(|()| item.row));
                    }
                }
            }
        }
    }

    /// A batch never crosses a page or a record set. Each caller gets
    /// only its own row and only once the whole page write has succeeded.
    async fn append_page(
        &self,
        records: &RecordSet,
        state: &mut AppendState,
        batch: &mut Vec<Append>,
    ) -> Result<(), MetadataStoreError> {
        let seq = self.next_seq(records, state).await?;
        let page = page_of(seq);
        let mut rows = self.read_page(records, page).await?;
        let room = ROWS_PER_PAGE - (seq - 1) % ROWS_PER_PAGE;
        while batch.len() < room as usize
            && let Ok(next) = state.waiting.try_recv()
        {
            batch.push(next);
        }
        let mut next = seq;
        let mut last_ms = 0;
        for item in batch {
            item.row.seq = next;
            last_ms = item.row.at_ms;
            rows.push(item.row.clone());
            next = next
                .checked_add(1)
                .ok_or_else(|| MetadataStoreError::Io("audit sequence exhausted".into()))?;
        }
        // A failed or interrupted write may still have reached the store.
        // Re-read its actual tail before assigning another number.
        state.next_seq = None;
        self.write_page(records, page, rows).await?;
        state.next_seq = Some(next);
        if self.prunes
            && page_of(next) != page
            && let Err(error) = self.prune(records, state, page_of(next), last_ms).await
        {
            tracing::warn!(%error, "the console audit log could not be pruned");
        }
        Ok(())
    }

    /// Remove the oldest whole pages of `records` past its limits' count or
    /// age as of `now_ms`, never `open_page` (the page the next row goes to)
    /// nor a page after it. Pages go oldest first, so the pages from the
    /// oldest one kept on are all still held; a listed page the store no
    /// longer holds is skipped and never removed again.
    async fn prune(
        &self,
        records: &RecordSet,
        state: &mut AppendState,
        open_page: u64,
        now_ms: u64,
    ) -> Result<(), MetadataStoreError> {
        let mut closed = self
            .pages(records, state.pruned_below)
            .await?
            .into_iter()
            .filter(|page| *page < open_page)
            .collect::<std::collections::VecDeque<_>>();
        // Listed pages the store no longer holds, oldest first: removed by an
        // earlier prune of this process, or listed stale.
        let mut oldest_rows = None;
        while let Some(&page) = closed.front() {
            match self.stored_page(records, page).await? {
                Some(rows) => {
                    oldest_rows = Some(rows);
                    break;
                }
                None => {
                    closed.pop_front();
                    state.pruned_below = page.saturating_add(1);
                }
            }
        }
        let kept_pages = records
            .limits
            .max_entries
            .max(1)
            .div_ceil(ROWS_PER_PAGE)
            .saturating_add(1);
        let over_count = (closed.len() as u64)
            .saturating_add(1)
            .saturating_sub(kept_pages);
        let cutoff_ms = now_ms
            .saturating_sub(u64::try_from(records.limits.max_age.as_millis()).unwrap_or(u64::MAX));
        for (index, page) in closed.into_iter().enumerate() {
            let rows = match oldest_rows.take() {
                Some(rows) => rows,
                None if (index as u64) < over_count => Vec::new(),
                None => self.read_page(records, page).await?,
            };
            let expired = (index as u64) < over_count
                || rows
                    .iter()
                    .map(|row| row.at_ms)
                    .max()
                    .is_some_and(|newest| newest < cutoff_ms);
            if !expired {
                break;
            }
            self.store
                .set_realm_document(&records.page_key(page), None)
                .await?;
            state.pruned_below = page.saturating_add(1);
        }
        Ok(())
    }

    /// [`Self::page_in`] the change rows.
    #[cfg(test)]
    pub(crate) async fn page(
        &self,
        after_seq: Option<u64>,
        limit: usize,
    ) -> Result<ConsoleAuditPage, MetadataStoreError> {
        self.page_in(ConsoleAuditSet::Changes, after_seq, limit)
            .await
    }

    /// The rows of the record set `set` after `after_seq` (from the oldest
    /// row kept without one), oldest first, at most `limit` of them
    /// (clamped to 1 to [`CONSOLE_AUDIT_MAX_PAGE`]). The read holds the
    /// set's append lock, so no append or prune changes the set under it.
    pub(crate) async fn page_in(
        &self,
        set: ConsoleAuditSet,
        after_seq: Option<u64>,
        limit: usize,
    ) -> Result<ConsoleAuditPage, MetadataStoreError> {
        let limit = limit.clamp(1, CONSOLE_AUDIT_MAX_PAGE);
        let records = self.records(set);
        let mut state = records.state.lock().await;
        let latest_seq = self.next_seq(records, &mut state).await?.saturating_sub(1);
        let pages = self.pages(records, state.pruned_below).await?;
        let mut oldest_available_seq = None;
        for page in &pages {
            if let Some(first) = self.read_page(records, *page).await?.first() {
                oldest_available_seq = Some(first.seq);
                break;
            }
        }
        // The cursor of the oldest row kept: the reads that start there miss
        // nothing the set keeps.
        let floor = oldest_available_seq.map_or(latest_seq, |oldest| oldest.saturating_sub(1));
        let gap = after_seq.is_some_and(|after| after < floor || after > latest_seq);
        let after = match after_seq {
            Some(after) if !gap => after,
            _ => floor,
        };
        let first_page = page_of(after.saturating_add(1));
        let mut rows = Vec::new();
        let mut has_more = false;
        'pages: for page in pages.into_iter().filter(|page| *page >= first_page) {
            for row in self.read_page(records, page).await? {
                if row.seq <= after || row.seq > latest_seq {
                    continue;
                }
                if rows.len() == limit {
                    has_more = true;
                    break 'pages;
                }
                rows.push(row);
            }
        }
        drop(state);
        let next_after_seq = rows.last().map_or(after, |row| row.seq);
        Ok(ConsoleAuditPage {
            log: set,
            records: rows,
            next_after_seq,
            oldest_available_seq,
            latest_seq,
            has_more,
            gap,
            retention: self.retention,
        })
    }
}

/// The identifiers among `params` a row keeps as the change's target: the
/// member a change targets (the fields the console's access check judges),
/// the fields that name what a change is of (an identity, a realm, a role,
/// a principal, a group or rule name, a decision, an action, the revision a
/// checked edit expected) and every other top-level `id` or `*_id` field,
/// when their value is a string, a number or a boolean, and the id of an
/// access rule an upsert carries. A checked access edit's fields are read
/// inside its `checked_v1` envelope. Content (messages, memory bodies,
/// labels, configurations, reasons) is never kept, and the identifiers are
/// bounded ([`identifier_fields`]), the change's known ones first
/// ([`Hold`]).
pub(crate) fn audit_target(params: &Value) -> Identifiers {
    let params = params
        .get("checked_v1")
        .filter(|envelope| envelope.is_object())
        .unwrap_or(params);
    let mut target = identifier_fields(params, target_hold);
    if let Some(rule_id) = params
        .get("rule")
        .and_then(|rule| rule.get("id"))
        .and_then(Value::as_str)
    {
        target.truncated |= rule_id.len() > MAX_VALUE_BYTES;
        target
            .fields
            .insert("rule_id".to_string(), Value::String(bounded(rule_id)));
    }
    target
}

/// The identifiers in an owner's answer a row keeps as its receipt: each
/// top-level `id` or `*_id` field, a revision or generation, the record a
/// memory update supersedes, and the audit token of a quarantine decision,
/// bounded as a target is.
pub(crate) fn audit_receipt(result: &Value) -> Identifiers {
    let mut receipt = identifier_fields(result, receipt_hold);
    if let Some(token) = result
        .get("decision")
        .and_then(|decision| decision.get("audit_token"))
        .and_then(Value::as_str)
    {
        receipt.truncated |= token.len() > MAX_VALUE_BYTES;
        receipt
            .fields
            .insert("audit_token".to_string(), Value::String(bounded(token)));
    }
    receipt
}

/// A target naming each field of `fields` that has a value, bounded as every
/// target is: for a console change that is no JSON-RPC call (an MCP app tool
/// call names its member and its tool).
pub(crate) fn target_of(fields: &[(&str, Option<&str>)]) -> Identifiers {
    let mut target = Identifiers::default();
    for (key, value) in fields {
        let Some(value) = value else {
            continue;
        };
        target.truncated |= value.len() > MAX_VALUE_BYTES;
        target
            .fields
            .insert((*key).to_string(), Value::String(bounded(value)));
    }
    target
}

/// The top-level fields of `value` a row keeps, by `hold`: every field the
/// change knows ([`Hold::Named`], [`Hold::Target`]) and at most
/// [`MAX_ID_FIELDS`] other `id` and `*_id` fields, in key order, when their
/// value is a string, a number or a boolean. A field whose key is longer
/// than [`MAX_KEY_BYTES`] is left out and a string longer than
/// [`MAX_VALUE_BYTES`] is cut; either marks the result truncated.
fn identifier_fields(value: &Value, hold: fn(&str) -> Hold) -> Identifiers {
    let mut kept = Identifiers::default();
    let Some(object) = value.as_object() else {
        return kept;
    };
    let mut others = 0_usize;
    for (key, value) in object {
        let known = hold(key) != Hold::Other;
        if !known && key != "id" && !key.ends_with("_id") {
            continue;
        }
        let value = match value {
            Value::String(text) => {
                kept.truncated |= text.len() > MAX_VALUE_BYTES;
                Value::String(bounded(text))
            }
            Value::Number(_) | Value::Bool(_) => value.clone(),
            _ => continue,
        };
        if key.len() > MAX_KEY_BYTES || (!known && others == MAX_ID_FIELDS) {
            kept.truncated = true;
            continue;
        }
        if !known {
            others += 1;
        }
        kept.fields.insert(key.clone(), value);
    }
    kept
}

/// `text` cut to at most [`MAX_VALUE_BYTES`] bytes, at a character boundary.
pub(crate) fn bounded(text: &str) -> String {
    if text.len() <= MAX_VALUE_BYTES {
        return text.to_string();
    }
    let mut end = MAX_VALUE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::runtime::InMemoryMetadataStore;

    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    /// A row names a member by its mob and its identity. However many
    /// identifiers a change carries, a row that keeps the member keeps the
    /// member's mob: it never reads as the member of that name in the
    /// default mob.
    #[test]
    fn member_keyed_audit_row_keeps_the_mob_of_the_member_it_names() {
        let wide = "x".repeat(MAX_VALUE_BYTES);
        let mut params = serde_json::Map::new();
        for key in TARGET_NAMED.iter().chain(TARGET_IDS) {
            params.insert((*key).to_string(), json!(wide));
        }
        params.insert("identity".to_string(), json!("alice"));
        params.insert(TARGET_MOB_FIELD.to_string(), json!("second"));
        let target = audit_target(&Value::Object(params));
        assert_eq!(target.fields[TARGET_MOB_FIELD], json!("second"));
        let row = ConsoleAuditEntry::answered(
            entry("meta/retire").actor,
            "meta/retire".to_string(),
            target,
            &json!({ "result": {} }),
        );
        assert!(row.truncated, "the row gave fields up to fit its bound");
        assert_eq!(row.target.get("identity"), Some(&json!("alice")));
        assert_eq!(
            row.target.get(TARGET_MOB_FIELD),
            Some(&json!("second")),
            "the member's mob holds as long as the member: {:?}",
            row.target.keys().collect::<Vec<_>>()
        );
        // The mob gives way last of all: after the member itself.
        assert!(
            give_way_order(false, target_hold(TARGET_MOB_FIELD))
                > give_way_order(false, target_hold("identity"))
        );
    }

    /// A row written before rows named a mob has none: its member is the
    /// default mob's, and it is read back exactly as it was stored.
    #[tokio::test]
    async fn member_keyed_audit_row_stored_without_a_mob_is_the_default_mobs() {
        let store: Arc<dyn PersistentMetadataStore> = Arc::new(InMemoryMetadataStore::new());
        let stored = json!({
            "v": 1,
            "rows": [{
                "seq": 1,
                "at_ms": 5,
                "actor": { "kind": "anonymous" },
                "method": "meta/retire",
                "target": { "identity": "alice" },
                "outcome": "committed",
            }],
        });
        store
            .set_realm_document(&page_key(0), Some(&stored.to_string()))
            .await
            .expect("stored page");
        let log =
            ConsoleAuditLog::over(Arc::clone(&store), ConsoleAuditLimits::default()).expect("log");
        let page = log.page(None, 10).await.expect("read");
        assert_eq!(page.records.len(), 1);
        let target = &page.records[0].fields["target"];
        assert_eq!(target["identity"], json!("alice"));
        let default_mob = crate::member_key::DefaultMob::new(meerkat_mob::MobId::from("launch"));
        assert_eq!(
            default_mob.resolve(target.get(TARGET_MOB_FIELD).and_then(Value::as_str)),
            meerkat_mob::MobId::from("launch")
        );
        assert_eq!(
            serde_json::to_value(&page.records[0]).expect("row"),
            stored["rows"][0],
            "the stored row is answered as it was written"
        );
    }

    fn entry(method: &str) -> ConsoleAuditEntry {
        ConsoleAuditEntry::answered(
            ConsoleAuditActor {
                kind: "person",
                principal: Some("alice@example.test".to_string()),
                issuer: Some("https://issuer.example.test".to_string()),
                subject: Some("sub-1".to_string()),
                assurance: Some(meerkat_core::ApprovalAssurance::PersonAuthenticated),
                mcp_token_id: None,
                login_scope_digest: Some("sha256:00".to_string()),
            },
            method.to_string(),
            Identifiers::default(),
            &json!({ "jsonrpc": "2.0", "id": 1, "result": { "accepted": true } }),
        )
    }

    fn audit_log(
        store: &Arc<InMemoryMetadataStore>,
        limits: ConsoleAuditLimits,
    ) -> ConsoleAuditLog {
        ConsoleAuditLog::over(
            Arc::clone(store) as Arc<dyn PersistentMetadataStore>,
            limits,
        )
        .expect("the in-memory store keeps realm documents")
    }

    async fn append_rows(log: &ConsoleAuditLog, count: u64, at_ms: u64) {
        for _ in 0..count {
            log.append(entry("meta/mob_labels/set"), at_ms)
                .await
                .expect("append");
        }
    }

    fn seqs(page: &ConsoleAuditPage) -> Vec<u64> {
        page.records.iter().map(|row| row.seq).collect()
    }

    /// Rows are numbered from 1 and read in order, a page of rows at a time;
    /// a new log over the same store numbers its rows after the stored ones.
    #[tokio::test]
    async fn rows_are_numbered_in_order_and_read_after_a_cursor() {
        let store = Arc::new(InMemoryMetadataStore::new());
        let first = audit_log(&store, ConsoleAuditLimits::default());
        append_rows(&first, 150, 1_000).await;

        let head = first.page(None, 100).await.expect("read");
        assert_eq!(seqs(&head), (1..=100).collect::<Vec<_>>());
        assert!(head.has_more && !head.gap);
        assert_eq!(head.next_after_seq, 100);
        assert_eq!(head.latest_seq, 150);
        assert_eq!(head.oldest_available_seq, Some(1));
        assert_eq!(
            head.retention,
            RecordRetention::Process,
            "an in-memory store keeps the log for the process"
        );
        let tail = first.page(Some(100), 100).await.expect("read");
        assert_eq!(seqs(&tail), (101..=150).collect::<Vec<_>>());
        assert!(!tail.has_more && !tail.gap);
        let empty = first.page(Some(150), 100).await.expect("read");
        assert!(empty.records.is_empty());
        assert_eq!(empty.next_after_seq, 150);

        let second = audit_log(&store, ConsoleAuditLimits::default());
        let row = second
            .append(entry("meta/reset"), 2_000)
            .await
            .expect("append");
        assert_eq!(
            row.seq, 151,
            "a restarted log numbers after the stored rows"
        );
        assert_eq!(row.fields["method"], json!("meta/reset"));
        assert_eq!(row.fields["outcome"], json!("committed"));
    }

    /// A log that prunes nothing keeps the pages its limits would remove:
    /// it is the log of a launch that does not speak for its composition,
    /// which appends its rows and removes no page of the launch that does.
    /// The same rows in a log that prunes leave a gap (the row below).
    #[tokio::test]
    async fn a_log_that_prunes_nothing_keeps_the_pages_past_its_limits() {
        let store = Arc::new(InMemoryMetadataStore::new());
        let log = audit_log(
            &store,
            ConsoleAuditLimits::new(64, Duration::from_hours(365 * 24)),
        )
        .pruning_nothing();
        assert!(!log.prunes());
        append_rows(&log, 4 * ROWS_PER_PAGE + 1, now_ms()).await;

        let page = log.page(Some(3), 10).await.expect("read");
        assert!(!page.gap, "no row was pruned: {page:?}");
        assert_eq!(page.oldest_available_seq, Some(1));
        assert_eq!(page.records.first().map(|row| row.seq), Some(4));
        assert_eq!(page.latest_seq, 4 * ROWS_PER_PAGE + 1);
    }

    /// The count bound prunes whole pages, oldest first, never the page the
    /// next row goes to; a cursor before the oldest row kept reads from
    /// there and says so, and so does a cursor past the newest row.
    #[tokio::test]
    async fn pruned_rows_leave_a_gap_the_reader_is_told_of() {
        let store = Arc::new(InMemoryMetadataStore::new());
        let log = audit_log(
            &store,
            ConsoleAuditLimits::new(64, Duration::from_hours(365 * 24)),
        );
        append_rows(&log, 4 * ROWS_PER_PAGE + 1, now_ms()).await;

        let page = log.page(Some(3), 10).await.expect("read");
        assert!(page.gap, "rows 1 to 192 were pruned: {page:?}");
        assert_eq!(page.oldest_available_seq, Some(3 * ROWS_PER_PAGE + 1));
        assert_eq!(
            page.records.first().map(|row| row.seq),
            Some(3 * ROWS_PER_PAGE + 1)
        );
        let current = log.page(Some(4 * ROWS_PER_PAGE), 10).await.expect("read");
        assert!(!current.gap);
        assert_eq!(seqs(&current), vec![4 * ROWS_PER_PAGE + 1]);
        let future = log.page(Some(10_000), 10).await.expect("read");
        assert!(future.gap, "a cursor past the newest row resynchronizes");
        assert_eq!(
            future.records.first().map(|row| row.seq),
            Some(3 * ROWS_PER_PAGE + 1)
        );
    }

    /// The age bound prunes the pages whose newest row is older than it,
    /// and keeps every page from the first one that is not.
    #[tokio::test]
    async fn pages_older_than_the_age_bound_are_pruned() {
        let store = Arc::new(InMemoryMetadataStore::new());
        let log = audit_log(
            &store,
            ConsoleAuditLimits::new(20_000, Duration::from_hours(24)),
        );
        let now = 100 * DAY_MS;
        append_rows(&log, ROWS_PER_PAGE, now - 3 * DAY_MS).await;
        append_rows(&log, ROWS_PER_PAGE, now - 2 * DAY_MS).await;
        // The third page's last row closes it, and prunes as of now.
        append_rows(&log, ROWS_PER_PAGE, now).await;

        let page = log.page(None, 500).await.expect("read");
        assert_eq!(page.oldest_available_seq, Some(2 * ROWS_PER_PAGE + 1));
        assert_eq!(page.latest_seq, 3 * ROWS_PER_PAGE);
    }

    /// A row keeps the identifiers of a change and of its receipt, never its
    /// content, and an error is a refusal unless the owner failed.
    #[test]
    fn a_row_keeps_identifiers_and_the_outcome_only() {
        let target = audit_target(&json!({
            "realm": "meta",
            "identity": "beta",
            "memory_id": "mem-1",
            "title": "secret plan",
            "body": "the body",
            "labels": { "team": "ops" },
            "rule": { "id": "ops-rule", "subjects": ["a"] },
        }));
        assert_eq!(
            Value::Object(target.fields),
            json!({
                "realm": "meta",
                "identity": "beta",
                "memory_id": "mem-1",
                "rule_id": "ops-rule",
            })
        );
        let receipt = audit_receipt(&json!({
            "pending_id": "gate-pending-1",
            "decision": { "audit_token": "tok-1", "reason": "fine" },
            "summary": "text",
        }));
        assert_eq!(
            Value::Object(receipt.fields),
            json!({ "pending_id": "gate-pending-1", "audit_token": "tok-1" })
        );
        let actor = entry("meta/reset").actor;
        let refused = ConsoleAuditEntry::answered(
            actor.clone(),
            "meta/reset".to_string(),
            Identifiers::default(),
            &json!({ "error": { "code": -32040, "message": "no", "data": { "kind": "access_denied" } } }),
        );
        assert_eq!(refused.outcome, ConsoleAuditOutcome::Refused);
        assert_eq!(refused.code, Some(-32040));
        assert_eq!(refused.kind.as_deref(), Some("access_denied"));
        let failed = ConsoleAuditEntry::answered(
            actor,
            "meta/reset".to_string(),
            Identifiers::default(),
            &json!({ "error": { "code": -32603, "message": "store down" } }),
        );
        assert_eq!(failed.outcome, ConsoleAuditOutcome::Failed);
        assert!(failed.receipt.is_empty());
    }

    /// A durable decision write whose commit the approval store cannot
    /// confirm (`-32035`) may have changed something: its row says failed,
    /// not refused.
    #[test]
    fn an_unconfirmed_decision_commit_is_recorded_as_failed() {
        let code = i64::from(meerkat_contracts::ErrorCode::ApprovalCommitUnknown.jsonrpc_code());
        let unconfirmed = ConsoleAuditEntry::answered(
            entry("meta/decisions/withdraw").actor,
            "meta/decisions/withdraw".to_string(),
            Identifiers::default(),
            &json!({ "error": { "code": code, "message": "the decision's write may have committed" } }),
        );
        assert_eq!(unconfirmed.outcome, ConsoleAuditOutcome::Failed);
        assert_eq!(unconfirmed.code, Some(-32035));
    }

    /// A checked access edit carries its fields in its `checked_v1`
    /// envelope: the row keeps the identifiers there and the revision the
    /// edit expected, never the owner instance or the configuration.
    #[test]
    fn a_checked_access_edit_keeps_the_identifiers_of_its_envelope() {
        let target = audit_target(&json!({
            "checked_v1": {
                "owner_instance": "0123abcd",
                "expected_revision": 4,
                "rule": { "id": "ops-view", "subjects": ["svc:robot"] },
            }
        }));
        assert_eq!(
            Value::Object(target.fields),
            json!({ "expected_revision": 4, "rule_id": "ops-view" })
        );
        let target = audit_target(&json!({
            "checked_v1": {
                "owner_instance": "0123abcd",
                "expected_revision": 5,
                "name": "ops",
                "group": { "members": ["svc:robot"] },
            }
        }));
        assert_eq!(
            Value::Object(target.fields),
            json!({ "expected_revision": 5, "name": "ops" })
        );
    }

    /// A row keeps a bounded part of whatever a caller sends: at most 16
    /// `id` fields, no key longer than 64 bytes and no value longer than 256
    /// bytes, in a row of at most 4 KiB, and it says when it left anything
    /// out.
    #[tokio::test]
    async fn a_row_keeps_a_bounded_target_and_says_it_was_cut() {
        let mut params = Map::new();
        for n in 0..5_000 {
            params.insert(format!("note{n}_id"), json!("x".repeat(1_000)));
        }
        params.insert(format!("{}_id", "k".repeat(65_536)), json!("free text"));
        let store = Arc::new(InMemoryMetadataStore::new());
        let log = audit_log(&store, ConsoleAuditLimits::default());
        let row = log
            .append(
                ConsoleAuditEntry::answered(
                    entry("meta/reset").actor,
                    "meta/reset".to_string(),
                    audit_target(&Value::Object(params)),
                    &json!({ "result": { "accepted": true } }),
                ),
                now_ms(),
            )
            .await
            .expect("append");
        let encoded = serde_json::to_string(&row).expect("encode");
        assert!(
            encoded.len() <= 4096,
            "the row takes {} bytes",
            encoded.len()
        );
        let target = row.fields["target"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        assert!(
            target.keys().filter(|key| key.ends_with("_id")).count() <= 16,
            "the row keeps {} fields",
            target.len()
        );
        assert!(target.keys().all(|key| key.len() <= 64));
        assert!(
            target
                .values()
                .all(|value| value.as_str().is_none_or(|text| text.len() <= 256))
        );
        assert_eq!(row.fields["truncated"], json!(true));
    }

    fn listing_log(
        store: &Arc<test_support::ListingStore>,
        limits: ConsoleAuditLimits,
    ) -> ConsoleAuditLog {
        ConsoleAuditLog::over(
            Arc::clone(store) as Arc<dyn PersistentMetadataStore>,
            limits,
        )
        .expect("the store keeps realm documents")
    }

    #[tokio::test]
    async fn queued_decisions_share_page_writes_but_each_receive_their_own_audit_row() {
        use std::sync::atomic::Ordering;
        let store = Arc::new(test_support::ListingStore::default());
        let log = listing_log(&store, ConsoleAuditLimits::default());
        append_rows(&log, ROWS_PER_PAGE - 3, 100).await;
        let before = store.puts.load(Ordering::SeqCst);
        let blocked = log.changes.state.lock().await;
        let mut writes: Vec<_> = (0..17)
            .map(|n| Box::pin(log.append(entry("meta/gating/decide"), 101 + n)))
            .collect();
        tokio::task::yield_now().await;
        for task in &mut writes {
            assert!(futures::poll!(task.as_mut()).is_pending());
        }
        drop(blocked);
        let replied = futures::future::try_join_all(writes).await.unwrap();
        // Three slots in the first page, then fourteen in the next.
        assert_eq!(store.puts.load(Ordering::SeqCst) - before, 2);
        for (n, row) in replied.iter().enumerate() {
            assert_eq!(row.seq, ROWS_PER_PAGE - 2 + n as u64);
            assert_eq!(row.at_ms, 101 + n as u64);
        }
        let reopened = listing_log(&store, ConsoleAuditLimits::default());
        let page = reopened.page(Some(ROWS_PER_PAGE - 3), 50).await.unwrap();
        assert_eq!(page.records, replied);
    }

    #[tokio::test]
    async fn a_full_audit_queue_backpressures_the_next_writer_without_dropping_its_row() {
        let store = Arc::new(test_support::ListingStore::default());
        let log = listing_log(&store, ConsoleAuditLimits::default());
        let blocked = log.changes.state.lock().await;
        let mut jobs = Vec::new();
        for n in 0..(3 * ROWS_PER_PAGE + 7) {
            tokio::task::yield_now().await;
            let mut task = Box::pin(log.append(entry("meta/gating/decide"), 100 + n));
            assert!(futures::poll!(task.as_mut()).is_pending());
            jobs.push(task);
        }
        assert_eq!(blocked.waiting.len(), ROWS_PER_PAGE as usize);
        drop(blocked);
        let completed =
            tokio::time::timeout(Duration::from_secs(10), futures::future::try_join_all(jobs))
                .await
                .unwrap()
                .unwrap();
        for (i, row) in completed.iter().enumerate() {
            assert_eq!(row.at_ms, 100 + i as u64);
        }
        let page = log.page(None, 500).await.unwrap();
        assert_eq!(page.records.len(), completed.len());
        for (i, row) in page.records.iter().enumerate() {
            assert_eq!(row.seq, 1 + i as u64);
        }
        let mut ordered = completed;
        ordered.sort_unstable_by_key(|row| row.seq);
        assert_eq!(page.records, ordered);
    }

    #[tokio::test]
    async fn an_uncertain_audit_batch_is_never_reported_as_saved_or_numbered_twice() {
        use std::sync::atomic::Ordering;
        let store = Arc::new(test_support::ListingStore::default());
        let log = listing_log(&store, ConsoleAuditLimits::default());
        let blocked = log.changes.state.lock().await;
        let first = log.append(entry("meta/gating/decide"), 101);
        let second = log.append(entry("meta/gating/decide"), 102);
        tokio::pin!(first, second);
        assert!(futures::poll!(first.as_mut()).is_pending());
        assert!(futures::poll!(second.as_mut()).is_pending());
        // Tool calls have a separate queue and sequence.
        let tool = log
            .append_in(ConsoleAuditSet::ToolCalls, entry("tool"), 103)
            .await
            .unwrap();
        assert_eq!(tool.seq, 1);
        store.lose_next_receipt.store(true, Ordering::SeqCst);
        drop(blocked);
        let (a, b) = tokio::join!(first, second);
        assert!(a.is_err() && b.is_err());
        let next = log.append(entry("meta/gating/decide"), 104).await.unwrap();
        assert_eq!(next.seq, 3);
        let page = log.page(None, 10).await.unwrap();
        assert_eq!(
            page.records.iter().map(|r| r.at_ms).collect::<Vec<_>>(),
            [101, 102, 104]
        );
    }

    /// The age bound keeps pruning on a store that still lists the pages it
    /// removed, as a host store realm does in the process that removed them.
    #[tokio::test]
    async fn the_age_bound_holds_on_a_store_that_lists_removed_pages() {
        let store = Arc::new(test_support::ListingStore::default());
        let log = listing_log(
            &store,
            ConsoleAuditLimits::new(20_000, Duration::from_hours(24)),
        );
        let now = 100 * DAY_MS;
        append_rows(&log, ROWS_PER_PAGE, now - 10 * DAY_MS).await;
        // Closing the second page prunes the first.
        append_rows(&log, ROWS_PER_PAGE, now - 5 * DAY_MS).await;
        // Closing the third page prunes the second, past the first's key.
        append_rows(&log, ROWS_PER_PAGE, now - 2 * DAY_MS).await;

        let page = log.page(None, 500).await.expect("read");
        assert_eq!(page.oldest_available_seq, Some(2 * ROWS_PER_PAGE + 1));
        assert_eq!(page.latest_seq, 3 * ROWS_PER_PAGE);
    }

    /// The count bound removes each page once, on a store that still lists
    /// the pages it removed.
    #[tokio::test]
    async fn a_count_prune_removes_each_page_once() {
        let store = Arc::new(test_support::ListingStore::default());
        let log = listing_log(
            &store,
            ConsoleAuditLimits::new(ROWS_PER_PAGE, Duration::from_hours(365 * 24)),
        );
        append_rows(&log, 6 * ROWS_PER_PAGE, now_ms()).await;

        let removals = store.removals();
        assert_eq!(
            removals,
            (0..5)
                .map(|page| (page_key(page), 1))
                .collect::<std::collections::BTreeMap<_, _>>(),
            "pages 0 to 4 are removed, each once"
        );
        let page = log.page(None, 500).await.expect("read");
        assert_eq!(page.oldest_available_seq, Some(5 * ROWS_PER_PAGE + 1));
    }

    /// A caller's invented `_id` keys never push the member a change names
    /// out of its row, through the id cap or through the row bound.
    #[test]
    fn invented_ids_never_push_out_the_member_a_change_names() {
        let answer = json!({ "result": { "accepted": true } });
        // Sixteen invented keys that sort before `member_id` fill the id cap.
        let mut capped = Map::new();
        for n in 0..16 {
            capped.insert(format!("a{n:02}_id"), json!("x"));
        }
        capped.insert("member_id".to_string(), json!("alpha"));
        let capped = ConsoleAuditEntry::answered(
            entry("meta/retire_member").actor,
            "meta/retire_member".to_string(),
            audit_target(&Value::Object(capped)),
            &answer,
        );
        // Fifteen invented keys with long values fill the row bound, which
        // cuts the last key first.
        let mut cut = Map::new();
        for n in 0..15 {
            cut.insert(format!("a{n:02}_id"), json!("x".repeat(MAX_VALUE_BYTES)));
        }
        cut.insert("identity".to_string(), json!("alpha"));
        cut.insert("member_id".to_string(), json!("alpha"));
        let cut = ConsoleAuditEntry::answered(
            entry("meta/retire_member").actor,
            "meta/retire_member".to_string(),
            audit_target(&Value::Object(cut)),
            &answer,
        );
        assert_eq!(
            (
                capped.target.get("member_id").cloned(),
                cut.target.get("identity").cloned(),
                cut.target.get("member_id").cloned(),
            ),
            (
                Some(json!("alpha")),
                Some(json!("alpha")),
                Some(json!("alpha")),
            ),
            "capped keeps {:?}; cut keeps {:?}",
            capped.target.keys().collect::<Vec<_>>(),
            cut.target.keys().collect::<Vec<_>>()
        );
    }

    /// The fields a caller sends give way before the owner's receipt. A
    /// decide whose caller fills every named and member target field with a
    /// long value keeps the decision the owner answered with.
    #[test]
    fn caller_fields_never_push_out_the_owners_receipt() {
        let long = "x".repeat(MAX_VALUE_BYTES);
        let mut params = Map::new();
        for key in [
            "realm",
            "role",
            "principal",
            "name",
            "action",
            "operation",
            "enabled",
            "expected_revision",
            "identity",
            "agent_identity",
            "member_id",
            "agent_id",
            "rule_id",
        ] {
            params.insert(key.to_string(), json!(long));
        }
        params.insert("decision".to_string(), json!("approve"));
        params.insert(
            "pending_id".to_string(),
            json!("gate-pending-v2-0123456789abcdef-000001"),
        );
        let actor = ConsoleAuditActor {
            kind: "person",
            principal: Some("first.last@example-enterprise-domain.test".to_string()),
            issuer: Some(
                "https://login.example-identity-provider.test/0123456789abcdef/v2.0".to_string(),
            ),
            subject: Some("AAAAAAAAAAAAAAAAAAAAAI0123456789abcdefghijk".to_string()),
            assurance: Some(meerkat_core::ApprovalAssurance::PersonAuthenticated),
            mcp_token_id: None,
            login_scope_digest: Some(format!("sha256:{}", "0".repeat(64))),
        };
        let decided = ConsoleAuditEntry::answered(
            actor,
            "meta/gating/decide".to_string(),
            audit_target(&Value::Object(params)),
            &json!({ "result": {
                "pending_id": "gate-pending-v2-0123456789abcdef-000001",
                "action_id": "gate-action-v2-0123456789abcdef-000000",
            } }),
        );
        assert_eq!(
            (
                decided.receipt.get("pending_id").cloned(),
                decided.receipt.get("action_id").cloned(),
            ),
            (
                Some(json!("gate-pending-v2-0123456789abcdef-000001")),
                Some(json!("gate-action-v2-0123456789abcdef-000000")),
            ),
            "the receipt keeps {:?}; the target keeps {:?}",
            decided.receipt.keys().collect::<Vec<_>>(),
            decided.target.keys().collect::<Vec<_>>()
        );
    }

    /// Invented `_id` keys never push out a target id the owner's answer
    /// does not echo (`meta/cancel_flow` answers `{"accepted": true}`).
    #[test]
    fn invented_ids_never_push_out_the_run_a_change_names() {
        let mut params = Map::new();
        for n in 0..16 {
            params.insert(format!("a{n:02}_id"), json!("x"));
        }
        params.insert("run_id".to_string(), json!("run-1"));
        let cancelled = ConsoleAuditEntry::answered(
            entry("meta/cancel_flow").actor,
            "meta/cancel_flow".to_string(),
            audit_target(&Value::Object(params)),
            &json!({ "result": { "accepted": true } }),
        );
        assert_eq!(
            cancelled.target.get("run_id"),
            Some(&json!("run-1")),
            "the target keeps {:?}",
            cancelled.target.keys().collect::<Vec<_>>()
        );
    }
}

/// Test support: a metadata store that keeps realm documents and lists every
/// key it ever wrote, removed ones included, as a host store realm does in
/// the process that removed them. It counts the removals of each key, and
/// can hold every realm document write for a while.
#[cfg(test)]
pub(crate) mod test_support {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    use crate::runtime::{MetadataStoreError, PersistentMetadataStore, RecordRetention};

    #[derive(Default)]
    pub(crate) struct ListingStore {
        documents: Mutex<BTreeMap<String, String>>,
        listed: Mutex<BTreeSet<String>>,
        removals: Mutex<BTreeMap<String, usize>>,
        write_delay: Option<Duration>,
        pub(super) puts: std::sync::atomic::AtomicUsize,
        pub(super) lose_next_receipt: std::sync::atomic::AtomicBool,
    }

    impl ListingStore {
        /// A store whose every realm document write takes `delay`.
        pub(crate) fn holding_writes_for(delay: Duration) -> Self {
            Self {
                write_delay: Some(delay),
                ..Self::default()
            }
        }

        /// How often each key was removed.
        pub(crate) fn removals(&self) -> BTreeMap<String, usize> {
            self.removals
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    #[async_trait::async_trait]
    impl PersistentMetadataStore for ListingStore {
        async fn get_subscription_cursor(
            &self,
            _mob_id: &str,
        ) -> Result<Option<u64>, MetadataStoreError> {
            Ok(None)
        }
        async fn set_subscription_cursor(
            &self,
            _mob_id: &str,
            _cursor: u64,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn load_member_idle_retire_overrides(
            &self,
        ) -> Result<Vec<crate::MemberIdleRetireOverrideRecord>, MetadataStoreError> {
            Ok(Vec::new())
        }
        async fn set_member_idle_retire_override(
            &self,
            _record: &crate::MemberIdleRetireOverrideRecord,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn identity_tool_record(
            &self,
            _mob_id: &str,
            _identity: &str,
        ) -> Result<Option<crate::IdentityToolRecord>, MetadataStoreError> {
            Ok(None)
        }
        async fn set_identity_tool_record(
            &self,
            _record: &crate::IdentityToolRecord,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn load_identity_rotation_intents(
            &self,
            _mob_id: &str,
        ) -> Result<Vec<crate::IdentityRotationIntent>, MetadataStoreError> {
            Ok(Vec::new())
        }
        async fn set_identity_rotation_intent(
            &self,
            _intent: &crate::IdentityRotationIntent,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn clear_identity_rotation_intent(
            &self,
            _mob_id: &str,
            _identity: &str,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn lifecycle_projection_cursor(
            &self,
            _mob_id: &str,
        ) -> Result<Option<crate::LifecycleProjectionCursor>, MetadataStoreError> {
            Ok(None)
        }
        async fn set_lifecycle_projection_cursor(
            &self,
            _cursor: &crate::LifecycleProjectionCursor,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn lifecycle_effect_intent(
            &self,
            _mob_id: &str,
            _key: &crate::LifecycleIntentKey,
        ) -> Result<Option<crate::LifecycleEffectIntent>, MetadataStoreError> {
            Ok(None)
        }
        async fn set_lifecycle_effect_intent(
            &self,
            _intent: &crate::LifecycleEffectIntent,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn clear_lifecycle_effect_intent(
            &self,
            _mob_id: &str,
            _key: &crate::LifecycleIntentKey,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn lifecycle_effect_intents(
            &self,
            _mob_id: &str,
        ) -> Result<Vec<crate::LifecycleEffectIntent>, MetadataStoreError> {
            Ok(Vec::new())
        }
        async fn record_lifecycle_effect_failure(
            &self,
            _failure: &crate::LifecycleEffectFailure,
        ) -> Result<(), MetadataStoreError> {
            Ok(())
        }
        async fn lifecycle_effect_failures(
            &self,
            _mob_id: &str,
            _skip: usize,
            _limit: usize,
        ) -> Result<Vec<crate::LifecycleEffectFailure>, MetadataStoreError> {
            Ok(Vec::new())
        }
        async fn prune_lifecycle_effect_failures(
            &self,
            _mob_id: &str,
            _keep: usize,
        ) -> Result<usize, MetadataStoreError> {
            Ok(0)
        }
        fn realm_document_retention(&self) -> Option<RecordRetention> {
            Some(RecordRetention::Durable)
        }
        async fn realm_document(&self, key: &str) -> Result<Option<String>, MetadataStoreError> {
            Ok(self
                .documents
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(key)
                .cloned())
        }
        async fn set_realm_document(
            &self,
            key: &str,
            document: Option<&str>,
        ) -> Result<(), MetadataStoreError> {
            if let Some(delay) = self.write_delay {
                tokio::time::sleep(delay).await;
            }
            let mut documents = self
                .documents
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match document {
                Some(document) => {
                    self.puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    documents.insert(key.to_string(), document.to_string());
                    self.listed
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(key.to_string());
                }
                None => {
                    documents.remove(key);
                    *self
                        .removals
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .entry(key.to_string())
                        .or_default() += 1;
                }
            }
            if self
                .lose_next_receipt
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(MetadataStoreError::Io("test: no receipt".into()));
            }
            Ok(())
        }
        async fn realm_document_keys(
            &self,
            prefix: &str,
        ) -> Result<Vec<String>, MetadataStoreError> {
            Ok(self
                .listed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|key| key.starts_with(prefix))
                .cloned()
                .collect())
        }
        /// This store has no release of a mob's records, and says so: the
        /// rows of a host whose store cannot release use it.
        async fn release_mob_records(
            &self,
            _mob_id: &str,
        ) -> Result<crate::runtime::MobRecordsRelease, MetadataStoreError> {
            Ok(crate::runtime::MobRecordsRelease::NotReleased)
        }
    }
}
