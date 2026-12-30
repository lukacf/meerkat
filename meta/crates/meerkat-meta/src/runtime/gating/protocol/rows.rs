//! An incremental projection of the public v3 snapshot for both SQLite
//! and document stores. The book still owns every transition. Positions
//! preserve insertion order even when two timestamps tie or a late notice
//! changes an older row. They carry no authority over a request.
//!
//! The writer serializes capture and commit. A failed or abandoned capture
//! cannot advance the committed revision. The next capture sees the mismatch
//! and replaces all rows, including any edits made during the failed write.
use super::*;

#[derive(Default, Debug)]
pub(crate) struct Edits(Option<Tracking>);

#[derive(Debug, Default)]
struct Tracking {
    // None while adopting a SQLite head from an earlier owner. The
    // first commit must still exchange that head for our own epoch.
    staged: Option<u64>,
    next_position: u64,
    positions: BTreeMap<String, u64>,
    touched: BTreeSet<String>,
    last_audit: Option<String>,
    audit_count: u64,
}

impl Tracking {
    fn append(&mut self, action: &str) {
        self.next_position = self.next_position.saturating_add(1);
        self.positions.insert(action.to_owned(), self.next_position);
    }
}

impl Edits {
    pub(super) fn changed(&mut self, action: &str) {
        if let Some(rows) = &mut self.0 {
            rows.touched.insert(action.to_owned());
            // Includes tombstones. A long burst or stalled disk must not
            // turn the cache into an unbounded change log.
            if rows.touched.len() > 2 * (GATING_PENDING_MAX_RETAINED + CLOSED_LIMIT) {
                self.0 = None;
            }
        }
    }

    pub(super) fn appended(&mut self, action: &str) {
        self.changed(action);
        if let Some(rows) = &mut self.0 {
            if rows.next_position == u64::MAX {
                self.0 = None;
            } else {
                rows.append(action);
            }
        }
    }

    pub(super) fn removed(&mut self, action: &str) {
        self.changed(action);
        if let Some(rows) = &mut self.0 {
            rows.positions.remove(action);
        }
    }
}

/// The head is replaced in the same transaction as these rows. Its owner
/// epoch and revision distinguish successive writes, including changes
/// that do not allocate a new approval ID.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Head {
    pub(super) owner_epoch: Option<String>,
    revision: u64,
    pub(super) next_sequence: u64,
    actions: usize,
    imports: usize,
    audit_count: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Action {
    pub(super) position: u64,
    pub(super) chain: Chain,
    pub(super) pending: Option<GatingPendingEntry>,
}

pub(crate) struct Delta {
    pub(super) head: Head,
    pub(super) imports: Option<BTreeMap<String, LegacyEnd>>,
    pub(super) actions: Vec<(String, Option<Action>)>,
    pub(super) audit: Vec<GatingAuditEntry>,
}

impl Book {
    pub(crate) fn changed_rows(
        &mut self,
        prior: Option<u64>,
        revision: u64,
        owner_epoch: Option<String>,
        next_sequence: u64,
        audit: &[GatingAuditEntry],
    ) -> Delta {
        let replace = self
            .edits
            .0
            .as_ref()
            .is_none_or(|t| t.staged != prior || t.audit_count > u64::MAX - AUDIT_ROWS);
        if replace {
            let mut rows = Tracking::default();
            for row in self.ordered() {
                rows.append(&row.action_id);
            }
            for id in &self.ledger.recent {
                rows.append(id);
            }
            rows.touched.extend(self.ledger.chains.keys().cloned());
            self.edits.0 = Some(rows);
        }
        let rows = self.edits.0.get_or_insert_with(Tracking::default);
        rows.staged = Some(revision);
        let actions = std::mem::take(&mut rows.touched)
            .into_iter()
            .map(|id| {
                let row = self.ledger.chains.get(&id).map(|chain| Action {
                    position: rows.positions.get(&id).copied().unwrap_or_default(),
                    pending: chain
                        .hops
                        .last()
                        .and_then(|key| self.pending.get(key))
                        .cloned(),
                    chain: chain.clone(),
                });
                (id, row)
            })
            .collect();
        // The audit only appends and trims from the front. On a gap the
        // retained tail fills every slot, replacing the previous tail.
        let start = rows
            .last_audit
            .as_ref()
            .and_then(|last| audit.iter().rposition(|entry| &entry.audit_id == last))
            .map_or(0, |idx| idx + 1);
        rows.last_audit = audit.last().map(|e| e.audit_id.clone());
        let added = audit[start..].to_vec();
        rows.audit_count = rows.audit_count.saturating_add(added.len() as u64);
        Delta {
            head: Head {
                owner_epoch,
                revision,
                next_sequence,
                actions: self.ledger.chains.len(),
                imports: self.ledger.imported_ends.len(),
                audit_count: rows.audit_count,
            },
            imports: replace.then(|| self.ledger.imported_ends.clone()),
            actions,
            audit: added,
        }
    }
}

