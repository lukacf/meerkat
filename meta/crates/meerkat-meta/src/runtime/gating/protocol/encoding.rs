//! One derived row cache per serialized writer. The typed snapshot is the
//! sole input. Reuse a JSON row only on full value equality, never merely a
//! matching key. Rebuilding each index drops retired rows at every write.
//! The result must be byte-identical to the public snapshot serializer.
use super::*;
use serde_json::value::{RawValue, to_raw_value};
use std::collections::HashMap;

type Rows<T> = HashMap<String, (T, Box<RawValue>)>;

fn refresh<'s, T: Eq + Serialize + Clone + 's>(
    cache: &mut Rows<T>,
    rows: impl Iterator<Item = (&'s str, &'s T)>,
) -> serde_json::Result<()> {
    let mut next = HashMap::with_capacity(rows.size_hint().0);
    for (key, row) in rows {
        if let Some((id, cached)) = cache.remove_entry(key)
            && &cached.0 == row
        {
            next.insert(id, cached);
        } else {
            next.insert(key.to_owned(), (row.clone(), to_raw_value(row)?));
        }
    }
    *cache = next;
    Ok(())
}

#[derive(Default)]
pub(crate) struct Encoder {
    pending: Rows<GatingPendingEntry>,
    audit: Rows<GatingAuditEntry>,
    chains: Rows<Chain>,
}

#[derive(Serialize)]
struct Document<'a> {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_epoch: &'a Option<String>,
    next_sequence: u64,
    pending: Vec<&'a RawValue>,
    audit: Vec<&'a RawValue>,
    protocol: CompactLedger<'a>,
}

#[derive(Serialize)]
struct CompactLedger<'a> {
    chains: BTreeMap<&'a str, &'a RawValue>,
    recent: &'a VecDeque<String>,
    imported_ends: &'a BTreeMap<String, LegacyEnd>,
}

impl Encoder {
    pub(crate) fn encode(&mut self, snapshot: &GatingStateSnapshot) -> serde_json::Result<String> {
        let GatingStateSnapshot {
            version,
            owner_epoch,
            next_sequence,
            pending,
            audit,
            protocol,
        } = snapshot;
        let Some(Ledger {
            chains,
            recent,
            imported_ends,
        }) = protocol
        else {
            return serde_json::to_string(snapshot);
        };
        refresh(
            &mut self.pending,
            pending.iter().map(|e| (e.pending_id.as_str(), e)),
        )?;
        refresh(
            &mut self.audit,
            audit.iter().map(|e| (e.audit_id.as_str(), e)),
        )?;
        refresh(
            &mut self.chains,
            chains.iter().map(|(key, row)| (key.as_str(), row)),
        )?;
        let wire = Document {
            version: *version,
            owner_epoch,
            next_sequence: *next_sequence,
            pending: pending
                .iter()
                .map(|row| self.pending[&row.pending_id].1.as_ref())
                .collect(),
            audit: audit
                .iter()
                .map(|row| self.audit[&row.audit_id].1.as_ref())
                .collect(),
            protocol: CompactLedger {
                chains: self
                    .chains
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.1.as_ref()))
                    .collect(),
                recent,
                imported_ends,
            },
        };
        serde_json::to_string(&wire)
    }
}
