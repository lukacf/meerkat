//! Session documents kept as segments: what a host that declares
//! [`SessionDocumentLayout::Segmented`] gets in place of one value per
//! document.
//!
//! The in-memory store keeps a runtime's committed document and its run's
//! candidate as whole values, and a call's export names each of them whole
//! (the entries `ss` and `wptb`, see `journal_image`). Written that way, a
//! save sends the host the whole document again, however little it changed.
//! Under the segmented layout this module rewrites the export before it
//! reaches the journal, and the loaded body before it reaches the importer:
//!
//! - A document is cut into **segments** at points its own content decides
//!   ([`next_cut`]): the same text is cut the same way wherever it sits, so
//!   text that moved (the part of a document that follows an appended
//!   message) is found again.
//! - Each segment is a row entry of the runtime's scope under its SHA-256,
//!   `sg/<digest>`. It is written once, however many documents name it (a
//!   run's candidate and the committed document share nearly all of theirs),
//!   and removed in the batch after which none does.
//! - The document's own entry becomes a **manifest** (`ssm` for the committed
//!   document, `wptm` for the candidate): the document's length and its
//!   segments in order ([`Manifest`]).
//!
//! A save therefore appends the segments the scope does not hold yet and the
//! manifest, in the call's one batch, with everything else the call changed.
//! A load reads the scope's rows as ever, verifies every segment against its
//! digest, puts each document together again and hands the importer the
//! whole values it knows.
//!
//! # What is written, and when
//!
//! The layout decides only what a save writes. A body is read in either form
//! whatever the host declares, and nothing is rewritten by an open or a
//! read: each document takes the declared form when it is next saved, and a
//! document that goes back to the whole form takes its segments with it. A
//! checkpoint of the scope's journal writes every entry, so it writes both
//! documents in the declared form as well.
//! With nothing declared, and no manifest in the scope, a call's changes pass
//! through untouched.
//!
//! A session that no turn saves again (an archived one, a retired or
//! destroyed member's) keeps the form it has. For a host that withdrew the
//! declaration, the runtime store saves every such document whole at once
//! (`SpiRuntimeStore::save_session_documents_whole`): it finds the scopes
//! that hold an entry of this layout ([`is_segment_entry`],
//! [`SegmentedDocuments::held_in`]) and commits each one's full image as a
//! checkpoint, through [`SegmentedDocuments::export_image`] like any other.
//!
//! # Limits
//!
//! - The segments are ordinary row entries: a superseded one stays in the
//!   scope's rows until the journal's next checkpoint
//!   ([`super::realm::CHECKPOINT_FACTOR`]), and a checkpoint writes every
//!   live one again. A load can therefore read several times the document.
//! - The manifest is written whole at every save of its document: 36 bytes
//!   per segment, about one and a half thousandths of the document.
//! - A release that does not know the segmented form refuses the runtime:
//!   its importer names the entry group it does not know. That refusal
//!   poisons the runtime's scope in such a release, or fails its open when
//!   recovery must act on the runtime.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;
use std::sync::{Arc, Mutex as StdMutex, Weak};

use meerkat_core::host_store::SessionDocumentLayout;

use super::SpiError;
use super::codec;
use super::realm::{INLINE_VALUE_LIMIT, SHARED_STAMP_MIN, ScopeState};
use crate::store::memory::journal_image::ScopeExport;

/// The committed document, whole.
const SESSION_WHOLE: &str = "ss";
/// The run's candidate document, whole.
const CANDIDATE_WHOLE: &str = "wptb";
/// The committed document's manifest.
const SESSION_MANIFEST: &str = "ssm";
/// The candidate document's manifest.
const CANDIDATE_MANIFEST: &str = "wptm";
/// The entry group of the segments: `sg/<digest>`.
const SEGMENT_GROUP: &str = "sg";

/// The magic and format of a manifest.
const MANIFEST_MAGIC: &[u8; 4] = b"MKD1";
/// Bytes a manifest spends before its segments: the magic, the document's
/// length and the segment count.
const MANIFEST_HEADER_BYTES: usize = MANIFEST_MAGIC.len() + 8 + 4;
/// Bytes a manifest spends per segment: its length and its digest.
const MANIFEST_SEGMENT_BYTES: usize = 4 + 32;

/// A segment is at least this long, unless it ends its document.
const SEGMENT_MIN: usize = 8 * 1024;
/// A segment is at most this long.
const SEGMENT_MAX: usize = 60 * 1024;
/// A segment ends after the first byte, from [`SEGMENT_MIN`] on, at which the
/// top bits of the rolling hash are all zero: one byte in 2^14, so a segment
/// is about 24 KiB.
const CUT_BITS: u32 = 14;
/// The bytes the rolling hash covers (it shifts one bit per byte).
const HASH_WINDOW: usize = 64;

