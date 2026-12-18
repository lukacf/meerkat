//! Document backends must atomically replace one value. Consume the same
//! changed rows as SQLite, retaining the JSON of unchanged entries. Only
//! the current ledger and bounded audit are cached. A new owner or a
//! failed write rebuilds all entries from the book.
use super::rows::Delta;
use super::{BTreeMap, LegacyEnd, Serialize, VecDeque};
use serde::Serializer;
use serde_json::value::{RawValue, to_raw_value};

#[derive(Serialize)]
#[serde(transparent)]
struct EncodedChain {
    #[serde(skip)]
    position: u64,
    value: Box<RawValue>,
}

fn in_order<S: Serializer, T: Serialize>(
    rows: &BTreeMap<u64, T>,
    out: S,
) -> Result<S::Ok, S::Error> {
    out.collect_seq(rows.values())
}

#[derive(Default, Serialize)]
struct Protocol {
    chains: BTreeMap<String, EncodedChain>,
    #[serde(serialize_with = "in_order")]
    recent: BTreeMap<u64, String>,
    imported_ends: BTreeMap<String, LegacyEnd>,
}

/// Fields and order match the public v3 snapshot exactly.
#[derive(Default, Serialize)]
pub(crate) struct Encoder {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_epoch: Option<String>,
    next_sequence: u64,
    #[serde(serialize_with = "in_order")]
    pending: BTreeMap<u64, Box<RawValue>>,
    audit: VecDeque<Box<RawValue>>,
    protocol: Protocol,
}

impl Encoder {
    pub(crate) fn encode(&mut self, delta: Delta) -> serde_json::Result<String> {
        if let Some(imports) = delta.imports {
            *self = Self::default();
            self.protocol.imported_ends = imports;
        }
        self.version = 3;
        self.owner_epoch = delta.head.owner_epoch;
        self.next_sequence = delta.head.next_sequence;
        for (id, row) in delta.actions {
            if let Some(old) = self.protocol.chains.remove(&id) {
                self.pending.remove(&old.position);
                self.protocol.recent.remove(&old.position);
            }
            let Some(row) = row else { continue };
            if let Some(entry) = row.pending {
                self.pending.insert(row.position, to_raw_value(&entry)?);
            } else if row.chain.recent() {
                self.protocol.recent.insert(row.position, id.clone());
            }
            self.protocol.chains.insert(
                id,
                EncodedChain {
                    position: row.position,
                    value: to_raw_value(&row.chain)?,
                },
            );
        }
        for entry in delta.audit {
            self.audit.push_back(to_raw_value(&entry)?);
            if self.audit.len() > super::GATING_AUDIT_MAX_RETAINED {
                self.audit.pop_front();
            }
        }
        serde_json::to_string(self)
    }
}
