//! Which calls wait for a lock of the realm, and how a lock is let go.
//!
//! The scope cells and an adapter's gate are tokio locks: at its release a
//! lock goes to the call that queued first, and that call's task is woken
//! where the release was made (see [`crate::store::release_thread`]). So a
//! release with a call queued behind it is made on the release thread, when
//! the releasing thread belongs to a multi-thread runtime, and a release
//! with nothing queued is made in place, complete when it returns.
//!
//! The record counts, per lock, the calls that are in its queue. The count
//! is exact for the decision a release makes:
//!
//! - a call that finds the lock taken is counted before it joins the queue,
//!   under the record's mutex, in the same hold in which it tried the lock;
//! - a release reads the counts under the same mutex, and when they are all
//!   zero it lets its locks go before it gives the mutex up;
//! - a wait that is given up in a queue, which may have been assigned the
//!   lock by then, reads the count of its lock the same way, and when no
//!   other call is counted it is dropped before the mutex is given up.
//!
//! So no call joins a queue between the look that found it empty and the
//! release made in place. A call is uncounted when it has the lock, or when
//! it is dropped while it waits.
//!
//! Lock orders. The record's mutex is a leaf: no other lock is waited for
//! under it. A lock is tried under it, and an in-place release drops its
//! tokio guards under it, as a wait given up in place drops its place in
//! the lock's queue (tokio's own short lock of the lock's queue, which holds
//! no counted call then). It is never held across an await: no function
//! that takes it is async past the point where it gives it up.
//!
//! Only waits made through the record are counted. A call that waits for a
//! gate of another adapter, held with the scopes
//! ([`super::realm::ArmedScopes::hold`]), or for a cell it locks directly
//! ([`super::realm::SpiRealm::cell`]), is in no count: a release with only
//! such calls behind it is made in place.
//!
//! A scope guard is let go through the record however it was taken, when
//! its holder gives it to [`HandoffRecord::release`];
//! [`super::realm::ArmedScopes`] does that for every guard it holds. Every
//! call an adapter serves lets its scopes go that way. One of them takes
//! its scope outside the record: the mob adapter's identity write fence,
//! which is synchronous and takes the identity scope by a try-lock of its
//! cell. The guards that are dropped where they stand are taken by an
//! adapter while it opens, before it serves a call on those scopes. In this
//! crate and the mob crate those are the runtime adapter's open, the mob
//! adapter's claim of its families, and the load of a mob storage under its
//! opening gate. An adapter of another crate that takes its family's scopes
//! while it is created as the realm's extension
//! ([`super::realm::SpiRealm::extension`]), before any caller has it, is in
//! the same case.
//!
//! The record also keeps, per scope, the store call that holds it and since
//! when, for a call that gave its name
//! ([`super::realm::SpiRealm::lock_scopes_for`]). A call whose wait for a
//! scope lasts is reported with that holder and with its own name
//! ([`ScopeWait`]), so a stalled process says who holds what and who waits
//! for it.
//!
//! A holder is on record from its take to its release. A scope that is let
//! go with a call queued for it has no holder for a while: the call that
//! had it gave it up, and the call it goes to has it only when its task runs
//! again. The record keeps since when, until a call takes the scope through
//! the record or no call is queued for it any more, and a call that waits
//! meanwhile says that instead of naming a holder. With neither a holder
//! nor that mark, the scope's holder is not on record: a call that gave no
//! name, or one that locked the cell directly; or the scope is passing on,
//! from a release that found no call queued for it and went to the release
//! thread for another lock of the same call, or from a release whose one
//! queued call gave its wait up while the release was on its way. A call
//! that comes in that moment is handed the scope by that release.
//!
//! The fence's try-lock is the one take the mark does not see. A scope that
//! is let go with a call counted for it which has not yet joined the lock's
//! own queue is free for an instant, and the fence can take it then. A call
//! that waits while that fenced write runs says that the scope was let go
//! and is not yet taken by a call queued for it: true as worded, for the
//! length of one fenced write.
//!
//! For an adapter's gate it keeps the call that has the gate whole and the
//! calls queued to have it whole ([`HandoffRecord::try_whole`],
//! [`HandoffRecord::try_or_queue_whole`]). A call that waits for a share
//! says which of them it waits behind ([`GateShareWait`]), and a call that
//! waits for the gate whole says which call has held a scope longest
//! ([`GateWholeWait`]): the calls inside the gate are the ones that hold
//! scopes. Calls that only take a share are not recorded, so a share costs
//! what it did.
//!
//! What a line about a wait prints. A wait that has lasted two seconds is
//! reported with a warning, and again every five seconds while it lasts; a
//! wait that was reported writes one more warning when it ends
//! ([`meerkat_core::slow_await::warn_if_slow`]). At debug level a wait also
//! writes a line when it starts, and one when it ends if it was never
//! reported. The line at the start carries `step` and `scope`; every other
//! line carries three fields:
//!
//! - `step`: fixed words for the kind of wait: for a scope, for a share of
//!   the gate, for the gate whole, for the end of a controller custody of
//!   the in-memory image;
//! - `elapsed_ms`: how long this wait has lasted;
//! - `scope`: the lock, and what the record says of it at that moment. The
//!   lock is a scope's id (`<tag>:<key>`), "the gate" or "the in-memory
//!   image". Of a scope the line says which store method holds it and for
//!   how long, or since when it was let go and is not yet taken, or that
//!   its holder is not on record. Of the gate it says which method has it
//!   whole and for how long, or which method has waited longest to have it
//!   whole and for how long; a call that waits for the gate whole is told
//!   which method inside the gate has held a scope longest, and for how
//!   long. Of the image it says for how long a controller custody has held
//!   it. A line about a wait for a scope or for the gate ends with the call
//!   that waits ([`WaitedForBy`]).
//!
//! A line about a wait for a scope or for the gate that still lasts names
//! the call whose wait it reports last, after what it waits behind: the
//! store method that call gave, or that it gave none. Of several stalled
//! calls a log then says which waits for what. A line about a wait for the
//! image names no waiting call. The line that ends a wait names the lock
//! alone ([`WaitEnded`]): by then the record speaks of the call that waited,
//! which has the lock, or of calls behind it. No stored value reaches a
//! line. One part of a scope's id is left out of every line about a wait:
//! the key of a continuation key binding, which holds the binding's owner
//! and a key that a caller supplied. Such a scope is named by its family
//! alone ([`ScopeInLine`]).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard, PoisonError};
use std::task::{Context, Poll};