// A segment is always an inline row entry, never a chunk of its own, and
// stays below the size from which the journal keeps a committed value's
// allocation: the journal never holds a second copy of a resident document.
const _: () = assert!(SEGMENT_MAX < SHARED_STAMP_MIN && SHARED_STAMP_MIN <= INLINE_VALUE_LIMIT);
const _: () = assert!(HASH_WINDOW <= SEGMENT_MIN && SEGMENT_MIN < SEGMENT_MAX);
const _: () = assert!(SEGMENT_MAX <= u32::MAX as usize);

/// One value per byte for the rolling hash, from a fixed generator. The
/// values decide where segments end and nothing else: a document cut with
/// other values reads back the same. A static, not a constant: a constant
/// array is copied at every use.
static GEAR: [u64; 256] = gear();

const fn gear() -> [u64; 256] {
    let mut table = [0_u64; 256];
    let mut state = 0x243F_6A88_85A3_08D3_u64;
    let mut index = 0;
    while index < table.len() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        table[index] = mixed ^ (mixed >> 31);
        index += 1;
    }
    table
}

/// The length of the segment `bytes` starts with: the first point from
/// [`SEGMENT_MIN`] on where the rolling hash of the bytes before it says so,
/// or [`SEGMENT_MAX`], or all of `bytes` when they are few. The answer
/// depends only on the bytes of the segment itself, apart from where `bytes`
/// ends.
fn next_cut(bytes: &[u8]) -> usize {
    if bytes.len() <= SEGMENT_MIN {
        return bytes.len();
    }
    let end = bytes.len().min(SEGMENT_MAX);
    let mut hash = 0_u64;
    for (index, byte) in bytes
        .iter()
        .enumerate()
        .take(end)
        .skip(SEGMENT_MIN - HASH_WINDOW)
    {
        hash = (hash << 1).wrapping_add(GEAR[usize::from(*byte)]);
        let len = index + 1;
        if len >= SEGMENT_MIN && hash >> (u64::BITS - CUT_BITS) == 0 {
            return len;
        }
    }
    end
}

/// How many bytes `a` and `b` start with in common. Whole blocks are
/// compared as memory; the block that differs is halved.
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    const BLOCK: usize = 64 * 1024;
    let limit = a.len().min(b.len());
    let same = |from: usize, len: usize| a.get(from..from + len) == b.get(from..from + len);
    let mut matched = 0;
    while matched + BLOCK <= limit && same(matched, BLOCK) {
        matched += BLOCK;
    }
    let mut span = (limit - matched).min(BLOCK);
    while span > 1 {
        let half = span / 2;
        if same(matched, half) {
            matched += half;
            span -= half;
        } else {
            span = half;
        }
    }
    if span == 1 && same(matched, 1) {
        matched += 1;
    }
    matched
}

/// One segment of a document: its digest and its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SegmentRef {
    digest: [u8; 32],
    len: u32,
}

impl SegmentRef {
    fn len(&self) -> usize {
        self.len as usize
    }
}

/// A document as its segments, in order.
#[derive(Debug)]
struct Manifest {
    /// The document's length.
    len: u64,
    segments: Vec<SegmentRef>,
    /// The allocation of the document this manifest was cut from, or put
    /// together into. It keeps no document alive: it tells whether a value
    /// is that same allocation, and reaches the bytes while the in-memory
    /// store still holds them.
    source: Weak<Vec<u8>>,
}

