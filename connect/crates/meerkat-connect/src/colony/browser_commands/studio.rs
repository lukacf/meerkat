//! The owner delegates a bounded delivery policy for this deployment.
//! The browser selects limits. It cannot submit a policy, run, URL or build.
use super::{Effect, Host, Plan, Result, Review, STALE, daily, schedule_view};
use crate::{
    ContentDigest,
    studio::{Policy, Studio},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    net::SocketAddrV4,
    time::{SystemTime, UNIX_EPOCH},
};

const UNAVAILABLE: &str = "This deployment has no reviewed studio and usage report.";
const INVALID: &str =
    "Check the private IPv4 address, port, duration, release limit and experiment thresholds.";
const UNKNOWN: &str = "Studio state unavailable. Check the running colony before trying again.";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Start {
    listen: SocketAddrV4,
    days: u32,
    max_releases: u32,
    sample_per_arm: u32,
    min_lift_bps: u32,
    // A delayed confirmation cannot extend the displayed deadline.
    #[serde(skip, default = "now")]
    offered_unix: u64,
}

pub(super) enum Decision {
    Start(Policy, Value),
    Stop,
    Retire {
        game: String,
        current: ContentDigest,
    },
    Rollback {
        game: String,
        current: ContentDigest,
        restore: ContentDigest,
    },
}

fn owner(review: &Review) -> Result<&Studio> {
    review.studio.as_ref().ok_or(UNAVAILABLE)
}

// The player URL carries access. Never return it in automatic refreshes,
// schedule reviews or game confirmations.
pub(super) fn controls(review: &Review, controls: &mut Value) {
    if let Some(studio) = &review.studio {
        controls["studio"] = match studio.approval(&review.flows.binding) {
            Some(id) => json!({"active":true,"id":id}),
            None => json!({"active":false}),
        };
    }
}

pub(super) fn status(review: &Review) -> Result<Value> {
    let status = owner(review)?.status().map_err(|_| UNKNOWN)?;
    if status["active"] == true && status["policy"]["binding"] != review.flows.binding {
        return Err(STALE);
    }
    Ok(status)
}

impl Start {
    fn policy(&self, binding: &str) -> Result<Policy> {
        if !(1..=31).contains(&self.days) {
            return Err(INVALID);
        }
        let policy = Policy {
            binding: binding.to_owned(),
            listen: self.listen,
            expires_unix: self
                .offered_unix
                .checked_add(86400 * u64::from(self.days))
                .ok_or(INVALID)?,
            max_releases: self.max_releases,
            sample_per_arm: self.sample_per_arm,
            min_lift_bps: self.min_lift_bps,
        };
        policy.validate().map_err(|_| INVALID)?;
        Ok(policy)
    }

    pub(super) async fn plan(&self, host: &Host<'_>) -> Result<Plan<'static>> {
        let review = host.review;
        let studio = owner(review)?;
        let policy = self.policy(&review.flows.binding)?;
        if studio.approval(&policy.binding).is_some() {
            return Err("Stop the current studio before reviewing a new approval.");
        }
        let mut schedules = Vec::new();
        for row in host.calendar()?.list().await.map_err(|_| super::CALENDAR)? {
            if !daily::current(review, &row.target) {
                continue;
            }
            // A calendar label alone must never hide a scheduled publisher
            // or make an unrelated workflow appear eligible for delivery.
            let target: Value = serde_json::from_str(daily::workflow(&row.target).ok_or(STALE)?)
                .map_err(|_| STALE)?;
            let flow = target["request"]["flow_id"].as_str().ok_or(STALE)?;
            if row.config.name.as_deref() != Some(flow) {
                return Err(STALE);
            }
            if matches!(flow, "prototype" | "improve") {
                schedules.push(schedule_view(review, &row));
            }
        }
        schedules.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        let preview = studio.preview(&policy.binding).map_err(|_| UNKNOWN)?;
        host.check()?;
        Ok(Plan {
            summary: "Serve saved games and resume experiments. Allow existing and future scheduled prototype and improve runs to publish untrusted HTML after an independent source review, without another owner prompt. Anyone with the player link and network access can play over HTTP. The host records aggregate plays and replays, shares game source and counts with the producer and can promote variants automatically. Approval ends on stop, host restart or expiry.",
            details: json!({
                "operation":"studio_start","policy":policy,"days":self.days,"preview":preview,
                "schedules":schedules,"workflows":review.flows.report(),"publications":review.publications,
            }),
            account: None,
            effect: Effect::Studio(Decision::Start(policy, preview)),
        })
    }
}

pub(super) fn stop(review: &Review) -> Result<Plan<'static>> {
    let id = owner(review)?
        .approval(&review.flows.binding)
        .ok_or(STALE)?;
    Ok(Plan {
        summary: "Stop serving games and revoke automated publication. Keep saved games, analytics and schedules. Scheduled workflows can still run and incur costs.",
        details: json!({"operation":"studio_stop","id":id}),
        account: None,
        effect: Effect::Studio(Decision::Stop),
    })
}