use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

use super::realm::{ScopeCell, ScopeGuard, ScopeId};
use crate::store::release_thread::ReleaseThread;

/// A lock the record counts the queue of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum LockKey {
    /// A scope's cell.
    Scope(ScopeId),
    /// An adapter's gate, by the address of its lock.
    Gate(usize),
}

impl LockKey {
    pub(crate) fn gate(gate: &Arc<RwLock<()>>) -> Self {
        Self::Gate(gate_key(gate))
    }
}

/// An adapter's gate as the record keeps it: the address of its lock.
fn gate_key(gate: &Arc<RwLock<()>>) -> usize {
    Arc::as_ptr(gate) as usize
}

/// A store call that holds a lock, or waits for one, and since when.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Holder {
    pub(crate) call: &'static str,
    pub(crate) since: tokio::time::Instant,
}

impl Holder {
    fn now(call: &'static str) -> Self {
        Self {
            call,
            since: tokio::time::Instant::now(),
        }
    }

    fn millis(&self) -> u128 {
        self.since.elapsed().as_millis()
    }
}

/// A scope's cell as the holders are kept by: the address of its lock. A
/// holder's guard keeps the cell alive, so no other cell has the address
/// while the entry stands.
fn cell_key(cell: &Arc<ScopeCell>) -> usize {
    Arc::as_ptr(cell) as usize
}

/// Whether a watched wait is over. A line about the wait that is written
/// after that names the lock alone: see the module documentation.
#[derive(Debug, Default)]
struct WaitEnded(AtomicBool);