impl Manifest {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            MANIFEST_HEADER_BYTES + self.segments.len() * MANIFEST_SEGMENT_BYTES,
        );
        out.extend_from_slice(MANIFEST_MAGIC);
        out.extend_from_slice(&self.len.to_le_bytes());
        // A document's segments are counted in a u32: each is at least one
        // byte of a document Core holds in memory.
        out.extend_from_slice(&(self.segments.len() as u32).to_le_bytes());
        for segment in &self.segments {
            out.extend_from_slice(&segment.len.to_le_bytes());
            out.extend_from_slice(&segment.digest);
        }
        out
    }

    /// Decode a manifest. Refuses another format, a count that does not
    /// match the bytes, an empty segment, and segment lengths that do not
    /// add up to the document's length.
    fn decode(bytes: &[u8]) -> Result<Self, SpiError> {
        let corrupt = |what: &str| SpiError::Corrupt(format!("session document manifest: {what}"));
        let (magic, rest) = bytes
            .split_at_checked(MANIFEST_MAGIC.len())
            .ok_or_else(|| corrupt("it ends early"))?;
        if magic != MANIFEST_MAGIC {
            return Err(corrupt("its format is not one this build reads"));
        }
        let (len, rest) = rest
            .split_first_chunk::<8>()
            .ok_or_else(|| corrupt("it ends early"))?;
        let (count, rest) = rest
            .split_first_chunk::<4>()
            .ok_or_else(|| corrupt("it ends early"))?;
        let len = u64::from_le_bytes(*len);
        let count = u32::from_le_bytes(*count) as usize;
        if rest.len() != count.saturating_mul(MANIFEST_SEGMENT_BYTES) {
            return Err(corrupt("its length does not match its segment count"));
        }
        let mut segments = Vec::with_capacity(count);
        let mut total = 0_u64;
        for entry in rest.chunks_exact(MANIFEST_SEGMENT_BYTES) {
            let (segment_len, digest) = entry
                .split_first_chunk::<4>()
                .ok_or_else(|| corrupt("a segment ends early"))?;
            let segment_len = u32::from_le_bytes(*segment_len);
            if segment_len == 0 {
                return Err(corrupt("it names an empty segment"));
            }
            let digest: [u8; 32] = digest
                .try_into()
                .map_err(|_| corrupt("a digest is not 32 bytes"))?;
            total = total.saturating_add(u64::from(segment_len));
            segments.push(SegmentRef {
                digest,
                len: segment_len,
            });
        }
        if total != len {
            return Err(corrupt(
                "its segments do not add up to the document's length",
            ));
        }
        Ok(Self {
            len,
            segments,
            source: Weak::new(),
        })
    }

    /// Whether this manifest was cut from, or put together into, exactly the
    /// allocation `document`. A manifest holds its source weakly, so the
    /// address is never another allocation's while the manifest lives.
    fn is_of(&self, document: &Arc<Vec<u8>>) -> bool {
        std::ptr::eq(Weak::as_ptr(&self.source), Arc::as_ptr(document))
    }

    /// The document, put together from `held` (the scope's segments by
    /// digest). Every segment is checked against its length and its digest
    /// before any byte is copied: a segment the scope does not hold, or one
    /// that differs, refuses the whole document.
    fn assemble(&self, held: &HashMap<[u8; 32], Arc<Vec<u8>>>) -> Result<Vec<u8>, SpiError> {
        let mut parts = Vec::with_capacity(self.segments.len());
        let mut total = 0_usize;
        for segment in &self.segments {
            let bytes = held.get(&segment.digest).ok_or_else(|| {
                SpiError::Corrupt(format!(
                    "a session document names segment {} that its scope does not hold",
                    codec::hex(&segment.digest)
                ))
            })?;
            if bytes.len() != segment.len() || codec::sha256(bytes) != segment.digest {
                return Err(SpiError::Corrupt(format!(
                    "session document segment {} differs from its digest",
                    codec::hex(&segment.digest)
                )));
            }
            total = total.saturating_add(bytes.len());
            parts.push(bytes);
        }
        let mut document = Vec::with_capacity(total);
        for part in parts {
            document.extend_from_slice(part);
        }
        Ok(document)
    }
}

/// Cut `document` into segments. A manifest of `known` that is of this very
/// allocation stands as it is (a boundary promotes its run's candidate
/// without copying it). Otherwise the segments `document` shares with the
/// start of a known document still in memory are kept, and only the rest is
/// cut and digested: a round's candidate differs from the committed document
/// after the run's first message.
fn cut_document(
    document: &Arc<Vec<u8>>,
    known: &[Arc<Manifest>],
) -> Result<Arc<Manifest>, SpiError> {
    if let Some(same) = known.iter().find(|manifest| manifest.is_of(document)) {
        return Ok(Arc::clone(same));
    }
    let base = known
        .iter()
        .filter_map(|manifest| {
            let bytes = manifest.source.upgrade()?;
            Some((common_prefix(&bytes, document), manifest))
        })
        .max_by_key(|(prefix, _)| *prefix);
    let mut segments = Vec::new();
    let mut start = 0_usize;
    if let Some((prefix, base)) = base {
        let equal = prefix == document.len() && base.len == document.len() as u64;
        for (index, segment) in base.segments.iter().enumerate() {
            // The base's last segment ended where its document did, not
            // where its content said: it is kept only for an equal document.
            let last = index + 1 == base.segments.len();
            if start + segment.len() > prefix || (last && !equal) {
                break;
            }
            segments.push(*segment);
            start += segment.len();
        }
    }
    while let Some(rest) = document.get(start..).filter(|rest| !rest.is_empty()) {
        let len = next_cut(rest);
        let piece = rest
            .get(..len)
            .ok_or_else(|| SpiError::Misuse("a segment ends past its document".into()))?;
        segments.push(SegmentRef {
            digest: codec::sha256(piece),
            len: u32::try_from(len)
                .map_err(|_| SpiError::Misuse("a segment is too long".into()))?,
        });
        start += len;
    }
    Ok(Arc::new(Manifest {
        len: document.len() as u64,
        segments,
        source: Arc::downgrade(document),
    }))
}

