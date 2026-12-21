//! Recent destination outcomes, distinct from Core's workflow status.
//! The full set of successful run receipts stays in the catalog for dedup.
use super::ContentDigest;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Running,
    Skipped,
    Failed,
    Delivered,
    Trial,
    Promoted,
    Retained,
    RolledBack,
    Retired,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    run_id: String,
    flow: String,
    game: Option<String>,
    content_sha256: Option<ContentDigest>,
    outcome: Outcome,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct History(Vec<Delivery>);

impl History {
    pub(super) fn update(
        &mut self,
        run_id: String,
        flow: &str,
        build: Option<(&str, &ContentDigest)>,
        outcome: Outcome,
    ) {
        self.0.retain(|d| d.run_id != run_id);
        self.0.insert(
            0,
            Delivery {
                run_id,
                flow: flow.to_owned(),
                game: build.map(|(game, _)| game.to_owned()),
                content_sha256: build.map(|(_, pin)| pin.clone()),
                outcome,
            },
        );
        self.0.truncate(16);
    }

    pub(super) fn amend(&mut self, pin: &ContentDigest, outcome: Outcome) {
        if let Some(delivery) = self
            .0
            .iter_mut()
            .find(|d| d.content_sha256.as_ref() == Some(pin))
        {
            delivery.outcome = outcome;
        }
    }

    pub(super) fn interrupt(&mut self) {
        for row in &mut self.0 {
            if row.outcome == Outcome::Running {
                row.outcome = Outcome::Failed;
            }
        }
    }
}
