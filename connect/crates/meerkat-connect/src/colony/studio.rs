//! Owner-selected private arcade. The native operator owns approval and
//! cancellation. The daily runner owns Core run provenance and review checks.
//! Neither browser commands nor member tools accept game source bytes.
mod catalog;
mod delivery;
pub(crate) use delivery::Outcome;
mod player;
mod store;
#[cfg(test)]
mod tests;

use crate::{ContentDigest, Result};
use catalog::{Catalog, Exposure, REPLAY_SECONDS, Receipt};
use meerkat_mob::RunId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddrV4,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use store::Store;
use uuid::Uuid;

pub(crate) fn report_path(root: &Path) -> PathBuf {
    root.join(".studio").join("usage.json")
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub(crate) binding: String,
    pub(crate) listen: SocketAddrV4,
    pub(crate) expires_unix: u64,
    pub(crate) max_releases: u32,
    pub(crate) sample_per_arm: u32,
    pub(crate) min_lift_bps: u32,
}

impl Policy {
    pub(crate) fn validate(&self) -> Result<()> {
        ContentDigest::parse(&self.binding)?;
        if !(self.listen.ip().is_private() || *self.listen.ip() == std::net::Ipv4Addr::LOCALHOST)
            || (1..1024).contains(&self.listen.port())
            || !matches!(self.expires_unix.checked_sub(now()?), Some(1..=2_678_400))
            || !(1..=64).contains(&self.max_releases)
            || !(5..=10_000).contains(&self.sample_per_arm)
            || !(1..=10_000).contains(&self.min_lift_bps)
        {
            return Err("invalid studio campaign".into());
        }
        Ok(())
    }
}

struct Live {
    store: Store,
    catalog: Catalog,
    approval: Uuid,
    key: Uuid,
    policy: Policy,
    deadline: Instant,
    url: String,
    releases: u32,
    tickets: HashMap<Uuid, (u64, Exposure)>,
    task: tokio::task::JoinHandle<()>,
    failed: bool,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Live {
    fn valid(&self, stamp: u64) -> bool {
        !self.failed
            && !self.task.is_finished()
            && stamp < self.policy.expires_unix
            && stamp >= self.catalog.as_of
            && Instant::now() < self.deadline
    }

    fn save(&mut self, stamp: u64) -> Result<()> {
        // Unknown write outcome means this campaign cannot continue. The
        // next review opens the actual durable state under a new approval.
        self.failed = true;
        self.store.save(&self.catalog, stamp)?;
        self.failed = false;
        Ok(())
    }

    fn tick(&mut self, stamp: u64) -> Result<()> {
        self.tickets.retain(|_, (end, _)| *end > stamp);
        if self.catalog.mature(stamp) {
            self.save(stamp)?;
        } else {
            self.store.refresh_report(&self.catalog, stamp)?;
        }
        Ok(())
    }

    fn lineup_changed(&mut self, game: &str, stamp: u64) -> Result<()> {
        self.approval = Uuid::new_v4();
        self.tickets
            .retain(|_, (_, exposure)| exposure.game != game);
        self.save(stamp)
    }

    fn visit(&mut self, game: &str, stamp: u64) -> Result<Value> {
        if self.tickets.len() >= 4096 {
            return Err("studio at capacity".into());
        }
        let ticket = Uuid::new_v4();
        let exposure = self
            .catalog
            .launch(game, ticket.as_bytes()[0].is_multiple_of(2), stamp)?;
        self.failed = true;
        let html = self.store.read(&exposure.pin)?;
        self.save(stamp)?;
        self.tickets
            .insert(ticket, (stamp + REPLAY_SECONDS, exposure));
        Ok(json!({"html":html,"ticket":ticket}))
    }

    fn replay(&mut self, ticket: Uuid, stamp: u64) -> Result<Value> {
        let (_, exposure) = self
            .tickets
            .remove(&ticket)
            .ok_or("expired or repeated replay")?;
        self.catalog.replay(&exposure, stamp)?;
        self.save(stamp)?;
        Ok(json!({"counted":true}))
    }
}

type Slot = Mutex<Option<Live>>;

#[derive(Clone)]
pub(crate) struct Studio {
    root: PathBuf,
    slot: Arc<Slot>,
}

impl std::fmt::Debug for Studio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Studio").finish_non_exhaustive()
    }
}

fn current(slot: &Slot) -> Result<MutexGuard<'_, Option<Live>>> {
    let mut state = slot.lock().map_err(|_| "studio state unavailable")?;
    let stamp = now()?;
    if state.as_ref().is_some_and(|live| !live.valid(stamp)) {
        *state = None;
    }
    Ok(state)
}