impl WaitEnded {
    /// Set by the wait's own future when it has its lock, in the poll in
    /// which the line that ends the wait is written.
    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What the record says of a scope at one moment.
enum ScopeNow {
    /// A call that gave its name holds it.
    Held(Holder),
    /// It was let go then, with a call queued for it, and no call has taken
    /// it through the record since.
    LetGo(tokio::time::Instant),
    /// Neither: its holder is not on record.
    NotOnRecord,
}

/// A scope as a line about a wait names it: by its id, `<tag>:<key>`, with
/// one exception. The key of a continuation key binding holds the binding's
/// owner and a key that a caller supplied, and a log line is read by people
/// and systems that the caller never gave it to. Such a scope is named by
/// its family alone, "a ck scope", and its key is in no line about a wait.
struct ScopeInLine<'a>(&'a ScopeId);

impl std::fmt::Display for ScopeInLine<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.family == super::runtime::KEY_BINDING_FAMILY {
            write!(f, "a {} scope", self.0.family.tag)
        } else {
            write!(f, "{}", self.0)
        }
    }
}

/// The call whose wait a line reports, as the line's last words name it
/// while the wait lasts: the store method the call gave
/// ([`super::realm::SpiRealm::lock_scopes_for`], and every call of the
/// runtime store at its gate), or that it gave none
/// ([`super::realm::SpiRealm::lock_scopes`]). A method's name is fixed text
/// of this crate: no stored value and no caller's value is in it.
#[derive(Debug, Clone, Copy)]
struct WaitedForBy(Option<&'static str>);

impl std::fmt::Display for WaitedForBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(call) => write!(f, "waited for by {call}"),
            None => f.write_str("waited for by a call that gave no name"),
        }
    }
}

/// A wait for a scope, as a line about it names it: the scope
/// ([`ScopeInLine`]), what the record says of it: the store call that
/// holds it and for how long, or since when it is let go and not taken, or
/// that its holder is not on record; and last the call that waits
/// ([`WaitedForBy`]). Read when the line is written, so each line speaks of
/// that moment. Once the wait is over ([`Self::finish`]) it is the scope
/// alone.
pub(crate) struct ScopeWait<'a> {
    record: &'a HandoffRecord,
    id: &'a ScopeId,
    cell: usize,
    waiter: WaitedForBy,
    ended: WaitEnded,
}

impl<'a> ScopeWait<'a> {
    /// `call` is the store method of the call that waits, when it gave one.
    pub(crate) fn new(
        record: &'a HandoffRecord,
        id: &'a ScopeId,
        cell: &Arc<ScopeCell>,
        call: Option<&'static str>,
    ) -> Self {
        Self {
            record,
            id,
            cell: cell_key(cell),
            waiter: WaitedForBy(call),
            ended: WaitEnded::default(),
        }
    }

    /// The wait is over: the call has the scope.
    pub(crate) fn finish(&self) {
        self.ended.set();
    }
}

impl std::fmt::Display for ScopeWait<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let scope = ScopeInLine(self.id);
        if self.ended.get() {
            return write!(f, "{scope}");
        }
        match self.record.scope_now(self.cell) {
            ScopeNow::Held(holder) => write!(
                f,
                "{scope} held by {} for {} ms",
                holder.call,
                holder.millis()
            )?,
            ScopeNow::LetGo(since) => write!(
                f,
                "{scope}, let go {} ms ago and not yet taken by a call queued for it",
                since.elapsed().as_millis()
            )?,
            ScopeNow::NotOnRecord => write!(f, "{scope} held by a call that is not on record")?,
        }
        write!(f, ", {}", self.waiter)
    }
}

/// A call's wait for a share of an adapter's gate, as a line about it names
/// it: the call that has the gate whole or, with none, the call that has
/// waited longest to have it whole (a share queues behind it); and last the
/// call that waits ([`WaitedForBy`]). Read when the line is written. Once
/// the wait is over ([`Self::finish`]) it is the gate alone: a call that
/// waits to have it whole by then waits behind this call's share.
pub(crate) struct GateShareWait<'a> {
    record: &'a HandoffRecord,
    gate: usize,
    waiter: WaitedForBy,
    ended: WaitEnded,
}

