//! A shutdown before a reopen over the same state directory in one process.

use meerkat_meta::UnifiedRuntime;
use std::time::Duration;

/// Shuts `runtime` down before a reopen over the same state in this process.
/// The shutdown stands the durable child root down within its terminal
/// window; a loaded host can outrun that window, and the root then stays
/// claimed until a later stand-down releases it, so a reopen here would be
/// refused with `AlreadyClaimed`. Stand down again, bounded, until the root
/// is released; a stand-down that never releases fails here with its outcome.
pub async fn shut_down_for_reopen(runtime: &UnifiedRuntime) {
    let mut outcome = runtime.shutdown().await.child_mob_stand_down;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !child_root_released(&outcome) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        outcome = runtime.mob_runtime().stand_down_child_mobs(deadline).await;
    }
    assert!(
        child_root_released(&outcome),
        "the durable child root is released before the reopen: {outcome:?}"
    );
}

fn child_root_released(outcome: &meerkat_meta::ChildMobStandDownOutcome) -> bool {
    matches!(
        outcome,
        meerkat_meta::ChildMobStandDownOutcome::Released { .. }
            | meerkat_meta::ChildMobStandDownOutcome::NotConfigured
    )
}