fn segment_key(digest: &[u8; 32]) -> String {
    format!("{SEGMENT_GROUP}/{}", codec::hex(digest))
}

fn segment_digest(key: &str) -> Result<[u8; 32], SpiError> {
    key.strip_prefix(SEGMENT_GROUP)
        .and_then(|rest| rest.strip_prefix('/'))
        .ok_or_else(|| SpiError::Corrupt(format!("session document segment key {key:?}")))
        .and_then(codec::unhex32)
}

/// Whether `key` is an entry only the segmented layout writes: a manifest or
/// a segment. A release without that layout refuses a scope that holds one.
pub(super) fn is_segment_entry(key: &str) -> bool {
    let group = key.split_once('/').map_or(key, |(group, _)| group);
    group == SEGMENT_GROUP || group == SESSION_MANIFEST || group == CANDIDATE_MANIFEST
}

/// The two documents of a runtime, each with the key of its whole value and
/// of its manifest.
const DOCUMENTS: [(&str, &str); 2] = [
    (SESSION_WHOLE, SESSION_MANIFEST),
    (CANDIDATE_WHOLE, CANDIDATE_MANIFEST),
];

/// The manifests one runtime's scope holds: of its committed document and of
/// its candidate, in the order of [`DOCUMENTS`]. `None` for a document the
/// scope holds whole, or not at all.
type Stored = [Option<Arc<Manifest>>; 2];

/// The segmented session documents of a runtime store: the layout its host
/// declared, and for every resident runtime the manifests its scope holds.
///
/// A runtime's record is read and written only under that runtime's scope
/// lock: by the call that loads its body, and by the call that commits a
/// change of its documents. A record is replaced before its batch lands; a
/// batch that does not land poisons the scope, and a poisoned scope serves no
/// further call until it is recovered or the realm is reopened. A recovery
/// forgets the runtime's record and takes it again from what the store holds.
#[derive(Debug)]
pub(super) struct SegmentedDocuments {
    /// Whether a save writes a document as segments.
    segmented: bool,
    stored: StdMutex<HashMap<String, Stored>>,
    /// The runtimes whose scope was examined while their body was not in
    /// memory and held no entry of the segmented layout
    /// ([`Self::note_whole`]). A runtime leaves the set when its body loads.
    /// Until then its scope does not change: every commit of a scope loads
    /// the body first.
    found_whole: StdMutex<HashSet<String>>,
    /// Test support: this layer does nothing at all
    /// ([`Self::absent_for_test`]).
    #[cfg(test)]
    absent: bool,
}

impl SegmentedDocuments {
    pub(super) fn new(layout: SessionDocumentLayout) -> Self {
        Self {
            segmented: matches!(layout, SessionDocumentLayout::Segmented),
            stored: StdMutex::new(HashMap::new()),
            found_whole: StdMutex::new(HashSet::new()),
            #[cfg(test)]
            absent: false,
        }
    }

    /// Test support: the layer of a release that has none. A loaded body
    /// reaches the importer as the host holds it, and a call's export
    /// reaches the journal as the call made it, so a store opened with it
    /// reads and writes a realm the way such a release does.
    #[cfg(test)]
    pub(super) fn absent_for_test() -> Self {
        Self {
            segmented: false,
            stored: StdMutex::new(HashMap::new()),
            found_whole: StdMutex::new(HashSet::new()),
            absent: true,
        }
    }

    /// Whether the host declares the segmented layout.
    pub(super) fn segmented(&self) -> bool {
        self.segmented
    }

    /// Whether a scope whose body is in memory holds an entry of the
    /// segmented layout: a manifest, or a segment (one that no manifest
    /// names counts too, since a release without the layout refuses it).
    pub(super) fn held_in(state: &ScopeState) -> bool {
        [SESSION_MANIFEST, CANDIDATE_MANIFEST, SEGMENT_GROUP]
            .iter()
            .any(|group| !state.entry_keys_in_group(group).is_empty())
    }