impl<'a> GateShareWait<'a> {
    /// `call` is the store method of the call that waits.
    pub(crate) fn new(
        record: &'a HandoffRecord,
        gate: &Arc<RwLock<()>>,
        call: &'static str,
    ) -> Self {
        Self {
            record,
            gate: gate_key(gate),
            waiter: WaitedForBy(Some(call)),
            ended: WaitEnded::default(),
        }
    }

    /// The wait is over: the call has its share.
    pub(crate) fn finish(&self) {
        self.ended.set();
    }
}

impl std::fmt::Display for GateShareWait<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ended.get() {
            return f.write_str("the gate");
        }
        match self.record.whole_of(self.gate) {
            (Some(holder), _) => write!(
                f,
                "the gate, held whole by {} for {} ms",
                holder.call,
                holder.millis()
            )?,
            (None, Some(waiting)) => write!(
                f,
                "the gate, which {} has waited {} ms to take whole",
                waiting.call,
                waiting.millis()
            )?,
            (None, None) => f.write_str("the gate")?,
        }
        write!(f, ", {}", self.waiter)
    }
}

/// A call's wait for an adapter's gate whole, as a line about it names it:
/// another call that has the gate whole or, with none, the calls inside the
/// gate, of which it names the one that has held a scope longest; and last
/// the call that waits ([`WaitedForBy`]). Read when the line is written.
/// Once the wait is over ([`Self::finish`]) it is the gate alone: the call
/// that has it whole by then is this one.
pub(crate) struct GateWholeWait<'a> {
    record: &'a HandoffRecord,
    gate: usize,
    waiter: WaitedForBy,
    ended: WaitEnded,
}

impl<'a> GateWholeWait<'a> {
    /// `call` is the store method of the call that waits.
    pub(crate) fn new(
        record: &'a HandoffRecord,
        gate: &Arc<RwLock<()>>,
        call: &'static str,
    ) -> Self {
        Self {
            record,
            gate: gate_key(gate),
            waiter: WaitedForBy(Some(call)),
            ended: WaitEnded::default(),
        }
    }

    /// The wait is over: the call has the gate whole.
    pub(crate) fn finish(&self) {
        self.ended.set();
    }
}

impl std::fmt::Display for GateWholeWait<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ended.get() {
            return f.write_str("the gate");
        }
        if let (Some(holder), _) = self.record.whole_of(self.gate) {
            write!(
                f,
                "the gate, held whole by {} for {} ms",
                holder.call,
                holder.millis()
            )?;
        } else {
            match self.record.longest_held_scope() {
                Some(holder) => write!(
                    f,
                    "the gate, behind the calls inside it: {} has held a scope for {} ms",
                    holder.call,
                    holder.millis()
                )?,
                None => f.write_str("the gate, behind the calls inside it")?,
            }
        }
        write!(f, ", {}", self.waiter)
    }
}

/// Who has an adapter's gate whole, and which calls are queued to have it
/// whole.
#[derive(Debug, Default)]
struct GateWhole {
    holder: Option<Holder>,
    /// By arrival: the first is the one a share queues behind.
    waiting: BTreeMap<u64, Holder>,
}

/// What the record keeps of a queued call once it has its lock.
#[derive(Debug, Clone, Copy)]
enum Records {
    /// Nothing: a share of a gate.
    Nothing,
    /// That the scope with this cell is taken, and the call as its named
    /// holder when it gave its name.
    Scope {
        cell: usize,
        call: Option<&'static str>,
    },
    /// The call as the one that has its gate whole. Until then it is kept
    /// among the calls queued for the gate whole, at `arrival`.
    WholeGate { arrival: u64, call: &'static str },
}

/// How many calls are queued, per lock, and which named call holds a scope
/// or has, or waits to have, a gate whole. A lock with no queue has no
/// entry, and neither has a scope that no named call holds, or a gate that
/// no call has or waits to have whole.
#[derive(Debug, Default)]
struct Queues {
    scopes: HashMap<ScopeId, usize>,
    gates: HashMap<usize, usize>,
    /// By the scope's cell ([`cell_key`]). Written when a call that gave its
    /// name takes a scope, removed when its scopes are let go
    /// ([`HandoffRecord::release`]). A scope taken without a name is not
    /// recorded: its guard may be dropped where this record does not see it.
    holders: HashMap<usize, Holder>,
    /// By the scope's cell: since when a scope is let go and not taken.
    /// Written when a scope is let go with a call queued for it
    /// ([`HandoffRecord::release`]), removed when a call takes the scope
    /// through the record ([`Self::scope_taken`]) or the last call queued
    /// for it leaves the queue without it. So an entry stands only while a
    /// call is queued for its scope, and that call keeps the cell alive.
    let_go: HashMap<usize, tokio::time::Instant>,
    /// By the gate ([`gate_key`]).
    whole: HashMap<usize, GateWhole>,
    /// How many calls have queued for a gate whole so far: the next one's
    /// place in [`GateWhole::waiting`].
    arrivals: u64,
}

impl Queues {
    fn join(&mut self, key: &LockKey) {
        match key {
            LockKey::Scope(id) => *self.scopes.entry(id.clone()).or_default() += 1,
            LockKey::Gate(gate) => *self.gates.entry(*gate).or_default() += 1,
        }
    }