pub(crate) struct Patch {
    pub(crate) replace: bool,
    pub(crate) head: String,
    pub(crate) entries: Vec<(String, Option<String>)>,
}

// This is a private SQLite storage version. A realm document read, a
// backup through the document API and a non-SQLite store all use v3.
pub(crate) const PREFIX: &str = "meerkat-approval-rows/v1\n";
const AUDIT_ROWS: u64 = GATING_AUDIT_MAX_RETAINED as u64;

impl Delta {
    pub(crate) fn encode(self) -> serde_json::Result<Patch> {
        let mut entries = Vec::with_capacity(self.actions.len() + self.audit.len() + 1);
        let replace = self.imports.is_some();
        if let Some(imports) = self.imports {
            entries.push(("imports".to_owned(), Some(serde_json::to_string(&imports)?)));
        }
        for (action, row) in self.actions {
            entries.push((
                format!("chain/{action}"),
                row.as_ref().map(serde_json::to_string).transpose()?,
            ));
        }
        let offset = self.head.audit_count - self.audit.len() as u64;
        for (i, entry) in self.audit.into_iter().enumerate() {
            let n = offset + i as u64;
            entries.push((
                format!("audit/{}", n % AUDIT_ROWS),
                Some(serde_json::to_string(&(n, entry))?),
            ));
        }
        Ok(Patch {
            replace,
            head: format!("{PREFIX}{}", serde_json::to_string(&self.head)?),
            entries,
        })
    }
}

pub(crate) fn assemble(
    header: &str,
    parts: Vec<(String, String)>,
) -> Result<(GatingStateSnapshot, Edits), &'static str> {
    let head: Head = serde_json::from_str(header).map_err(|_| "unreadable approval header")?;
    // Restore the private order and circular cursor from the exact
    // same read as the snapshot. Reconstructing positions from list
    // offsets would reuse ordinals after a deletion or escalation.
    let mut tracking = Tracking {
        audit_count: head.audit_count,
        ..Tracking::default()
    };
    let mut ledger = Ledger::default();
    let mut imports = None;
    let mut pending = BTreeMap::new();
    let mut recent = BTreeMap::new();
    let mut audit = BTreeMap::<u64, GatingAuditEntry>::new();
    let first = head.audit_count.saturating_sub(AUDIT_ROWS);
    for (key, value) in parts {
        if key == "imports" && imports.is_none() {
            imports =
                Some(serde_json::from_str(&value).map_err(|_| "unreadable approval imports")?);
        } else if let Some(id) = key.strip_prefix("chain/") {
            let Action {
                position,
                chain,
                pending: entry,
            } = serde_json::from_str(&value).map_err(|_| "unreadable approval action")?;
            if let Some(entry) = entry {
                if entry.action_id != id
                    || position == 0
                    || pending.insert(position, entry).is_some()
                {
                    return Err("inconsistent pending approval position");
                }
            } else if chain.recent()
                && (position == 0 || recent.insert(position, id.to_owned()).is_some())
            {
                return Err("inconsistent retained approval position");
            }
            tracking.next_position = tracking.next_position.max(position);
            tracking.positions.insert(id.to_owned(), position);
            if ledger.chains.insert(id.to_owned(), chain).is_some() {
                return Err("duplicate approval row");
            }
        } else if let Some(slot) = key.strip_prefix("audit/") {
            let (n, entry): (u64, GatingAuditEntry) =
                serde_json::from_str(&value).map_err(|_| "unreadable approval event")?;
            if !(first..head.audit_count).contains(&n)
                || slot != (n % AUDIT_ROWS).to_string()
                || audit.insert(n, entry).is_some()
            {
                return Err("inconsistent approval audit position");
            }
        } else {
            return Err("unrecognized approval row");
        }
    }
    ledger.imported_ends = imports.ok_or("missing approval imports")?;
    if ledger.imported_ends.len() != head.imports
        || ledger.chains.len() != head.actions
        || audit.len() as u64 != head.audit_count - first
    {
        return Err("incomplete approval rows");
    }
    ledger.recent = recent.into_values().collect();
    tracking.last_audit = audit
        .last_key_value()
        .map(|(_, event)| event.audit_id.clone());
    let snapshot = GatingStateSnapshot {
        version: 3,
        protocol: Some(ledger),
        owner_epoch: head.owner_epoch,
        next_sequence: head.next_sequence,
        pending: pending.into_values().collect(),
        audit: audit.into_values().collect(),
    };
    Ok((snapshot, Edits(Some(tracking))))
}