pub(super) fn rollback(
    review: &Review,
    game: &str,
    current: &ContentDigest,
) -> Result<Plan<'static>> {
    rollback_plan(&status(review)?, game, current)
}

fn active_game<'a>(status: &'a Value, game: &str) -> Result<(&'a str, &'a Value)> {
    let id = status["id"]
        .as_str()
        .filter(|_| status["active"] == true)
        .ok_or(STALE)?;
    let mut matches = status["games"]
        .as_array()
        .ok_or(STALE)?
        .iter()
        .filter(|g| g["game"] == game);
    let row = matches.next().ok_or(STALE)?;
    if matches.next().is_some() {
        return Err(STALE);
    }
    Ok((id, row))
}

pub(super) fn retire(
    review: &Review,
    game: &str,
    current: &ContentDigest,
) -> Result<Plan<'static>> {
    retire_plan(&status(review)?, game, current)
}

fn retire_plan(status: &Value, game: &str, current: &ContentDigest) -> Result<Plan<'static>> {
    let (id, row) = active_game(status, game)?;
    if row["content_sha256"] != current.as_str() {
        return Err(STALE);
    }
    if row.get("trial") != Some(&Value::Null) {
        return Err("Finish or roll back this game's comparison before retiring it.");
    }
    Ok(Plan {
        summary: "Remove this game from the player and active reports. Keep the final build's aggregate counts and delivery receipts on disk. This frees a lineup slot and leaves schedules and the release budget unchanged.",
        details: json!({"operation":"studio_retire","id":id,"game":game,"current":current}),
        account: None,
        effect: Effect::Studio(Decision::Retire {
            game: game.to_owned(),
            current: current.clone(),
        }),
    })
}

fn rollback_plan(status: &Value, game: &str, current: &ContentDigest) -> Result<Plan<'static>> {
    let (id, row) = active_game(status, game)?;
    let (selected, previous) = if row["trial"].is_null() {
        (&row["content_sha256"], &row["rollback_sha256"])
    } else {
        (
            &row["trial"]["candidate"]["content_sha256"],
            &row["content_sha256"],
        )
    };
    let restore = ContentDigest::parse(previous.as_str().ok_or(STALE)?).map_err(|_| STALE)?;
    if selected.as_str() != Some(current.as_str()) || &restore == current {
        return Err(STALE);
    }
    Ok(Plan {
        summary: "Withdraw this variant and serve the selected earlier version. Keep studio approval active. Future scheduled runs can propose new variants.",
        details: json!({"operation":"studio_rollback","id":id,"game":game,"current":current,"restore":restore}),
        account: None,
        effect: Effect::Studio(Decision::Rollback {
            game: game.to_owned(),
            current: current.clone(),
            restore,
        }),
    })
}