    /// A call has the scope of `cell` from now on: the scope is let go no
    /// more, and a call that gave its name is its holder.
    fn scope_taken(&mut self, cell: usize, holder: Option<Holder>) {
        if !self.let_go.is_empty() {
            self.let_go.remove(&cell);
        }
        if let Some(holder) = holder {
            self.holders.insert(cell, holder);
        }
    }

    /// Take one call out of `key`'s count; whether other calls are still
    /// queued for it.
    fn leave(&mut self, key: &LockKey) -> bool {
        fn leave_one<K: std::hash::Hash + Eq>(queues: &mut HashMap<K, usize>, key: &K) -> bool {
            match queues.get_mut(key) {
                Some(queued) if *queued > 1 => {
                    *queued -= 1;
                    true
                }
                Some(_) => {
                    queues.remove(key);
                    false
                }
                None => false,
            }
        }
        match key {
            LockKey::Scope(id) => leave_one(&mut self.scopes, id),
            LockKey::Gate(gate) => leave_one(&mut self.gates, gate),
        }
    }

    fn any(&self) -> bool {
        !(self.scopes.is_empty() && self.gates.is_empty())
    }

    fn has_gate(&self, gate: &Arc<RwLock<()>>) -> bool {
        self.gates.contains_key(&gate_key(gate))
    }

    /// `call` has `gate` whole from now on.
    fn whole_taken(&mut self, gate: usize, holder: Holder) {
        self.whole.entry(gate).or_default().holder = Some(holder);
    }

    /// `gate` is whole no more.
    fn whole_released(&mut self, gate: usize) {
        if let Some(whole) = self.whole.get_mut(&gate) {
            whole.holder = None;
            if whole.waiting.is_empty() {
                self.whole.remove(&gate);
            }
        }
    }

    /// A call queues for `gate` whole: its place among the waiting ones.
    fn whole_queued(&mut self, gate: usize, waiting: Holder) -> u64 {
        self.arrivals += 1;
        let arrival = self.arrivals;
        self.whole
            .entry(gate)
            .or_default()
            .waiting
            .insert(arrival, waiting);
        arrival
    }

    /// The call queued at `arrival` waits for `gate` whole no more.
    fn whole_left(&mut self, gate: usize, arrival: u64) {
        if let Some(whole) = self.whole.get_mut(&gate) {
            whole.waiting.remove(&arrival);
            if whole.holder.is_none() && whole.waiting.is_empty() {
                self.whole.remove(&gate);
            }
        }
    }
}

/// The realm's hand-over record. See the module documentation.
#[derive(Debug, Default)]
pub(crate) struct HandoffRecord {
    queues: StdMutex<Queues>,
}

impl HandoffRecord {
    fn queues(&self) -> StdMutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take a lock with `try_now` when it is free. Otherwise count this call
    /// as queued for `key`: the answer waits in the lock's queue
    /// ([`Queued::wait`]).
    pub(crate) fn try_or_queue<G>(
        &self,
        try_now: impl FnOnce() -> Option<G>,
        key: impl FnOnce() -> LockKey,
    ) -> Result<G, Queued<'_>> {
        let mut queues = self.queues();
        // Tried under the record's mutex: see the module documentation.
        if let Some(guard) = try_now() {
            return Ok(guard);
        }
        let key = key();
        queues.join(&key);
        Err(Queued {
            record: self,
            key: Some(key),
            records: Records::Nothing,
        })
    }

