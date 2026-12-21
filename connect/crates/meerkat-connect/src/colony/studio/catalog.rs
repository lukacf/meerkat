//! Aggregate counts only. Every revision gets a new fixed-size trial. Earlier
//! visits never become observations in a later experiment.
use super::{ContentDigest, Outcome, Policy, Result, delivery::History};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const REPLAY_SECONDS: u64 = 120;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) content_sha256: ContentDigest,
    pub(super) base: Option<ContentDigest>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Arm {
    content_sha256: ContentDigest,
    visits: u64,
    replays: u64,
}

impl Arm {
    fn new(content_sha256: ContentDigest) -> Self {
        Self {
            content_sha256,
            visits: 0,
            replays: 0,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    control: Arm,
    candidate: Arm,
    sample_per_arm: u32,
    min_lift_bps: u32,
    decide_after: Option<u64>,
    candidate_last_visit: u64,
}

impl Trial {
    fn full(&self) -> bool {
        self.decide_after.is_some()
    }

    fn view(&self) -> Value {
        json!({"control":self.control,"candidate":self.candidate})
    }

    fn promote(&self) -> bool {
        let gain = self.candidate.replays.saturating_sub(self.control.replays);
        gain * 10_000 >= u64::from(self.min_lift_bps) * u64::from(self.sample_per_arm)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Game {
    title: String,
    live: Arm,
    previous: Option<(Arm, u64)>,
    trial: Option<Trial>,
    last_visit: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Experiment {
    game: String,
    control: Arm,
    candidate: Arm,
    outcome: Outcome,
}

#[derive(Default, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    pub(super) as_of: u64,
    pub(super) runs: BTreeMap<String, Receipt>,
    games: BTreeMap<String, Game>,
    experiments: Vec<Experiment>,
    retired: Vec<Arm>,
    pub(super) history: History,
}

pub(super) struct Exposure {
    pub(super) game: String,
    pub(super) pin: ContentDigest,
    trial: Option<ContentDigest>,
}

impl Catalog {
    pub(super) fn validate(&self) -> Result<()> {
        let submitted: std::collections::BTreeSet<_> =
            self.runs.values().map(|r| &r.content_sha256).collect();
        if self.games.len() > 64
            || self.runs.len() > 8192
            || submitted.len() != self.runs.len()
            || self.experiments.len() > 32
            || self
                .runs
                .keys()
                .any(|id| id.parse::<meerkat_mob::RunId>().is_err())
        {
            return Err("invalid studio catalog".into());
        }
        let valid = |a: &Arm| {
            a.replays <= a.visits && a.visits < (1 << 53) && submitted.contains(&a.content_sha256)
        };
        for g in self.games.values() {
            if !valid(&g.live)
                || g.last_visit > self.as_of
                || g.previous
                    .as_ref()
                    .is_some_and(|(a, stamp)| !valid(a) || *stamp > self.as_of)
            {
                return Err("invalid studio aggregate".into());
            }
            if let Some(t) = &g.trial {
                let size = u64::from(t.sample_per_arm);
                if !valid(&t.control)
                    || !valid(&t.candidate)
                    || t.control.content_sha256 != g.live.content_sha256
                    || t.candidate.content_sha256 == g.live.content_sha256
                    || !(5..=10000).contains(&size)
                    || !(1..=10000).contains(&t.min_lift_bps)
                    || t.candidate_last_visit > self.as_of
                    || t.control.visits > size
                    || t.candidate.visits > size
                    || t.full() != (t.control.visits == size && t.candidate.visits == size)
                {
                    return Err("invalid studio trial".into());
                }
            }
        }
        Ok(())
    }

    pub(super) fn served(&self) -> impl Iterator<Item = &ContentDigest> {
        self.games.values().flat_map(|g| {
            std::iter::once(&g.live.content_sha256)
                .chain(g.trial.as_ref().map(|t| &t.candidate.content_sha256))
        })
    }

    pub(super) fn menu(&self) -> Value {
        Value::Array(
            self.games
                .iter()
                .map(|(key, g)| json!({"game":key,"title":g.title}))
                .collect(),
        )
    }

    // Selection and the producer report use the same host clock. The last
    // observation stays fixed while individual games age out of the ranking.
    fn eligible(&self, now: u64) -> impl Iterator<Item = (&String, &Game)> {
        self.games.iter().filter(move |(_, g)| {
            g.live.visits > 0
                && g.trial.is_none()
                && now
                    .checked_sub(g.last_visit)
                    .is_some_and(|age| age <= 86_400)
        })
    }

    pub(super) fn eligibility_changed(&self, before: u64, now: u64) -> bool {
        let keys = |stamp| self.eligible(stamp).map(|(key, _)| key);
        !keys(before).eq(keys(now))
    }

    fn leader(&self, now: u64) -> Option<(&String, &Game)> {
        let (name, first) = self.eligible(now).max_by_key(|(_, g)| g.live.visits)?;
        self.eligible(now)
            .all(|(other, g)| name == other || g.live.visits < first.live.visits)
            .then_some((name, first))
    }

    pub(super) fn selected(&self, now: u64) -> Option<&ContentDigest> {
        self.leader(now).map(|(_, g)| &g.live.content_sha256)
    }

    pub(super) fn view(&self) -> Value {
        let games: Vec<_> = self
            .games
            .iter()
            .map(|(key, g)| {
                json!({
                    "game": key, "title":g.title, "content_sha256":g.live.content_sha256,
                    "visits":g.live.visits, "replays":g.live.replays,
                    "rollback_sha256":g.previous.as_ref().map(|(a,_)| &a.content_sha256),
                    "trial":g.trial.as_ref().map(Trial::view),
                })
            })
            .collect();
        json!({"games":games,"experiments":self.experiments})
    }

    pub(super) fn preview(&self) -> Value {
        let mut view = self.view();
        for (index, g) in self.games.values().enumerate() {
            if let Some(t) = &g.trial {
                let trial = &mut view["games"][index]["trial"];
                trial["sample_per_arm"] = json!(t.sample_per_arm);
                trial["min_lift_bps"] = json!(t.min_lift_bps);
            }
        }
        view
    }

    pub(super) fn report(&self, now: u64) -> Value {
        let games: Vec<_> = self
            .eligible(now)
            .map(|(key, g)| {
                json!({
                    "game":key, "content_sha256":g.live.content_sha256,
                    "visits":g.live.visits, "replays":g.live.replays
                })
            })
            .collect();
        let selected = self
            .leader(now)
            .map(|(key, g)| json!({"game":key,"content_sha256":g.live.content_sha256}));
        json!({"operation":"analytics.read","resource":"arcade-usage","purpose":"game-improvement",
            "as_of_unix":self.as_of, "data":{"games":games,"selected":selected,
                "experiments":self.experiments.iter().rev().take(8).collect::<Vec<_>>()}})
    }

    pub(super) fn publish(
        &mut self,
        policy: &Policy,
        run: String,
        receipt: Receipt,
        html: &str,
        now: u64,
    ) -> Result<()> {
        let pin = &receipt.content_sha256;
        if self.runs.values().any(|r| r.content_sha256 == *pin) {
            return Err("studio already received this build".into());
        }
        if self.runs.len() >= 8192 {
            return Err("studio archive full".into());
        }
        if let Some(base) = &receipt.base {
            if self.selected(now) != Some(base) {
                return Err("studio selection changed or expired".into());
            }
            let (key, g) = self
                .games
                .iter_mut()
                .find(|(_, g)| g.live.content_sha256 == *base)
                .ok_or("studio game unavailable")?;
            self.history
                .update(run.clone(), "improve", Some((key, pin)), Outcome::Trial);
            g.trial = Some(Trial {
                control: Arm::new(base.clone()),
                candidate: Arm::new(pin.clone()),
                min_lift_bps: policy.min_lift_bps,
                sample_per_arm: policy.sample_per_arm,
                decide_after: None,
                candidate_last_visit: 0,
            });
        } else {
            let name = format!("game-{}", &pin.as_str()[..16]);
            if self.games.len() >= 64 || self.games.contains_key(&name) {
                return Err("studio lineup full or repeated".into());
            }
            let title = html
                .split_once("<title>")
                .and_then(|(_, s)| s.split_once("</title>"))
                .map(|(title, _)| title.trim())
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 80
                        && s.chars()
                            .all(|c| c.is_alphanumeric() || " !?'-.,:".contains(c))
                })
                .unwrap_or(&name)
                .to_owned();
            self.history.update(
                run.clone(),
                "prototype",
                Some((&name, pin)),
                Outcome::Delivered,
            );
            self.games.insert(
                name,
                Game {
                    title,
                    live: Arm::new(pin.clone()),
                    previous: None,
                    trial: None,
                    last_visit: 0,
                },
            );
        }
        self.runs.insert(run, receipt);
        Ok(())
    }

    pub(super) fn launch(&mut self, key: &str, coin: bool, now: u64) -> Result<Exposure> {
        let g = self.games.get_mut(key).ok_or("unknown game")?;
        let mut trial = None;
        let mut pin = g.live.content_sha256.clone();
        if let Some(t) = g.trial.as_mut().filter(|t| !t.full()) {
            let size = u64::from(t.sample_per_arm);
            trial = Some(t.candidate.content_sha256.clone());
            if t.control.visits == size || (coin && t.candidate.visits < size) {
                pin = t.candidate.content_sha256.clone();
                t.candidate.visits += 1;
                t.candidate_last_visit = now;
            } else {
                t.control.visits += 1;
            }
            if t.control.visits == size && t.candidate.visits == size {
                t.decide_after = Some(now + REPLAY_SECONDS);
            }
        }
        if pin == g.live.content_sha256 {
            g.live.visits += 1;
            g.last_visit = now;
        }
        self.as_of = now;
        Ok(Exposure {
            game: key.to_owned(),
            pin,
            trial,
        })
    }

    pub(super) fn replay(&mut self, exposure: &Exposure, now: u64) -> Result<()> {
        let g = self.games.get_mut(&exposure.game).ok_or("unknown game")?;
        if let Some(pin) = &exposure.trial {
            let t = g
                .trial
                .as_mut()
                .filter(|t| t.candidate.content_sha256 == *pin)
                .ok_or("trial closed")?;
            if *pin == exposure.pin {
                t.candidate.replays += 1;
            } else {
                t.control.replays += 1;
            }
        }
        if g.live.content_sha256 == exposure.pin {
            g.live.replays += 1;
        } else if exposure.trial.is_none() {
            return Err("game changed".into());
        }
        self.as_of = now;
        Ok(())
    }

    fn record(&mut self, key: &str, trial: Trial, outcome: Outcome) {
        self.history.amend(&trial.candidate.content_sha256, outcome);
        self.experiments.push(Experiment {
            game: key.to_owned(),
            control: trial.control,
            candidate: trial.candidate,
            outcome,
        });
        if self.experiments.len() > 32 {
            self.experiments.remove(0);
        }
    }

    pub(super) fn compatible(&self, policy: &Policy) -> bool {
        self.games.values().all(|g| {
            g.trial.as_ref().is_none_or(|t| {
                t.sample_per_arm == policy.sample_per_arm && t.min_lift_bps == policy.min_lift_bps
            })
        })
    }

    pub(super) fn mature(&mut self, now: u64) -> bool {
        let mut results = Vec::new();
        for (key, g) in &mut self.games {
            if let Some(trial) = g
                .trial
                .take_if(|t| t.decide_after.is_some_and(|end| end <= now))
            {
                let outcome = if trial.promote() {
                    g.previous = Some((
                        std::mem::replace(&mut g.live, trial.candidate.clone()),
                        g.last_visit,
                    ));
                    g.last_visit = trial.candidate_last_visit;
                    Outcome::Promoted
                } else {
                    Outcome::Retained
                };
                results.push((key.clone(), trial, outcome));
            }
        }
        let changed = !results.is_empty();
        for (key, trial, outcome) in results {
            self.record(&key, trial, outcome);
        }
        changed
    }

    pub(super) fn retire(&mut self, key: &str, current: &ContentDigest) -> Result<()> {
        let g = self.games.get(key).ok_or("unknown game")?;
        if g.live.content_sha256 != *current || g.trial.is_some() {
            return Err("studio game changed or still in trial".into());
        }
        self.retired.push(g.live.clone());
        self.games.remove(key);
        self.history.amend(current, Outcome::Retired);
        Ok(())
    }

    pub(super) fn rollback(
        &mut self,
        key: &str,
        current: &ContentDigest,
        restore: &ContentDigest,
    ) -> Result<()> {
        let g = self.games.get_mut(key).ok_or("unknown game")?;
        if let Some(trial) = &g.trial {
            if trial.candidate.content_sha256 != *current || g.live.content_sha256 != *restore {
                return Err("studio trial changed".into());
            }
            let trial = g.trial.take().ok_or("missing trial")?;
            self.record(key, trial, Outcome::RolledBack);
        } else {
            if g.live.content_sha256 != *current
                || g.previous.as_ref().map(|(a, _)| &a.content_sha256) != Some(restore)
            {
                return Err("studio release changed".into());
            }
            self.history.amend(current, Outcome::RolledBack);
            (g.live, g.last_visit) = g.previous.take().ok_or("no prior studio release")?;
            if let Some(entry) = self
                .experiments
                .iter_mut()
                .rev()
                .find(|entry| entry.candidate.content_sha256 == *current)
            {
                entry.outcome = Outcome::RolledBack;
            }
        }
        Ok(())
    }
}