    /// Remember that `runtime_id`'s scope, examined under its lock while its
    /// body was not in memory, holds no entry of the segmented layout.
    pub(super) fn note_whole(&self, runtime_id: &str) {
        self.found_whole
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(runtime_id.to_string());
    }

    /// Whether `runtime_id`'s scope was found without an entry of the
    /// segmented layout and its body has not loaded since
    /// ([`Self::note_whole`]).
    pub(super) fn found_whole(&self, runtime_id: &str) -> bool {
        self.found_whole
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(runtime_id)
    }

    fn stored_of(&self, runtime_id: &str) -> Stored {
        self.stored
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(runtime_id)
            .cloned()
            .unwrap_or_default()
    }

    fn record(&self, runtime_id: &str, stored: Stored) {
        let mut records = self
            .stored
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if stored.iter().all(Option::is_none) {
            records.remove(runtime_id);
        } else {
            records.insert(runtime_id.to_string(), stored);
        }
    }

    /// The runtime's body left memory: its record goes with it.
    pub(super) fn forget(&self, runtime_id: &str) {
        self.record(runtime_id, Stored::default());
    }

    /// Test support: whether this layer holds a record of manifests for
    /// `runtime_id`.
    #[cfg(test)]
    pub(super) fn recorded_for_test(&self, runtime_id: &str) -> bool {
        self.stored
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(runtime_id)
    }

    /// Rewrite the changes one call makes to a runtime's scope (`changes`,
    /// from its `export`) for the host.
    ///
    /// A call that touched neither document changes nothing here. For one
    /// that did, each touched document is written in the declared form: as
    /// its manifest and the segments `state` does not hold yet, or whole;
    /// the other form's entry goes in the same batch, and so does every
    /// segment no manifest names any more.
    ///
    /// # Errors
    /// [`SpiError::Misuse`] when the scope holds a manifest this adapter has
    /// no record of, or the reverse: the segments it must keep are then
    /// unknown, and the caller poisons the scope instead of guessing.
    pub(super) fn export_changes(
        &self,
        runtime_id: &str,
        state: &ScopeState,
        export: &ScopeExport,
        changes: Vec<(String, Option<Arc<Vec<u8>>>)>,
    ) -> Result<Vec<(String, Option<Arc<Vec<u8>>>)>, SpiError> {
        #[cfg(test)]
        if self.absent {
            return Ok(changes);
        }
        // Each document as the call left it, when the call touched it: its
        // group is exported whole, with its one entry or none.
        let touched = DOCUMENTS.map(|(whole, _)| {
            export
                .whole
                .iter()
                .find(|(group, _)| *group == whole)
                .map(|(_, entries)| {
                    entries
                        .iter()
                        .find(|(key, _)| key == whole)
                        .map(|(_, value)| value)
                })
        });
        if touched.iter().all(Option::is_none) {
            return Ok(changes);
        }
        let mut stored = self.stored_of(runtime_id);
        let holds = |key: &str| {
            state
                .entry_keys_in_group(key)
                .iter()
                .any(|held| held == key)
        };
        for ((_, manifest), known) in DOCUMENTS.iter().zip(&stored) {
            if holds(manifest) != known.is_some() {
                return Err(SpiError::Misuse(format!(
                    "{} and the adapter's record disagree on its entry {manifest}",
                    state.id()
                )));
            }
        }
        if !self.segmented && stored.iter().all(Option::is_none) {
            // Whole documents, and no manifest to retire: exactly the
            // changes the call exported.
            return Ok(changes);
        }
        let known: Vec<Arc<Manifest>> = stored.iter().flatten().cloned().collect();
        let mut out: BTreeMap<String, Option<Arc<Vec<u8>>>> = changes
            .into_iter()
            .filter(|(key, _)| !DOCUMENTS.iter().any(|(whole, _)| key.as_str() == *whole))
            .collect();
        let mut cut: Vec<(Arc<Manifest>, &Arc<Vec<u8>>)> = Vec::new();
        for (((whole, manifest_key), touched), slot) in
            DOCUMENTS.iter().zip(touched).zip(&mut stored)
        {
            let Some(document) = touched else {
                continue;
            };
            match document {
                Some(document) if self.segmented => {
                    let manifest = cut_document(document, &known)?;
                    if holds(whole) {
                        out.insert((*whole).to_string(), None);
                    }
                    out.insert(
                        (*manifest_key).to_string(),
                        Some(Arc::new(manifest.encode())),
                    );
                    cut.push((Arc::clone(&manifest), document));
                    *slot = Some(manifest);
                }
                Some(document) => {
                    out.insert((*whole).to_string(), Some(Arc::clone(document)));
                    if slot.take().is_some() {
                        out.insert((*manifest_key).to_string(), None);
                    }
                }
                None => {
                    if holds(whole) {
                        out.insert((*whole).to_string(), None);
                    }
                    if slot.take().is_some() {
                        out.insert((*manifest_key).to_string(), None);
                    }
                }
            }
        }
        // The segments the manifests name from now on stay; every other one
        // the scope holds goes; the ones it does not hold yet are written.
        let live: HashSet<[u8; 32]> = stored
            .iter()
            .flatten()
            .flat_map(|manifest| manifest.segments.iter().map(|segment| segment.digest))
            .collect();
        let mut held = HashSet::new();
        for key in state.entry_keys_in_group(SEGMENT_GROUP) {
            let digest = segment_digest(&key)?;
            if live.contains(&digest) {
                held.insert(digest);
            } else {
                out.insert(key, None);
            }
        }
        for (manifest, document) in cut {
            for (digest, piece) in pieces(&manifest, document)? {
                if held.insert(digest) {
                    out.insert(segment_key(&digest), Some(Arc::new(piece.to_vec())));
                }
            }
        }
        self.record(runtime_id, stored);
        Ok(out.into_iter().collect())
    }