    /// Take `gate` whole with `try_now` when it is free, for the store call
    /// `call`, which is recorded as having it until
    /// [`Self::release_whole`].
    pub(crate) fn try_whole<G>(
        &self,
        gate: &Arc<RwLock<()>>,
        call: &'static str,
        try_now: impl FnOnce() -> Option<G>,
    ) -> Option<G> {
        let holder = Holder::now(call);
        let mut queues = self.queues();
        let taken = try_now()?;
        queues.whole_taken(gate_key(gate), holder);
        Some(taken)
    }

    /// [`Self::try_whole`], and when `gate` is taken this call is counted
    /// as queued for it and recorded as waiting to have it whole: the
    /// answer waits in the gate's queue ([`Queued::wait`]).
    pub(crate) fn try_or_queue_whole<G>(
        &self,
        gate: &Arc<RwLock<()>>,
        call: &'static str,
        try_now: impl FnOnce() -> Option<G>,
    ) -> Result<G, Queued<'_>> {
        let now = Holder::now(call);
        let gate = gate_key(gate);
        let mut queues = self.queues();
        // Tried under the record's mutex: see the module documentation.
        if let Some(taken) = try_now() {
            queues.whole_taken(gate, now);
            return Ok(taken);
        }
        let key = LockKey::Gate(gate);
        queues.join(&key);
        let arrival = queues.whole_queued(gate, now);
        Err(Queued {
            record: self,
            key: Some(key),
            records: Records::WholeGate { arrival, call },
        })
    }

    /// The call that has `gate` whole, and the call that has waited longest
    /// to have it whole.
    fn whole_of(&self, gate: usize) -> (Option<Holder>, Option<Holder>) {
        let queues = self.queues();
        match queues.whole.get(&gate) {
            Some(whole) => (whole.holder, whole.waiting.values().next().copied()),
            None => (None, None),
        }
    }

    /// [`Self::whole_of`] by the calls' names.
    #[cfg(test)]
    pub(crate) fn whole_of_gate(
        &self,
        gate: &Arc<RwLock<()>>,
    ) -> (Option<&'static str>, Option<&'static str>) {
        let (holder, waiting) = self.whole_of(gate_key(gate));
        (
            holder.map(|holder| holder.call),
            waiting.map(|waiting| waiting.call),
        )
    }

    /// The named call that has held a scope of this realm longest.
    fn longest_held_scope(&self) -> Option<Holder> {
        self.queues()
            .holders
            .values()
            .min_by_key(|holder| holder.since)
            .copied()
    }

    /// [`Self::try_or_queue`] for the scope `id`, whose cell is `cell`. A
    /// call that gives its name is recorded as the scope's holder from the
    /// moment it has it, here or when its wait in the queue ends. Either
    /// take ends what the record says of a scope let go
    /// ([`Queues::let_go`]).
    pub(crate) fn try_or_queue_scope(
        &self,
        id: &ScopeId,
        cell: &Arc<ScopeCell>,
        call: Option<&'static str>,
    ) -> Result<ScopeGuard, Queued<'_>> {
        // Read before the record's mutex is taken: it is held for the try
        // and the entry only.
        let holder = call.map(Holder::now);
        let mut queues = self.queues();
        // Tried under the record's mutex: see the module documentation.
        if let Ok(guard) = Arc::clone(cell).try_lock_owned() {
            queues.scope_taken(cell_key(cell), holder);
            return Ok(guard);
        }
        let key = LockKey::Scope(id.clone());
        queues.join(&key);
        Err(Queued {
            record: self,
            key: Some(key),
            records: Records::Scope {
                cell: cell_key(cell),
                call,
            },
        })
    }

    /// What the record says of the scope of the cell `cell` now.
    fn scope_now(&self, cell: usize) -> ScopeNow {
        let queues = self.queues();
        if let Some(holder) = queues.holders.get(&cell) {
            return ScopeNow::Held(*holder);
        }
        match queues.let_go.get(&cell) {
            Some(since) => ScopeNow::LetGo(*since),
            None => ScopeNow::NotOnRecord,
        }
    }

    /// The named call that holds the scope of `cell` now.
    #[cfg(test)]
    pub(crate) fn holder_of_cell(&self, cell: &Arc<ScopeCell>) -> Option<&'static str> {
        self.queues()
            .holders
            .get(&cell_key(cell))
            .map(|holder| holder.call)
    }

    /// Let go of the scopes and the gate share of one call: in place when no
    /// call is queued for any of them, on the release thread otherwise. A
    /// scope with a call queued for it is let go from now on, until one of
    /// those calls has it ([`Queues::let_go`]).
    pub(crate) fn release(&self, guards: Vec<ScopeGuard>, gate: Option<OwnedRwLockReadGuard<()>>) {
        if guards.is_empty() && gate.is_none() {
            return;
        }
        {
            let mut queues = self.queues();
            if !queues.holders.is_empty() {
                for guard in &guards {
                    queues
                        .holders
                        .remove(&cell_key(OwnedMutexGuard::mutex(guard)));
                }
            }
            let queued = queues.any()
                && (guards
                    .iter()
                    .any(|guard| queues.scopes.contains_key(guard.id()))
                    || gate
                        .as_ref()
                        .is_some_and(|gate| queues.has_gate(OwnedRwLockReadGuard::rwlock(gate))));
            if !queued {
                // Under the record's mutex: no call joins a queue meanwhile.
                drop(guards);
                drop(gate);
                return;
            }
            // Read under the record's mutex, on this path only: a release
            // with nothing queued reads no clock.
            let now = tokio::time::Instant::now();
            for guard in &guards {
                if queues.scopes.contains_key(guard.id()) {
                    queues
                        .let_go
                        .insert(cell_key(OwnedMutexGuard::mutex(guard)), now);
                }
            }
        }
        ReleaseThread::of_process().make_off_worker(Box::new(move || {
            drop(guards);
            drop(gate);
        }));
    }

    /// Let go of a gate held exclusive, as [`Self::release`] does. The call
    /// recorded as having it whole has it no more.
    pub(crate) fn release_whole(&self, gate: OwnedRwLockWriteGuard<()>) {
        {
            let mut queues = self.queues();
            let lock = OwnedRwLockWriteGuard::rwlock(&gate);
            queues.whole_released(gate_key(lock));
            if !queues.has_gate(lock) {
                drop(gate);
                return;
            }
        }
        ReleaseThread::of_process().make_off_worker(Box::new(move || drop(gate)));
    }

    /// How many calls are queued for `key`.
    #[cfg(test)]
    pub(crate) fn queued_for(&self, key: &LockKey) -> usize {
        let queues = self.queues();
        match key {
            LockKey::Scope(id) => queues.scopes.get(id).copied().unwrap_or(0),
            LockKey::Gate(gate) => queues.gates.get(gate).copied().unwrap_or(0),
        }
    }
}