impl Studio {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            slot: Arc::default(),
        }
    }

    pub(crate) fn preview(&self, binding: &str) -> Result<Value> {
        Ok(store::preview(&self.root, binding)?.preview())
    }

    pub(crate) async fn start(&self, policy: Policy, preview: &Value) -> Result<()> {
        policy.validate()?;
        let listener = tokio::net::TcpListener::bind(policy.listen).await?;
        let addr = listener.local_addr()?;
        let mut state = current(&self.slot)?;
        let stamp = now()?;
        if state.is_some() {
            return Err("studio already running".into());
        }
        let (mut store, mut catalog) = Store::open(&self.root, &policy.binding)?;
        if catalog.preview() != *preview || !catalog.compatible(&policy) || catalog.as_of > stamp {
            return Err("studio lineup or trial settings changed".into());
        }
        catalog.history.interrupt();
        store.save(&catalog, stamp)?;
        policy.validate()?;
        let key = Uuid::new_v4();
        let task = player::spawn(listener, Arc::downgrade(&self.slot), key, addr);
        *state = Some(Live {
            approval: Uuid::new_v4(),
            key,
            store,
            catalog,
            deadline: Instant::now() + Duration::from_secs(policy.expires_unix - stamp),
            policy,
            task,
            url: format!("http://{addr}/#{key}"),
            releases: 0,
            tickets: HashMap::new(),
            failed: false,
        });
        Ok(())
    }

    pub(crate) fn stop(&self) {
        *self
            .slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = None;
    }

    pub(crate) fn approval(&self, binding: &str) -> Option<String> {
        let state = current(&self.slot).ok()?;
        state
            .as_ref()
            .filter(|s| s.policy.binding == binding)
            .map(|s| s.approval.to_string())
    }

    pub(crate) fn status(&self) -> Result<Value> {
        let state = current(&self.slot)?;
        let Some(s) = state.as_ref() else {
            return Ok(json!({"active":false}));
        };
        let mut view = s.catalog.view();
        view["id"] = json!(s.approval);
        view["active"] = json!(true);
        view["policy"] = json!(s.policy);
        view["url"] = json!(s.url);
        view["releases"] = json!(s.releases);
        view["deliveries"] = json!(s.catalog.history);
        Ok(view)
    }

    pub(crate) fn selected(&self, binding: &str) -> Option<ContentDigest> {
        let mut state = current(&self.slot).ok()?;
        let stamp = now().ok()?;
        let s = state.as_mut().filter(|s| s.policy.binding == binding)?;
        if !s.store.current_report(&s.catalog, stamp) {
            return None;
        }
        s.catalog.selected(stamp).cloned()
    }

    pub(crate) fn delivery(&self, binding: &str, run: &RunId, flow: &str, outcome: Outcome) {
        let Ok(mut state) = current(&self.slot) else {
            return;
        };
        let Some(s) = state.as_mut().filter(|s| s.policy.binding == binding) else {
            return;
        };
        if !s.catalog.runs.contains_key(&run.to_string()) {
            s.catalog
                .history
                .update(run.to_string(), flow, None, outcome);
            if now().and_then(|stamp| s.save(stamp)).is_err() {
                eprintln!("Unable to record studio delivery. Check studio status.");
            }
        }
    }

    pub(crate) fn retire(&self, game: &str, current_pin: &ContentDigest) -> Result<()> {
        let mut state = current(&self.slot)?;
        let s = state.as_mut().ok_or("no active studio")?;
        let stamp = now()?;
        s.catalog.retire(game, current_pin)?;
        s.lineup_changed(game, stamp)
    }

    pub(crate) fn deploy(
        &self,
        binding: &str,
        run: &RunId,
        html: &str,
        base: Option<&ContentDigest>,
        approval: &str,
    ) -> Result<()> {
        let mut state = current(&self.slot)?;
        let stamp = now()?;
        let s = state
            .as_mut()
            .filter(|s| s.policy.binding == binding && s.approval.to_string() == approval)
            .ok_or("no current studio approval")?;
        if html.len() > store::MAX_BUILD
            || !html.starts_with("<!doctype html>")
            || !html.ends_with("</html>")
            || html
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err("invalid studio HTML".into());
        }
        let receipt = Receipt {
            content_sha256: ContentDigest::of_bytes(html.as_bytes()),
            base: base.cloned(),
        };
        if let Some(prior) = s.catalog.runs.get(&run.to_string()) {
            return if *prior == receipt {
                Ok(())
            } else {
                Err("studio run changed".into())
            };
        }
        if s.releases >= s.policy.max_releases
            || (base.is_some() && !s.store.current_report(&s.catalog, stamp))
        {
            return Err("studio release limit reached or report unavailable".into());
        }
        let mut next = s.catalog.clone();
        next.publish(&s.policy, run.to_string(), receipt.clone(), html, stamp)?;
        s.store.store(&receipt.content_sha256, html)?;
        if !s.valid(now()?) {
            return Err("studio approval expired".into());
        }
        s.catalog = next;
        s.save(stamp)?;
        s.releases += 1;
        Ok(())
    }

    pub(crate) fn rollback(
        &self,
        game: &str,
        current_pin: &ContentDigest,
        restore: &ContentDigest,
    ) -> Result<()> {
        let mut state = current(&self.slot)?;
        let s = state.as_mut().ok_or("no active studio")?;
        s.store.read(restore)?;
        let stamp = now()?;
        s.catalog.rollback(game, current_pin, restore)?;
        s.lineup_changed(game, stamp)
    }
}