    /// Rewrite a runtime scope's complete image (every entry it holds, for a
    /// checkpoint of its journal) for the host: each document in the
    /// declared form, a segmented one with every segment its manifest names.
    pub(super) fn export_image(
        &self,
        runtime_id: &str,
        mut image: BTreeMap<String, Arc<Vec<u8>>>,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        #[cfg(test)]
        if self.absent {
            return Ok(image);
        }
        let mut stored = Stored::default();
        if self.segmented {
            let known: Vec<Arc<Manifest>> =
                self.stored_of(runtime_id).into_iter().flatten().collect();
            for ((whole, manifest_key), slot) in DOCUMENTS.iter().zip(&mut stored) {
                let Some(document) = image.remove(*whole) else {
                    continue;
                };
                let manifest = cut_document(&document, &known)?;
                image.insert((*manifest_key).to_string(), Arc::new(manifest.encode()));
                for (digest, piece) in pieces(&manifest, &document)? {
                    image
                        .entry(segment_key(&digest))
                        .or_insert_with(|| Arc::new(piece.to_vec()));
                }
                *slot = Some(manifest);
            }
        }
        self.record(runtime_id, stored);
        Ok(image)
    }

    /// Rewrite a runtime's body, as loaded from the host, for the importer:
    /// each document the scope holds as a manifest is put together from its
    /// segments and handed on whole, and the manifests and segments are
    /// taken out. A body without manifests passes through. A segment no
    /// manifest names is left out: it goes from the host with the next
    /// change of a document.
    ///
    /// # Errors
    /// [`SpiError::Corrupt`] for a manifest that does not decode, a document
    /// the scope holds in both forms, and a segment that is missing or
    /// differs from its digest. Nothing is recorded for the runtime then,
    /// and nothing was handed on: the caller answers the load as corrupt and
    /// leaves the scope unloaded, without poisoning it.
    pub(super) fn import_body(
        &self,
        runtime_id: &str,
        mut body: BTreeMap<String, Arc<Vec<u8>>>,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        #[cfg(test)]
        if self.absent {
            return Ok(body);
        }
        // The body is on its way into memory: what an examination of the
        // unloaded scope found no longer stands for it.
        self.found_whole
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(runtime_id);
        let first = format!("{SEGMENT_GROUP}/");
        // The key after every key of the group: `/` is followed by `0`.
        let past = format!("{SEGMENT_GROUP}0");
        let keys: Vec<String> = body
            .range::<str, _>((
                Bound::Included(first.as_str()),
                Bound::Excluded(past.as_str()),
            ))
            .map(|(key, _)| key.clone())
            .collect();
        let mut held = HashMap::with_capacity(keys.len());
        for key in keys {
            if let Some(bytes) = body.remove(&key) {
                held.insert(segment_digest(&key)?, bytes);
            }
        }
        let mut stored = Stored::default();
        for ((whole, manifest_key), slot) in DOCUMENTS.iter().zip(&mut stored) {
            let Some(encoded) = body.remove(*manifest_key) else {
                continue;
            };
            if body.contains_key(*whole) {
                return Err(SpiError::Corrupt(format!(
                    "a runtime holds its session document twice, as {whole} and as {manifest_key}"
                )));
            }
            let mut manifest = Manifest::decode(&encoded)?;
            let document = Arc::new(manifest.assemble(&held)?);
            manifest.source = Arc::downgrade(&document);
            body.insert((*whole).to_string(), document);
            *slot = Some(Arc::new(manifest));
        }
        self.record(runtime_id, stored);
        Ok(body)
    }
}