/// One call counted as queued for a lock, until it is dropped.
#[derive(Debug)]
pub(crate) struct Queued<'a> {
    record: &'a HandoffRecord,
    key: Option<LockKey>,
    records: Records,
}

impl<'a> Queued<'a> {
    /// Wait in the lock's queue with `acquire`, the lock's own owned wait.
    pub(crate) fn wait<G: 'static>(
        self,
        acquire: Pin<Box<dyn Future<Output = G> + Send>>,
    ) -> QueuedLock<'a, G> {
        QueuedLock {
            queued: self,
            acquire: Some(acquire),
        }
    }

    /// Take this call out of the count, and let `wait` go, its place in the
    /// lock's own queue when it has one. tokio may have assigned the lock to
    /// that wait already, and letting it go then hands the lock on. So it is
    /// let go as a release is made: on the release thread when other calls
    /// are counted for the lock, and otherwise in place, in the same hold of
    /// the record's mutex as the look at the count. No call joins the queue
    /// between the two: a call that finds the lock taken is counted before
    /// the look, or tries after the wait is gone.
    fn leave<W: Send + 'static>(&mut self, wait: Option<W>) {
        let Some(key) = self.key.take() else {
            return;
        };
        let mut queues = self.record.queues();
        if let (LockKey::Gate(gate), Records::WholeGate { arrival, .. }) = (&key, self.records) {
            queues.whole_left(*gate, arrival);
        }
        if queues.leave(&key) {
            drop(queues);
            if let Some(wait) = wait {
                ReleaseThread::of_process().make_off_worker(Box::new(move || drop(wait)));
            }
            return;
        }
        if let Records::Scope { cell, .. } = self.records {
            // No call is queued for the scope any more: none is left to
            // take it from the queue.
            queues.let_go.remove(&cell);
        }
        if let Some(wait) = wait {
            #[cfg(test)]
            test_seam::a_wait_is_about_to_be_left_in_place();
            // Under the record's mutex: no call joins the queue meanwhile.
            drop(wait);
        }
    }

    /// Take this call out of the count as the lock's new holder.
    fn has_the_lock(&mut self) {
        let Some(key) = self.key.take() else {
            return;
        };
        // Read before the record's mutex is taken.
        let now = match self.records {
            Records::Nothing | Records::Scope { call: None, .. } => None,
            Records::Scope {
                call: Some(call), ..
            }
            | Records::WholeGate { call, .. } => Some(Holder::now(call)),
        };
        let mut queues = self.record.queues();
        queues.leave(&key);
        match (self.records, now, &key) {
            (Records::Scope { cell, .. }, holder, _) => queues.scope_taken(cell, holder),
            (Records::WholeGate { arrival, .. }, Some(holder), LockKey::Gate(gate)) => {
                queues.whole_left(*gate, arrival);
                queues.whole_taken(*gate, holder);
            }
            _ => {}
        }
    }
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        // Counted and not waiting: it has no place in the lock's own queue.
        self.leave(None::<()>);
    }
}