impl Decision {
    pub(super) async fn apply(self, review: &Review) -> Result<String> {
        let studio = owner(review)?;
        Ok(match self {
            Self::Start(policy,preview) => {
                studio.start(policy,&preview).await.map_err(|_| "Studio start unconfirmed. Check the address, saved games and any unfinished trial settings before reviewing again.")?;
                "Studio started. Open studio status to get the player link."
            }
            Self::Stop => {
                studio.stop();
                "Studio stopped. Schedules are unchanged."
            }
            Self::Retire {game,current} => {
                studio.retire(&game,&current).map_err(|_| "Retirement unconfirmed. Refresh studio status and check the live game.")?;
                "Game retired. Final build counts and receipts are saved."
            }
            Self::Rollback {game,current,restore} => {
                studio.rollback(&game,&current,&restore).map_err(|_| "Rollback unconfirmed. Refresh studio status and check the live game.")?;
                "Variant withdrawn. The earlier version is live."
            }
        }.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser_commands::{Commands, Request};
    use uuid::Uuid;

    fn selection() -> Value {
        json!({"action":"studio_start","listen":"127.0.0.1:0","days":2,
            "max_releases":4,"sample_per_arm":25,"min_lift_bps":500})
    }

    fn start(value: Value) -> Start {
        let Request::StudioStart(start) = serde_json::from_value(value).unwrap() else {
            panic!("expected studio selection")
        };
        start
    }

    #[test]
    fn the_browser_cannot_supply_a_deadline_deployment_or_game_bytes() {
        let binding = ContentDigest::of_bytes(b"deployment").to_string();
        let selected = start(selection());
        let policy = selected.policy(&binding).unwrap();
        assert_eq!(policy.expires_unix, selected.offered_unix + 2 * 86400);
        assert_eq!(policy.binding, binding);
        assert_eq!(selected.policy(&binding).unwrap(), policy);
        for request in [
            selection(),
            json!({"action":"studio_status"}),
            json!({"action":"studio_stop"}),
            json!({"action":"studio_retire","game":"first","current":binding}),
            json!({"action":"studio_rollback","game":"first","current":binding}),
        ] {
            serde_json::from_value::<Request>(request.clone()).unwrap();
            for field in [
                "id",
                "url",
                "restore",
                "preview",
                "html",
                "policy",
                "binding",
                "run_id",
                "expires_unix",
                "offered_unix",
                "approval",
                "params",
            ] {
                let mut forged = request.clone();
                forged[field] = json!(1);
                assert!(
                    serde_json::from_value::<Request>(forged).is_err(),
                    "{field}"
                );
            }
        }
        for (key, value) in [
            ("days", json!(0)),
            ("days", json!(32)),
            ("listen", json!("0.0.0.0:8080")),
            ("listen", json!("127.0.0.1:80")),
            ("max_releases", json!(65)),
            ("sample_per_arm", json!(4)),
            ("min_lift_bps", json!(0)),
        ] {
            let mut invalid = selection();
            invalid[key] = value;
            assert!(start(invalid).policy(&binding).is_err());
        }
    }

    #[test]
    fn only_the_two_studio_flows_reserve_the_studio_input() {
        let (mut review, _, _) = crate::release_run::tests::fixture();
        let params = r#"{"studio":"design"}"#;
        assert!(review.activation("prototype", params).is_some());
        let dir = tempfile::tempdir().unwrap();
        review.studio = Some(Studio::new(dir.path()));
        assert!(review.studio_flow("prototype"));
        assert!(review.studio_flow("improve"));
        assert!(!review.studio_flow("briefing"));
        assert!(review.activation("prototype", params).is_none());
        assert!(
            review
                .activation("prototype", r#"{"studio":null}"#)
                .is_none()
        );
        assert!(review.activation("prototype", "{}").is_some());
    }

    #[test]
    fn retirement_requires_the_same_live_game_and_no_trial() {
        let current = ContentDigest::of_bytes(b"live");
        let id = Uuid::new_v4();
        let mut state = json!({"active":true,"id":id,"url":"private","games":[
            {"game":"one","content_sha256":current,"trial":null}
        ]});
        let plan = retire_plan(&state, "one", &current).unwrap();
        assert_eq!(
            plan.details,
            json!({"operation":"studio_retire","id":id,"game":"one","current":current})
        );
        assert!(retire_plan(&state, "other", &current).is_err());
        assert!(retire_plan(&state, "one", &ContentDigest::of_bytes(b"old")).is_err());
        let mut commands = Commands::default();
        commands.offer(
            Request::StudioRetire {
                game: "one".into(),
                current: current.clone(),
            },
            plan,
        );
        state["id"] = json!(Uuid::new_v4());
        assert!(
            commands
                .pending
                .take()
                .unwrap()
                .validate(retire_plan(&state, "one", &current).unwrap())
                .is_err()
        );
        state["games"][0]["trial"] = json!({"candidate":{"content_sha256":"other"}});
        assert!(retire_plan(&state, "one", &current).is_err());
        state["games"][0].as_object_mut().unwrap().remove("trial");
        assert!(retire_plan(&state, "one", &current).is_err());
    }

    #[test]
    fn rollback_binds_the_approval_and_both_pins_without_disclosing_the_player_link() {
        let live = ContentDigest::of_bytes(b"live");
        let old = ContentDigest::of_bytes(b"old");
        let trial = ContentDigest::of_bytes(b"trial");
        let id = Uuid::new_v4();
        let mut state = json!({"active":true,"id":id,"url":"private","games":[
            {"game":"one","content_sha256":live,"rollback_sha256":old,"trial":null}
        ]});
        let plan = rollback_plan(&state, "one", &live).unwrap();
        assert_eq!(
            plan.details,
            json!({"operation":"studio_rollback","game":"one","id":id,
            "current":live,"restore":old})
        );
        assert!(rollback_plan(&state, "other", &live).is_err());
        assert!(rollback_plan(&state, "one", &old).is_err());
        state["games"][0]["trial"] = json!({"candidate":{"content_sha256":trial}});
        assert!(rollback_plan(&state, "one", &live).is_err());
        let plan = rollback_plan(&state, "one", &trial).unwrap();
        assert_eq!(plan.details["restore"], live.as_str());
        for field in ["id", "content_sha256"] {
            let mut changed = state.clone();
            if field == "id" {
                changed["id"] = json!(Uuid::new_v4());
            } else {
                changed["games"][0][field] = json!(old);
            }
            let mut commands = Commands::default();
            commands.offer(
                Request::StudioRollback {
                    game: "one".to_owned(),
                    current: trial.clone(),
                },
                rollback_plan(&state, "one", &trial).unwrap(),
            );
            let new = rollback_plan(&changed, "one", &trial).unwrap();
            assert!(commands.pending.take().unwrap().validate(new).is_err());
        }
    }

    #[tokio::test]
    async fn controls_hide_the_player_url_and_stop_cannot_revoke_a_new_approval() {
        let mut review = Review::default();
        let mut controls_view = json!({});
        controls(&review, &mut controls_view);
        assert!(controls_view.get("studio").is_none());
        assert!(stop(&review).is_err());
        let dir = tempfile::tempdir().unwrap();
        let studio = Studio::new(&dir.path().canonicalize().unwrap());
        review.studio = Some(studio.clone());
        review.flows.binding = ContentDigest::of_bytes(b"team").to_string();
        let policy = start(selection()).policy(&review.flows.binding).unwrap();
        let preview = studio.preview(&policy.binding).unwrap();
        let open = || Decision::Start(policy.clone(), preview.clone()).apply(&review);
        assert_eq!(status(&review).unwrap(), json!({"active":false}));
        open().await.unwrap();
        let state = status(&review).unwrap();
        assert!(state["url"].is_string());
        assert_eq!(state["deliveries"], json!([]));
        let run = meerkat_mob::RunId::new();
        studio.delivery(
            &review.flows.binding,
            &run,
            "improve",
            crate::studio::Outcome::Skipped,
        );
        assert_eq!(
            status(&review).unwrap()["deliveries"],
            json!([{
                "run_id":run, "flow":"improve", "game":null, "content_sha256":null, "outcome":"skipped",
            }])
        );
        let mut changed = review.clone();
        changed.flows.binding = ContentDigest::of_bytes(b"another deployment").to_string();
        assert!(status(&changed).is_err());
        controls(&review, &mut controls_view);
        assert_eq!(
            controls_view,
            json!({"studio":{"active":true,"id":state["id"]}})
        );
        let mut commands = Commands::default();
        let offer = commands.offer(Request::StudioStop {}, stop(&review).unwrap());
        assert_eq!(
            offer["details"],
            json!({"operation":"studio_stop","id":state["id"]})
        );
        studio.stop();
        open().await.unwrap();
        assert!(
            commands
                .pending
                .take()
                .unwrap()
                .validate(stop(&review).unwrap())
                .is_err()
        );
        assert_eq!(status(&review).unwrap()["active"], true);
        let Effect::Studio(decision) = stop(&review).unwrap().effect else {
            panic!("expected stop")
        };
        decision.apply(&review).await.unwrap();
        assert_eq!(status(&review).unwrap(), json!({"active":false}));
    }
}