/// The segments of `document` as `manifest` names them: each digest with its
/// bytes.
fn pieces<'a>(
    manifest: &Manifest,
    document: &'a [u8],
) -> Result<Vec<([u8; 32], &'a [u8])>, SpiError> {
    let mut out = Vec::with_capacity(manifest.segments.len());
    let mut start = 0_usize;
    for segment in &manifest.segments {
        let piece = document
            .get(start..start + segment.len())
            .ok_or_else(|| SpiError::Misuse("a manifest names more than its document".into()))?;
        out.push((segment.digest, piece));
        start += segment.len();
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// `len` bytes no part of which repeats.
    fn noise(seed: u64, len: usize) -> Vec<u8> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut out = Vec::with_capacity(len + 8);
        while out.len() < len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.extend_from_slice(&state.to_le_bytes());
        }
        out.truncate(len);
        out
    }

    fn cut(document: &Arc<Vec<u8>>) -> Arc<Manifest> {
        cut_document(document, &[]).expect("the document cuts")
    }

    fn held_of(manifest: &Manifest, document: &[u8]) -> HashMap<[u8; 32], Arc<Vec<u8>>> {
        pieces(manifest, document)
            .expect("the pieces")
            .into_iter()
            .map(|(digest, piece)| (digest, Arc::new(piece.to_vec())))
            .collect()
    }

    #[test]
    fn every_segment_is_within_the_bounds_and_the_document_reads_back() {
        for len in [0, 1, SEGMENT_MIN, SEGMENT_MIN + 1, SEGMENT_MAX, 1_000_003] {
            let document = Arc::new(noise(7, len));
            let manifest = cut(&document);
            assert_eq!(manifest.len, len as u64);
            let last = manifest.segments.len().saturating_sub(1);
            for (index, segment) in manifest.segments.iter().enumerate() {
                assert!(segment.len() <= SEGMENT_MAX, "{} bytes", segment.len());
                assert!(
                    index == last || segment.len() >= SEGMENT_MIN,
                    "segment {index} of {len} bytes is {} bytes",
                    segment.len()
                );
            }
            let decoded = Manifest::decode(&manifest.encode()).expect("the manifest decodes");
            assert_eq!(decoded.len, manifest.len);
            assert_eq!(decoded.segments, manifest.segments);
            let held = held_of(&manifest, &document);
            assert_eq!(decoded.assemble(&held).expect("it reads back"), *document);
        }
    }

    // An insertion in the middle of a document changes the segments around
    // it and no other: the text after it is found again where it moved to.
    #[test]
    fn an_insertion_leaves_all_but_a_few_segments() {
        let before = noise(11, 2 * 1024 * 1024);
        let at = before.len() / 2;
        let mut after = before[..at].to_vec();
        after.extend_from_slice(&noise(12, 1500));
        after.extend_from_slice(&before[at..]);
        let before = Arc::new(before);
        let after = Arc::new(after);
        let old = cut(&before);
        let new = cut(&after);
        let known: HashSet<[u8; 32]> = old.segments.iter().map(|segment| segment.digest).collect();
        let fresh = new
            .segments
            .iter()
            .filter(|segment| !known.contains(&segment.digest))
            .count();
        assert!(old.segments.len() > 40, "{} segments", old.segments.len());
        assert!(
            fresh <= 4,
            "{fresh} of {} segments are new after one insertion",
            new.segments.len()
        );
    }

    // A document that starts like a known one still in memory keeps that
    // one's segments there, and cuts the same segments a fresh cut would.
    #[test]
    fn a_cut_from_a_known_start_equals_a_fresh_cut() {
        let base = Arc::new(noise(21, 700_000));
        let mut longer = Vec::clone(&base);
        longer.truncate(650_000);
        longer.extend_from_slice(&noise(22, 90_000));
        let longer = Arc::new(longer);
        let known = cut(&base);
        let reused = cut_document(&longer, std::slice::from_ref(&known)).expect("it cuts");
        assert_eq!(reused.segments, cut(&longer).segments);
        // The same allocation: the manifest itself stands.
        let same = cut_document(&base, std::slice::from_ref(&known)).expect("it cuts");
        assert!(Arc::ptr_eq(&same, &known));
        // An equal document in another allocation: every segment is kept.
        let copy = Arc::new(Vec::clone(&base));
        let copied = cut_document(&copy, std::slice::from_ref(&known)).expect("it cuts");
        assert_eq!(copied.segments, known.segments);
    }

    #[test]
    fn the_common_start_is_exact() {
        let a = noise(31, 300_000);
        for at in [0, 1, 65_535, 65_536, 65_537, 131_072, 299_999] {
            let mut b = a.clone();
            b[at] ^= 0xFF;
            assert_eq!(common_prefix(&a, &b), at);
        }
        assert_eq!(common_prefix(&a, &a), a.len());
        assert_eq!(common_prefix(&a, &a[..1000]), 1000);
        assert_eq!(common_prefix(&a, &[]), 0);
    }

    #[test]
    fn a_manifest_that_does_not_hold_together_is_refused() {
        let document = Arc::new(noise(41, 200_000));
        let manifest = cut(&document);
        let encoded = manifest.encode();
        let refused = |bytes: &[u8]| matches!(Manifest::decode(bytes), Err(SpiError::Corrupt(_)));
        assert!(refused(&[]));
        assert!(refused(&encoded[..encoded.len() - 1]));
        let mut other_format = encoded.clone();
        other_format[3] = b'2';
        assert!(refused(&other_format));
        let mut other_length = encoded.clone();
        other_length[4] ^= 1;
        assert!(refused(&other_length));
        let mut other_count = encoded.clone();
        other_count[12] ^= 1;
        assert!(refused(&other_count));
        let mut empty_segment = encoded;
        empty_segment[MANIFEST_HEADER_BYTES..MANIFEST_HEADER_BYTES + 4].fill(0);
        assert!(refused(&empty_segment));
    }

    #[test]
    fn a_missing_or_altered_segment_refuses_the_document() {
        let document = Arc::new(noise(51, 200_000));
        let manifest = cut(&document);
        let held = held_of(&manifest, &document);
        let first = manifest.segments[0].digest;

        let mut missing = held.clone();
        missing.remove(&first);
        assert!(matches!(
            manifest.assemble(&missing),
            Err(SpiError::Corrupt(_))
        ));

        let mut altered = held.clone();
        let mut bytes = Vec::clone(&held[&first]);
        bytes[0] ^= 1;
        altered.insert(first, Arc::new(bytes));
        assert!(matches!(
            manifest.assemble(&altered),
            Err(SpiError::Corrupt(_))
        ));

        let mut shorter = held;
        let mut bytes = Vec::clone(&shorter[&first]);
        bytes.pop();
        shorter.insert(first, Arc::new(bytes));
        assert!(matches!(
            manifest.assemble(&shorter),
            Err(SpiError::Corrupt(_))
        ));
    }

    #[test]
    fn only_manifests_and_segments_are_entries_of_the_segmented_layout() {
        for key in [
            SESSION_MANIFEST,
            CANDIDATE_MANIFEST,
            SEGMENT_GROUP,
            "sg/00ff",
        ] {
            assert!(is_segment_entry(key), "{key}");
        }
        for key in [
            SESSION_WHOLE,
            CANDIDATE_WHOLE,
            "wpt",
            "sa",
            "cat",
            "is/sg",
            "sgx/00ff",
            "ssm2",
            "s",
        ] {
            assert!(!is_segment_entry(key), "{key}");
        }
    }

    #[test]
    fn a_body_with_a_document_in_both_forms_or_a_bad_segment_key_is_refused() {
        let documents = SegmentedDocuments::new(SessionDocumentLayout::Segmented);
        let document = Arc::new(noise(61, 100_000));
        let manifest = cut(&document);
        let mut body: BTreeMap<String, Arc<Vec<u8>>> = held_of(&manifest, &document)
            .into_iter()
            .map(|(digest, bytes)| (segment_key(&digest), bytes))
            .collect();
        body.insert(SESSION_MANIFEST.into(), Arc::new(manifest.encode()));
        body.insert("is/kept".into(), Arc::new(b"other entry".to_vec()));

        let imported = documents
            .import_body("runtime", body.clone())
            .expect("the body imports");
        assert_eq!(
            imported.keys().map(String::as_str).collect::<Vec<_>>(),
            ["is/kept", SESSION_WHOLE],
            "the importer gets the whole document and no manifest or segment"
        );
        assert_eq!(imported[SESSION_WHOLE], document);

        let mut twice = body.clone();
        twice.insert(SESSION_WHOLE.into(), Arc::clone(&document));
        assert!(matches!(
            documents.import_body("runtime", twice),
            Err(SpiError::Corrupt(_))
        ));

        let mut bad_key = body;
        bad_key.insert("sg/not-a-digest".into(), Arc::new(Vec::new()));
        assert!(matches!(
            documents.import_body("runtime", bad_key),
            Err(SpiError::Corrupt(_))
        ));
    }
}