/// A call's wait in a lock's queue.
///
/// Dropped before it has the lock, it leaves the queue as a release is made
/// ([`Queued::leave`]): tokio may have assigned the lock to this wait
/// already, and leaving the queue then hands the lock on.
pub(crate) struct QueuedLock<'a, G: 'static> {
    queued: Queued<'a>,
    acquire: Option<Pin<Box<dyn Future<Output = G> + Send>>>,
}

impl<G: 'static> Future for QueuedLock<'_, G> {
    type Output = G;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<G> {
        let this = &mut *self;
        let Some(acquire) = this.acquire.as_mut() else {
            // Polled after it answered: it has nothing more to give.
            return Poll::Pending;
        };
        match acquire.as_mut().poll(cx) {
            Poll::Ready(guard) => {
                this.acquire = None;
                this.queued.has_the_lock();
                Poll::Ready(guard)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<G: 'static> Drop for QueuedLock<'_, G> {
    fn drop(&mut self) {
        let wait = self.acquire.take();
        self.queued.leave(wait);
    }
}

/// A place for a row to stand where a wait that is given up in a queue is
/// about to be dropped in place: after the look at the count that found no
/// other call, and under the record's mutex. Compiled for this crate's
/// tests only.
#[cfg(test)]
pub(crate) mod test_seam {
    use std::cell::RefCell;

    thread_local! {
        static STAND: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Run `stand` on this thread, once, right before the next wait that
    /// this thread gives up in a queue is dropped in place.
    pub(crate) fn stand_at_the_next_in_place_leave(stand: impl FnOnce() + 'static) {
        STAND.with(|slot| *slot.borrow_mut() = Some(Box::new(stand)));
    }

    /// Forget a stand that was not taken; whether there was one.
    pub(crate) fn forget_the_stand() -> bool {
        STAND.with(|slot| slot.borrow_mut().take()).is_some()
    }

    pub(super) fn a_wait_is_about_to_be_left_in_place() {
        let stand = STAND.with(|slot| slot.borrow_mut().take());
        if let Some(stand) = stand {
            stand();
        }
    }
}
