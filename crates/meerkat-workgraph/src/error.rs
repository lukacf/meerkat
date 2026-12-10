use crate::types::{WorkAttentionBindingId, WorkItemId, WorkNamespace};

#[derive(Debug, thiserror::Error)]
pub enum WorkGraphError {
    #[error("work item {id} not found in realm '{realm_id}' namespace '{namespace}'")]
    NotFound {
        realm_id: String,
        namespace: WorkNamespace,
        id: WorkItemId,
    },
    #[error(
        "work attention binding {binding_id} not found in realm '{realm_id}' namespace '{namespace}'"
    )]
    AttentionNotFound {
        realm_id: String,
        namespace: WorkNamespace,
        binding_id: WorkAttentionBindingId,
    },
    #[error("stale work item revision for {id}: expected {expected}, actual {actual}")]
    StaleRevision {
        id: WorkItemId,
        expected: u64,
        actual: u64,
    },
    #[error("conflicting work graph mutation: {0}")]
    Conflict(String),
    #[error("invalid work graph transition: {0}")]
    InvalidTransition(String),
    #[error("invalid work graph input: {0}")]
    InvalidInput(String),
    #[error("work graph timestamp `{field}` cannot be represented as unsigned millis: {millis}")]
    InvalidTimestampMillis { field: &'static str, millis: i64 },
    #[error("work graph store error: {0}")]
    Store(String),
    #[error(
        "work graph backend '{backend}' contains pre-namespace rows in {tables:?}; store open requires an explicit default-namespace assignment"
    )]
    NamespaceAssignmentRequired {
        backend: String,
        tables: Vec<String>,
    },
    #[error("work graph backend '{0}' does not support this operation")]
    UnsupportedBackend(String),
    #[error(
        "attention target {owner_key} names a member of mob '{mob_id}', whose members resolve attention only in realm '{required_realm_id}'; the binding was requested in realm '{realm_id}' and would never reach the member"
    )]
    AttentionTargetRealmMismatch {
        owner_key: String,
        mob_id: String,
        required_realm_id: String,
        realm_id: String,
    },
    /// The existing backing store could not be opened for an operation. This
    /// must not be interpreted as an absent item or permission to repeat a
    /// mutation. SQLite keeps host paths and open diagnostics in tracing;
    /// the public backend label is `sqlite`.
    #[error("work graph backing store '{backend}' is unavailable: {reason}")]
    BackingStoreUnavailable { backend: String, reason: String },
    /// `WorkGraphLifecycleMachine` refused a create whose admission identity
    /// is half present: an admission key without a request digest, or the
    /// reverse. Nothing was created. The flags say which half was supplied.
    #[error(
        "work item admission identity is half present (admission key present: {admission_key_present}, request digest present: {request_digest_present}); both or neither are required"
    )]
    UnpairedAdmissionIdentity {
        admission_key_present: bool,
        request_digest_present: bool,
    },
    /// The backing store is stamped with the current workgraph schema
    /// version, but its workgraph catalog is not that schema (for example a
    /// file written by an unreleased build that reused the version number for
    /// different tables). Objects are named `kind:name`. The store is refused,
    /// never treated as current; recreate or restore the file.
    #[error(
        "work graph store is stamped schema version {version} but is not that schema: missing {missing_objects:?}, unexpected {unexpected_objects:?}, changed {changed_objects:?}"
    )]
    SchemaMismatch {
        version: i64,
        missing_objects: Vec<String>,
        unexpected_objects: Vec<String>,
        changed_objects: Vec<String>,
    },
    /// An item write that carries a mark for the attention weighing ledger
    /// was valid and was NOT made: what the write owes the ledger could not
    /// be told or recorded (a weighing record of the item, its binding or
    /// the ledger's head does not read). Nothing was committed: no item, no
    /// move, no mark. The operation may be asked again later through the
    /// same entry; a write that drops the mark is no way around it.
    ///
    /// As [`crate::WorkGraphService`] answers it, the error names a binding
    /// only to its own caller: `binding_id` is the binding whose record or
    /// body did not read where that binding is the bound caller's own, and
    /// `None` otherwise (and when the ledger's head is what does not
    /// read). `detail` is one fixed sentence and decides nothing; what the
    /// store said is written to the host's log. A store's own answer
    /// (`AttentionMarkedWriteError`, converted by `From`) carries the
    /// store's binding and text as they are.
    ///
    /// The same answer, with `binding_id` `None`, is given to any write that
    /// appends an event through a store object that was built for a host
    /// that opted in to the ledger and holds no continuity witness, over a
    /// file that holds a ledger: only a witness holder's write is accounted
    /// for by the ledger, so that write would pass it. Nothing was committed
    /// there either; the write is made through the host that holds the
    /// witness. Its `detail` is a fixed sentence of its own that says so; it
    /// names no binding, and the service answers it as it is.
    #[error(
        "the item write was not made: its part in the attention weighing ledger could not be recorded (binding {binding_id:?}): {detail}"
    )]
    AttentionMarkNotMade {
        binding_id: Option<String>,
        detail: String,
    },
    /// The commit call of an item write that carries a mark for the
    /// attention weighing ledger failed, and whether the write was
    /// committed is NOT known: the call can fail after the transaction
    /// became durable as well as before. The write and its part in the
    /// ledger went the same way. Read the item again before asking again:
    /// a caller neither reports the write as not made nor makes it again
    /// on this answer. `detail` is the storage engine's text, for a log.
    #[error(
        "the commit call of the item write failed and whether the write was committed is not known; read the item again: {detail}"
    )]
    CommitNotKnown { detail: String },
}

impl WorkGraphError {
    pub fn not_found(realm_id: String, namespace: WorkNamespace, id: WorkItemId) -> Self {
        Self::NotFound {
            realm_id,
            namespace,
            id,
        }
    }

    pub fn attention_not_found(
        realm_id: String,
        namespace: WorkNamespace,
        binding_id: WorkAttentionBindingId,
    ) -> Self {
        Self::AttentionNotFound {
            realm_id,
            namespace,
            binding_id,
        }
    }
}
