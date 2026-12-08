//! A MOB A MEMBER CREATED, AFTER ITS PARENT WAS UNLOADED AND LOADED AGAIN.
//!
//! While the session that seated a member lives, the parent mob's own
//! observation holds that member's operation and answers `unknown` with
//! `owned_mob_members_unread`, and the surface composes an answer over the
//! mob the member sits in. That operation does not outlive the session's
//! registration: once the parent mob was unloaded and loaded again its own
//! observation reads `idle`, whatever the mob its member created is doing.
//! What still says whose that mob is, is its creation record, written once
//! when the member created it.
//!
//! These rows state what `mob/standing` answers for the parent after such
//! a reload: never a bare `idle` while a mob one of its members created
//! was not read, or is busy. They also state what the agent tool answers
//! for a caller that may not view the mobs below: the mob's own admission
//! with the members its members seat left out, the same bytes whether a
//! mob below exists or not, before a reload and after it.

use super::*;
use crate::tests::HANG_GUARD;

/// Unload passes until the host holds every one of `mobs` as not loaded.
async fn unload(state: &Arc<MobMcpState>, mobs: &[&MobId]) {
    let unloaded = tokio::time::timeout(HANG_GUARD, async {
        loop {
            let pass = state.unload_idle_mobs_for_tests().await;
            let dormant = state.mob_inventory().await.expect("inventory").dormant;
            println!("ROW an unload pass unloaded {pass:?}; not loaded now: {dormant:?}");
            if mobs.iter().all(|mob| dormant.contains(mob)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(unloaded.is_ok(), "the mobs were never all unloaded");
}

/// Load `mob` again, as any call that needs its handle does.
async fn load(state: &Arc<MobMcpState>, mob: &MobId) {
    state.handle_for(mob).await.expect("the mob loads again");
}

/// Whether the host holds `mob` as not loaded now.
async fn not_loaded(state: &Arc<MobMcpState>, mob: &MobId) -> bool {
    let inventory = state.mob_inventory().await.expect("inventory");
    inventory.dormant.contains(mob) && !inventory.managed.iter().any(|(id, _)| id == mob)
}

/// An answer that says `idle` with no mark: the mob's own word alone.
fn bare_idle(words: &serde_json::Value) -> bool {
    words["standing"] == json!("idle") && words.get("composed").is_none()
}

/// Ask `ask` until `wanted` holds of the answer.
///
/// One ask can take as long as the product gives one answer
/// ([`crate::MOB_STANDING_ANSWER_BOUND`]) and then say `unknown`, so the
/// guard has to outlast a stretch in which no read gets through.
async fn asked_until<Asked>(
    when: &str,
    mut ask: impl FnMut() -> Asked,
    wanted: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value
where
    Asked: std::future::Future<Output = serde_json::Value>,
{
    let mut last = serde_json::Value::Null;
    let settled = tokio::time::timeout(HANG_GUARD, async {
        loop {
            let words = ask().await;
            if wanted(&words) {
                break words;
            }
            last = words;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let Ok(words) = settled else {
        panic!("{when}: never answered so; last answer: {last}");
    };
    println!("ROW {when}: {words}");
    words
}

/// Whether `words` is the answer of a standing read that ran past the bound
/// the product gives one answer ([`crate::MOB_STANDING_ANSWER_BOUND`]):
/// `unknown` with the cause `observation_timed_out`. It is a true answer, and
/// on a starved host a read that would have finished gets it.
fn read_ran_out_of_time(words: &serde_json::Value) -> bool {
    words["causes"]
        .as_array()
        .is_some_and(|causes| causes.contains(&json!("observation_timed_out")))
}

/// The answer of a read that finished: `ask` is asked again while its answer
/// is that the read ran out of time ([`read_ran_out_of_time`]). A row that
/// judges one answer judges this one, whatever it is.
async fn answer_of_a_finished_read<Asked>(
    when: &str,
    ask: impl FnMut() -> Asked,
) -> serde_json::Value
where
    Asked: std::future::Future<Output = serde_json::Value>,
{
    asked_until(when, ask, |words| !read_ran_out_of_time(words)).await
}

/// [`asked_until`] of `mob/standing` for `mob`. Every answer on the way is
/// judged: a bare `idle` fails the row at once, since no answer of
/// `mob/standing` in these rows may be one.
async fn standing_until(
    state: &Arc<MobMcpState>,
    mob: &MobId,
    when: &str,
    wanted: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    asked_until(
        when,
        || async move {
            let words = composed_words(state, mob).await;
            assert!(
                !bare_idle(&words),
                "{when}: a bare idle, the mob's own word alone: {words}"
            );
            words
        },
        wanted,
    )
    .await
}

/// `unknown` with exactly the one cause, and no mark.
fn unknown_with_the_one_cause(words: &serde_json::Value) -> bool {
    words["standing"] == json!("unknown")
        && words["causes"] == json!(["owned_mob_members_unread"])
        && words.get("composed").is_none()
}

/// A composed answer `standing` over a mob whose own observation read
/// `idle`.
fn composed_over_an_idle_mob(words: &serde_json::Value, standing: &str) -> bool {
    words["standing"] == json!(standing)
        && words["composed"]["own_standing"] == json!("idle")
        && words["composed"].get("own_causes").is_none()
        && words.get("causes").is_none()
}

async fn destroy_all(state: &Arc<MobMcpState>) {
    for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
        if state.mob_destroy(&mob_id).await.is_err() {
            let _ = handle.shutdown().await;
        }
    }
}

/// THE DECISION OVER A MOB THAT READS IDLE BY ITSELF. Its own observation
/// matched every operation under its sessions; a mob below it was found
/// by that mob's creation record. A quiet mob below that held still
/// composes `idle`, a busy one `busy`. Nothing is composed when no mob
/// was found below (the mob's own `idle` stands), nor over a mob below
/// that was not read, that reads `unknown` by another cause, or that did
/// not hold still.
#[tokio::test]
async fn the_decision_over_an_idle_mob_reads_the_mobs_found_below_it() {
    let quiet = &quiet().await;
    let s = Sessions::new();
    let asked = || {
        held_still(
            None,
            quiet,
            &[&s.planner, &s.worker],
            &[Some(&s.planner), Some(&s.worker)],
        )
    };
    let helper = || held_still(Some(&s.planner), quiet, &[&s.helper], &[Some(&s.helper)]);

    let quiet_below = vec![asked(), helper()];
    println!("ROW idle over a quiet mob: {:?}", compose(&quiet_below));
    assert_eq!(compose(&quiet_below), Some(ComposedStanding::Idle));

    // A busy mob as the first round reads it, which ends the read: no
    // second round ran.
    let mut asked_once = asked();
    asked_once.second = None;
    asked_once.held_still = false;
    let busy_below = vec![asked_once, busy_leaf(&s.planner, quiet, &[&s.helper])];
    println!("ROW idle over a busy mob: {:?}", compose(&busy_below));
    assert_eq!(compose(&busy_below), Some(ComposedStanding::Busy));

    println!("ROW idle, no mob below: {:?}", compose(&[asked()]));
    assert_eq!(compose(&[asked()]), None);

    let not_read = TreeMob {
        owner: Some(s.planner.clone()),
        ..TreeMob::default()
    };
    assert_eq!(compose(&[asked(), not_read]), None);

    let mut unknown_below = helper();
    unknown_below.first = Some(unknown_otherwise(quiet));
    unknown_below.second = unknown_below.first;
    assert_eq!(compose(&[asked(), unknown_below]), None);

    let mut moved_below = helper();
    moved_below.held_still = false;
    assert_eq!(compose(&[asked(), moved_below]), None);

    let mut asked_moved = asked();
    asked_moved.held_still = false;
    assert_eq!(compose(&[asked_moved, helper()]), None);
}

/// A BUSY MOB BELOW, AFTER THE RELOAD. The planner of the launch's mob
/// created a helper mob and seated a member in it. Both mobs are unloaded
/// and loaded again, and the helper mob is then busy by its own
/// observation (a foreground owner holds it). `mob/standing` of the
/// launch's mob answers `busy` with the mark, its own `idle` beside it:
/// never a bare `idle`. Once the helper mob is let go, it answers `idle`
/// with the mark.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_mob_a_member_created_makes_its_parent_busy_after_a_reload() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "created-busy", "created-busy-helper").await;
    let before = composed_words(&state, &launch).await;
    println!("ROW before the reload, both quiet: {before}");
    assert_eq!(before["standing"], json!("idle"), "{before}");
    assert_eq!(
        before["composed"]["own_causes"],
        json!(["owned_mob_members_unread"]),
        "before the reload the launch's own observation names the member: {before}"
    );

    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    load(&state, &helper).await;

    let held = state
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .acquire_owner()
        .expect("a foreground owner of the helper mob");
    let helper_itself = composed_words(&state, &helper).await;
    println!("ROW after the reload, the helper mob itself, held: {helper_itself}");
    assert_eq!(helper_itself["standing"], json!("busy"), "{helper_itself}");

    standing_until(
        &state,
        &launch,
        "after the reload, the helper mob busy",
        |words| composed_over_an_idle_mob(words, "busy"),
    )
    .await;

    drop(held);
    standing_until(
        &state,
        &launch,
        "after the reload, the helper mob let go",
        |words| composed_over_an_idle_mob(words, "idle"),
    )
    .await;
    destroy_all(&state).await;
}

/// A MOB BELOW THAT IS NOT LOADED. As above, and only the launch's mob is
/// loaded again: the helper mob stays not loaded. `mob/standing` of the
/// launch's mob answers `unknown` with exactly `owned_mob_members_unread`
/// and no mark, never a bare `idle`: a mob that is not loaded is not a
/// quiet one. The read loads nothing: the helper mob is not loaded after
/// it. Once the helper mob is loaded, the answer is `idle` with the mark.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_a_member_created_that_is_not_loaded_keeps_its_parent_unknown() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "created-dormant", "created-dormant-helper").await;

    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    assert!(
        not_loaded(&state, &helper).await,
        "loading the launch's mob left the helper mob not loaded"
    );

    let answered = standing_until(
        &state,
        &launch,
        "after the reload, the helper mob not loaded",
        unknown_with_the_one_cause,
    )
    .await;
    assert!(answered["counts"].is_object(), "{answered}");
    assert!(
        not_loaded(&state, &helper).await,
        "the read loaded the helper mob"
    );

    load(&state, &helper).await;
    standing_until(
        &state,
        &launch,
        "after the reload, the helper mob loaded too",
        |words| composed_over_an_idle_mob(words, "idle"),
    )
    .await;
    destroy_all(&state).await;
}

/// BOTH LOADED AND QUIET AFTER THE RELOAD. `mob/standing` of the launch's
/// mob answers `idle` WITH the mark: the surface read the helper mob too,
/// and says so. The mob's own `idle`, which read no mob below, is in the
/// mark.
#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_mob_a_member_created_is_read_with_its_parent_after_a_reload() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "created-quiet", "created-quiet-helper").await;

    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    load(&state, &helper).await;

    let answered = standing_until(&state, &launch, "after the reload, both quiet", |words| {
        composed_over_an_idle_mob(words, "idle")
    })
    .await;
    assert!(answered["counts"].is_object(), "{answered}");
    destroy_all(&state).await;
}

/// AFTER A RESTART, FROM THE STORES ALONE. An earlier host had the planner
/// create a helper mob, unloaded both and went away. A new host over the
/// same stores has read nothing of them; a store that cannot be read lies
/// beside them. Only the launch's mob is asked for. `mob/standing` of the
/// launch's mob never answers a bare `idle`: the helper mob is found from
/// its creation record, which nothing but the read itself asks for here,
/// and while it is not loaded the answer is `unknown` with exactly the one
/// cause and no mark. The store that cannot be read is below no mob: it
/// changes nothing of the answer, and its own standing says what the host
/// holds it as. A lookup of the helper mob then loads it (the answer is
/// `idle` with the mark) or leaves it held before activation (the answer
/// stays `unknown` with the cause): never a bare `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_created_mob_is_found_from_its_store_after_a_restart() {
    let root = tempfile::tempdir().expect("tempdir");
    let (launch, helper) = {
        let earlier = on_demand_state(root.path());
        let mobs =
            planner_owning_a_quiet_helper(&earlier, "created-restart", "created-restart-helper")
                .await;
        unload(&earlier, &[&mobs.0, &mobs.1]).await;
        mobs
    };
    let broken = MobId::from("created-restart-broken");
    let mob_root = MobMcpState::persistent_mob_root(&root.path().join("mob-stores"));
    std::fs::write(
        MobMcpState::persistent_storage_path(&mob_root, &broken),
        b"not a sqlite database",
    )
    .expect("write a mob store that cannot be read");

    let state = on_demand_state(root.path());
    load(&state, &launch).await;
    let inventory = state.mob_inventory().await.expect("inventory");
    println!(
        "ROW the new host after loading the launch's mob: managed {:?}, not loaded {:?}, \
         quarantined {:?}",
        inventory
            .managed
            .iter()
            .map(|(mob_id, _)| mob_id.to_string())
            .collect::<Vec<_>>(),
        inventory.dormant,
        inventory.quarantined.len(),
    );
    // What the new host's own upkeep does with the helper mob's store
    // while this row reads is the host's: every answer on the way is
    // judged all the same, and none is a bare idle. An answer given while
    // the helper mob was not loaded before and after it is `unknown` with
    // the one cause.
    let dormant_before = not_loaded(&state, &helper).await;
    let answered = standing_until(
        &state,
        &launch,
        "after the restart, the launch's mob loaded alone",
        |words| unknown_with_the_one_cause(words) || composed_over_an_idle_mob(words, "idle"),
    )
    .await;
    if dormant_before && not_loaded(&state, &helper).await {
        assert!(
            unknown_with_the_one_cause(&answered),
            "the helper mob was not loaded: {answered}"
        );
    }
    let unreadable = composed_words(&state, &broken).await;
    println!("ROW the store that cannot be read, its own standing: {unreadable}");
    assert_ne!(unreadable["standing"], json!("idle"), "{unreadable}");
    assert_ne!(unreadable["standing"], json!("absent"), "{unreadable}");

    // A lookup of the helper mob on the new host loads it, or leaves it
    // held before activation (a mob a session created waits for that
    // session, and the new host has not woken the planner). Loaded, the
    // answer is `idle` with the mark; held, the mob is still found from
    // its record and not read, and the answer stays `unknown`.
    let looked_up = state.handle_for(&helper).await.map(|_| ());
    println!("ROW a lookup of the helper mob on the new host: {looked_up:?}");
    let answered = standing_until(
        &state,
        &launch,
        "after the restart, the helper mob looked up",
        |words| unknown_with_the_one_cause(words) || composed_over_an_idle_mob(words, "idle"),
    )
    .await;
    assert_eq!(
        looked_up.is_ok(),
        composed_over_an_idle_mob(&answered, "idle"),
        "{answered}"
    );
    destroy_all(&state).await;
}

/// What the tool of a caller that manages the launch's mob alone carries
/// for it, before and after a reload, when the planner created `helpers`
/// mobs: the standing as the tool gives it, as text. `scene` keeps the
/// mob ids of the scenes of one row apart; no answer holds a mob id.
async fn the_tools_answers_beside_unviewed_mobs(scene: &str, helpers: usize) -> (String, String) {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let launch = state
        .mob_create_definition(definition(&format!("created-unviewed-{scene}")))
        .await
        .expect("create the launch's mob");
    let planner = seat_a_planner(&state, &launch).await;
    let mut created = Vec::new();
    for helper in 0..helpers {
        let helper = format!("created-unviewed-{scene}-helper-{helper}");
        created.push(a_quiet_mob_created_with(&planner, &helper).await);
    }
    if helpers != 0 {
        composed_idle(&state, &launch, "the planner's mobs are quiet").await;
    }

    let asks = json!({ "mob_id": launch.as_str(), "include_standing": true });
    let tools = tools_managing(&state, &[&launch]).await;
    let before = asked_until(
        "the tool, before the reload",
        || async { call_json(&tools, "mob_list_members", asks.clone()).await["standing"].clone() },
        bare_idle,
    )
    .await;

    let mut all: Vec<&MobId> = vec![&launch];
    all.extend(created.iter());
    unload(&state, &all).await;
    for mob in &all {
        load(&state, mob).await;
    }
    let tools = tools_managing(&state, &[&launch]).await;
    let after = asked_until(
        "the tool, after the reload",
        || async { call_json(&tools, "mob_list_members", asks.clone()).await["standing"].clone() },
        bare_idle,
    )
    .await;
    // Asked again, the answer stays: it was not an answer on the way to
    // another one.
    for _ in 0..5 {
        assert_eq!(
            call_json(&tools, "mob_list_members", asks.clone()).await["standing"],
            after,
            "the tool, asked again after the reload"
        );
    }
    destroy_all(&state).await;
    (before.to_string(), after.to_string())
}

/// A CALLER THAT MAY NOT VIEW A MOB BELOW READS AS WITH NO MOB BELOW. The
/// tool's caller manages the launch's mob and none of the mobs its planner
/// created. Three scenes differ only in those mobs: none, one, two. In all
/// three, before the reload and after it, the tool carries the same bytes:
/// the mob's own admission with the members its members seat left out,
/// `idle` with no cause and no mark, no name of a mob below and no count
/// of them. Nothing in the answer says whether a mob below exists.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_may_not_view_a_created_mob_reads_as_with_no_mob_below() {
    let (none_before, none_after) = the_tools_answers_beside_unviewed_mobs("none", 0).await;
    let (one_before, one_after) = the_tools_answers_beside_unviewed_mobs("one", 1).await;
    let (two_before, two_after) = the_tools_answers_beside_unviewed_mobs("two", 2).await;
    println!("ROW no mob below, before the reload:   {none_before}");
    println!("ROW no mob below, after the reload:    {none_after}");
    println!("ROW one mob below, before the reload:  {one_before}");
    println!("ROW one mob below, after the reload:   {one_after}");
    println!("ROW two mobs below, before the reload: {two_before}");
    println!("ROW two mobs below, after the reload:  {two_after}");
    for (when, answer) in [
        ("no mob below, after the reload", &none_after),
        ("one mob below, before the reload", &one_before),
        ("one mob below, after the reload", &one_after),
        ("two mobs below, before the reload", &two_before),
        ("two mobs below, after the reload", &two_after),
    ] {
        assert_eq!(
            answer, &none_before,
            "{when}: not the answer of a mob with no mob below"
        );
    }
    assert!(
        !none_before.contains("created-unviewed-"),
        "the answer names a mob: {none_before}"
    );
    assert!(
        !none_before.contains("owned_mob_members_unread"),
        "the answer names the cause: {none_before}"
    );
}

/// FOR THE TOOL, A MOB BELOW THAT IS NOT LOADED IS AS ONE THAT IS NOT
/// THERE. The tool's caller manages the launch's mob and the helper mob
/// its planner created, and reads the composed `idle` while both are
/// loaded. Both are unloaded and only the launch's mob is loaded again. A
/// caller's view of a mob is asked of the mob's handle, and a read loads
/// nothing: the helper mob is left out of the tool's read, and the tool
/// carries the bytes of a mob whose planner created nothing. The helper
/// mob is not loaded after the read. `mob/standing`, the console owner's,
/// answers `unknown` with the cause meanwhile. Once the helper mob is
/// loaded again, the tool composes `idle` again.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_reads_a_mob_below_that_is_not_loaded_as_if_it_were_absent() {
    let (_, absent) = the_tools_answers_beside_unviewed_mobs("absent", 0).await;

    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) = planner_owning_a_quiet_helper(
        &state,
        "created-tool-dormant",
        "created-tool-dormant-helper",
    )
    .await;
    // The caller manages both mobs: granted while both are loaded.
    let tools = tools_managing(&state, &[&launch, &helper]).await;
    let asks = json!({ "mob_id": launch.as_str(), "include_standing": true });
    let composed_idle_for_the_tool = |words: &serde_json::Value| {
        words["standing"] == json!("idle") && words["composed"].is_object()
    };
    asked_until(
        "the tool, both mobs loaded",
        || async { call_json(&tools, "mob_list_members", asks.clone()).await["standing"].clone() },
        composed_idle_for_the_tool,
    )
    .await;

    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    assert!(
        not_loaded(&state, &helper).await,
        "loading the launch's mob left the helper mob not loaded"
    );
    let dormant = asked_until(
        "the tool, the helper mob not loaded",
        || async { call_json(&tools, "mob_list_members", asks.clone()).await["standing"].clone() },
        bare_idle,
    )
    .await;
    for _ in 0..5 {
        assert_eq!(
            call_json(&tools, "mob_list_members", asks.clone()).await["standing"],
            dormant,
            "the tool, asked again beside the mob that is not loaded"
        );
    }
    assert_eq!(
        dormant.to_string(),
        absent,
        "a mob below that is not loaded: not the answer of a mob with no mob below"
    );
    assert!(
        not_loaded(&state, &helper).await,
        "the tool's read loaded the helper mob"
    );
    standing_until(
        &state,
        &launch,
        "mob/standing, the helper mob not loaded",
        unknown_with_the_one_cause,
    )
    .await;

    load(&state, &helper).await;
    let tools = tools_managing(&state, &[&launch, &helper]).await;
    asked_until(
        "the tool, the helper mob loaded again",
        || async { call_json(&tools, "mob_list_members", asks.clone()).await["standing"].clone() },
        composed_idle_for_the_tool,
    )
    .await;
    destroy_all(&state).await;
}

/// ONE READ KEEPS WHAT EVERY STORE SAYS OF ITS CREATION. A host starts
/// over the stores of the launch's mob, the helper mob its planner created
/// and three mobs the host created, none of them loaded. The launch's mob
/// is loaded and asked for once. After that answer the record of every
/// other store keeps who created its mob: the read opened each of them at
/// most once, and no later read opens one of them again for it.
#[tokio::test(flavor = "multi_thread")]
async fn one_standing_read_keeps_the_creation_of_every_store_that_is_not_loaded() {
    let root = tempfile::tempdir().expect("tempdir");
    let (launch, others) = {
        let earlier = on_demand_state(root.path());
        let (launch, helper) =
            planner_owning_a_quiet_helper(&earlier, "created-kept", "created-kept-helper").await;
        let mut others = vec![helper];
        for other in 0..3 {
            others.push(
                earlier
                    .mob_create_definition(definition(&format!("created-kept-other-{other}")))
                    .await
                    .expect("create a mob of the host"),
            );
        }
        let mut all: Vec<&MobId> = vec![&launch];
        all.extend(others.iter());
        unload(&earlier, &all).await;
        (launch, others)
    };

    let state = on_demand_state(root.path());
    load(&state, &launch).await;
    standing_until(
        &state,
        &launch,
        "a new host over five stores, the launch's mob loaded alone",
        |words| unknown_with_the_one_cause(words) || composed_over_an_idle_mob(words, "idle"),
    )
    .await;
    {
        let hosted = state.hosted.read().await;
        for other in &others {
            let kept = hosted.kept_creation(other);
            println!("ROW after one read, the record of {other} keeps: {kept:?}");
            assert!(
                kept.is_some(),
                "the record of {other} keeps nothing of its creation after the read"
            );
        }
    }
    destroy_all(&state).await;
}

// A MOB A MEMBER CREATED, AFTER THAT MEMBER'S SESSION WAS REPLACED OR THE
// MEMBER LEFT.
//
// A mob's owner fact and its creation record name the session its creator
// had when it created the mob, and neither is written again. A member that
// is respawned gets a new session, and a member that is retired has none
// on the roster. What still says whose the mob is, is the member the
// creation record names: the mob it sat in, that mob's incarnation and the
// member's identity.

/// The session the member `planner` of `launch` has now.
async fn planner_session(state: &Arc<MobMcpState>, launch: &MobId) -> SessionId {
    state
        .handle_for(launch)
        .await
        .expect("the launch's handle")
        .resolve_bridge_session_id(&AgentIdentity::from("planner"))
        .await
        .expect("the planner's session")
}

/// An answer `standing` with the mark of a composed answer and no cause.
fn with_the_mark(words: &serde_json::Value, standing: &str) -> bool {
    words["standing"] == json!(standing)
        && words["composed"].is_object()
        && words.get("causes").is_none()
}

/// Whether this state knows a mob of the id `mob`, loaded or not.
async fn known(state: &Arc<MobMcpState>, mob: &MobId) -> bool {
    let inventory = state.mob_inventory().await.expect("inventory");
    inventory.dormant.contains(mob) || inventory.managed.iter().any(|(id, _)| id == mob)
}

/// THE DECISION OVER A MOB FOUND BY NO SESSION. A mob below whose creating
/// member is seated no longer is an entry of the tree that no session of
/// the mob above it was found by. It is read like any mob below: quiet and
/// held still it composes `idle` with the mob that was asked about, busy
/// it composes `busy`, and one that was not observed or did not hold still
/// composes nothing. What differs is the accounting: its members stand
/// under no session of the mob above, so it accounts for none of that
/// mob's unmatched operations. A mob above that left one operation
/// unmatched is covered by a mob below that a session of its roster was
/// found by, and is not covered by one found by no session.
#[tokio::test]
async fn the_decision_over_a_mob_found_by_no_session() {
    let quiet = &quiet().await;
    let s = Sessions::new();
    let asked = || {
        held_still(
            None,
            quiet,
            &[&s.planner, &s.worker],
            &[Some(&s.planner), Some(&s.worker)],
        )
    };
    let left_behind = || held_still(None, quiet, &[&s.helper], &[Some(&s.helper)]);
    println!(
        "ROW idle over a quiet mob found by no session: {:?}",
        compose(&[asked(), left_behind()])
    );
    assert_eq!(
        compose(&[asked(), left_behind()]),
        Some(ComposedStanding::Idle)
    );

    let mut asked_once = asked();
    asked_once.second = None;
    asked_once.held_still = false;
    let mut busy_left_behind = busy_leaf(&s.planner, quiet, &[&s.helper]);
    busy_left_behind.owner = None;
    assert_eq!(
        compose(&[asked_once, busy_left_behind]),
        Some(ComposedStanding::Busy)
    );

    // Found and not observed (it is not loaded): no entry of the tree
    // answers for it.
    assert_eq!(compose(&[asked(), TreeMob::default()]), None);

    let mut moved = left_behind();
    moved.held_still = false;
    assert_eq!(compose(&[asked(), moved]), None);

    // The accounting. The mob above left one operation unmatched, which
    // names the member of the mob below.
    let above_with_one_unmatched = || {
        held_still(
            None,
            &owned_unread(quiet, 1),
            &[&s.planner, &s.worker],
            &[Some(&s.planner), Some(&s.worker), Some(&s.helper)],
        )
    };
    let found_by_the_planner =
        || held_still(Some(&s.planner), quiet, &[&s.helper], &[Some(&s.helper)]);
    assert_eq!(
        compose(&[above_with_one_unmatched(), found_by_the_planner()]),
        Some(ComposedStanding::Idle),
        "the control: a mob found by a session of the roster accounts for it"
    );
    println!(
        "ROW one unmatched operation over a mob found by no session: {:?}",
        compose(&[above_with_one_unmatched(), left_behind()])
    );
    assert_eq!(
        compose(&[above_with_one_unmatched(), left_behind()]),
        None,
        "a mob found by no session accounts for no operation of the mob above"
    );
}

/// THE PLANNER RESPAWNED ONTO A NEW SESSION, ITS HELPER MOB BUSY. The
/// planner of the launch's mob created a helper mob; the helper mob is
/// busy (a foreground owner holds it) and the planner is respawned: it has
/// a new session, and the helper mob's owner fact and creation record name
/// the old one. `mob/standing` of the launch's mob never answers a bare
/// `idle`: it answers `busy` with the mark while the helper mob is held,
/// and `idle` with the mark once it is let go. The helper mob is found by
/// the member its creation record names.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_a_member_created_stays_below_its_parent_after_the_member_was_respawned() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "creator-respawned", "creator-respawned-helper")
            .await;
    let before = planner_session(&state, &launch).await;
    let held = state
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .acquire_owner()
        .expect("a foreground owner of the helper mob");

    state
        .mob_respawn(&launch, AgentIdentity::from("planner"), None)
        .await
        .expect("respawn the planner");
    let after = planner_session(&state, &launch).await;
    println!("ROW the planner's session before the respawn {before}, after it {after}");
    assert_ne!(before, after, "the respawn gave the planner a new session");
    assert!(
        known(&state, &helper).await,
        "the helper mob is still there"
    );

    standing_until(
        &state,
        &launch,
        "the planner respawned, the helper mob busy",
        |words| with_the_mark(words, "busy"),
    )
    .await;
    drop(held);
    standing_until(
        &state,
        &launch,
        "the planner respawned, the helper mob let go",
        |words| with_the_mark(words, "idle"),
    )
    .await;
    destroy_all(&state).await;
}

/// THE PLANNER RESPAWNED, ITS HELPER MOB NOT LOADED. As above, then both
/// mobs are unloaded and only the launch's mob is loaded again. The helper
/// mob is found by the member its creation record names, read from its
/// store, and is not read: `mob/standing` of the launch's mob answers
/// `unknown` with exactly `owned_mob_members_unread` and no mark, never a
/// bare `idle`, and the read loads nothing. A lookup of the helper mob
/// then does what the host does with a mob whose creating session has
/// ended, and the launch's mob follows: `idle` with the mark where it
/// loaded, `unknown` with the cause while the host knows it and it is not
/// loaded, its own `idle` once the host knows no such mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_of_a_respawned_member_that_is_not_loaded_keeps_its_parent_unknown() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) = planner_owning_a_quiet_helper(
        &state,
        "creator-respawned-dormant",
        "creator-respawned-dormant-helper",
    )
    .await;
    let before = planner_session(&state, &launch).await;
    state
        .mob_respawn(&launch, AgentIdentity::from("planner"), None)
        .await
        .expect("respawn the planner");
    assert_ne!(before, planner_session(&state, &launch).await);

    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    assert!(
        not_loaded(&state, &helper).await,
        "loading the launch's mob left the helper mob not loaded"
    );
    standing_until(
        &state,
        &launch,
        "the planner respawned, the helper mob not loaded",
        unknown_with_the_one_cause,
    )
    .await;
    assert!(
        not_loaded(&state, &helper).await,
        "the read loaded the helper mob"
    );

    the_launch_follows_a_lookup_of_the_mob_below(
        &state,
        &launch,
        &helper,
        "the planner respawned, the helper mob looked up",
    )
    .await;
    destroy_all(&state).await;
}

/// THE PLANNER RETIRED AND NOT SEATED AGAIN. The helper mob it created
/// still exists, and no member of the launch's mob stands over it. It is a
/// mob below the launch's mob all the same, found by no session, and
/// `mob/standing` of the launch's mob reads it: `idle` with the mark while
/// it is quiet, `busy` with the mark while it is held: never `unknown` for
/// a mob that was read, and never a bare `idle` that read nothing below.
/// Not loaded, it is not read and nothing is loaded for it: `unknown` with
/// exactly `owned_mob_members_unread`. Once the host knows no such mob any
/// more, the launch's mob answers for itself: a bare `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_whose_creator_was_retired_is_read_with_its_parent_while_it_exists() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "creator-retired", "creator-retired-helper").await;

    state
        .mob_retire(&launch, AgentIdentity::from("planner"))
        .await
        .expect("retire the planner");
    assert!(
        known(&state, &helper).await,
        "the helper mob is still there"
    );

    let answered = standing_until(
        &state,
        &launch,
        "the planner retired, the helper mob quiet",
        |words| with_the_mark(words, "idle"),
    )
    .await;
    assert!(answered["counts"].is_object(), "{answered}");
    // Asked again, the answer stays.
    for _ in 0..5 {
        assert_eq!(
            composed_words(&state, &launch).await,
            answered,
            "asked again while the helper mob is quiet"
        );
    }

    let held = state
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .acquire_owner()
        .expect("a foreground owner of the helper mob");
    standing_until(
        &state,
        &launch,
        "the planner retired, the helper mob busy",
        |words| with_the_mark(words, "busy"),
    )
    .await;
    drop(held);
    standing_until(
        &state,
        &launch,
        "the planner retired, the helper mob let go",
        |words| with_the_mark(words, "idle"),
    )
    .await;

    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    assert!(
        not_loaded(&state, &helper).await,
        "loading the launch's mob left the helper mob not loaded"
    );
    standing_until(
        &state,
        &launch,
        "the planner retired, the helper mob not loaded",
        unknown_with_the_one_cause,
    )
    .await;
    assert!(
        not_loaded(&state, &helper).await,
        "the read loaded the helper mob"
    );

    the_launch_follows_a_lookup_of_the_mob_below(
        &state,
        &launch,
        &helper,
        "the planner retired, the helper mob looked up",
    )
    .await;
    destroy_all(&state).await;
}

/// A lookup of `helper`, a mob below `launch` that is not loaded and whose
/// creating session has ended. What a host does with such a mob is the
/// host's own lifecycle (it may load it, hold it, or end it with that
/// session). Whatever it does, the launch's mob never answers a bare
/// `idle` while the host still knows the mob below: loaded, the answer is
/// `idle` with the mark; known and not loaded, `unknown` with the cause;
/// and once the host knows no such mob, the launch's mob answers for
/// itself.
async fn the_launch_follows_a_lookup_of_the_mob_below(
    state: &Arc<MobMcpState>,
    launch: &MobId,
    helper: &MobId,
    when: &str,
) {
    let looked_up = state.handle_for(helper).await.map(|_| ());
    let still_known = known(state, helper).await;
    println!(
        "ROW a lookup of the mob below: {looked_up:?}; the host still knows it: {still_known}"
    );
    let answered = asked_until(
        when,
        || composed_words(state, launch),
        |words| {
            if looked_up.is_ok() {
                with_the_mark(words, "idle")
            } else if still_known {
                unknown_with_the_one_cause(words)
            } else {
                bare_idle(words)
            }
        },
    )
    .await;
    assert_eq!(
        known(state, helper).await,
        !bare_idle(&answered),
        "{answered}"
    );
}

/// THE PLANNER RETIRED, AND A MEMBER OF THE SAME IDENTITY SEATED AGAIN. The
/// helper mob is below the launch's mob throughout, by the member its
/// creation record names: while no such member is seated it is found by no
/// session and read (`idle` with the mark); once one is seated again it is
/// found by that member's session: `busy` with the mark while it is held,
/// `idle` with the mark once it is let go.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_follows_the_identity_that_created_it_once_it_is_seated_again() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "creator-reseated", "creator-reseated-helper").await;
    let before = planner_session(&state, &launch).await;

    state
        .mob_retire(&launch, AgentIdentity::from("planner"))
        .await
        .expect("retire the planner");
    assert!(
        known(&state, &helper).await,
        "the helper mob is still there"
    );
    standing_until(
        &state,
        &launch,
        "the planner retired, nobody seated in its place",
        |words| with_the_mark(words, "idle"),
    )
    .await;

    let _tools = seat_a_planner(&state, &launch).await;
    let after = planner_session(&state, &launch).await;
    println!("ROW the first planner's session {before}, the second planner's {after}");
    assert_ne!(before, after, "the second planner has its own session");

    let held = state
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .acquire_owner()
        .expect("a foreground owner of the helper mob");
    standing_until(
        &state,
        &launch,
        "a planner seated again, the helper mob busy",
        |words| with_the_mark(words, "busy"),
    )
    .await;
    drop(held);
    standing_until(
        &state,
        &launch,
        "a planner seated again, the helper mob let go",
        |words| with_the_mark(words, "idle"),
    )
    .await;
    destroy_all(&state).await;
}

/// The mob `launch` with its planner, and the quiet mob `helper` the host
/// made for the planner's session as a mob that does not end with its
/// owner, with one member seated in it. The destroy of the launch's mob
/// ends the mobs that end with their owner's archive; this one stands on.
/// Answers once the launch's mob stands `idle` through the composed read.
async fn planner_with_a_helper_that_outlives_its_mob(
    state: &Arc<MobMcpState>,
    launch: &str,
    helper: &str,
) -> (MobId, MobId) {
    let launch = state
        .mob_create_definition(definition(launch))
        .await
        .expect("create the launch's mob");
    let _tools = seat_a_planner(state, &launch).await;
    let planner = state
        .handle_for(&launch)
        .await
        .expect("the launch's handle")
        .resolve_bridge_session_id(&AgentIdentity::from("planner"))
        .await
        .expect("the planner's session");
    let helper = state
        .mob_create_definition_with_owner_bridge_session(definition(helper), planner, false, false)
        .await
        .expect("the host creates the helper mob for the planner's session");
    state
        .mob_spawn(
            &helper,
            ProfileName::from("worker"),
            AgentIdentity::from("helper-one"),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            Some(meerkat_mob::MobBackendKind::Session),
            None,
        )
        .await
        .expect("seat a member in the helper mob");
    composed_idle(state, &launch, "the planner owns a quiet helper mob").await;
    (launch, helper)
}

/// A MOB ID DESTROYED AND CREATED ANEW. The planner of the launch's mob
/// owns a helper mob that does not end with its owner (the destroy of a
/// mob ends the mobs its members made that do); the launch's mob is
/// destroyed and a mob of the same id is created, with a planner of the
/// same identity. The helper mob's creation record names the EARLIER
/// incarnation of that id: it is not the new mob's. `mob/standing` of the
/// new mob answers for itself, a bare `idle`, also while the helper mob is
/// busy.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_of_an_earlier_incarnation_is_not_below_the_mob_created_anew() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) = planner_with_a_helper_that_outlives_its_mob(
        &state,
        "creator-incarnation",
        "creator-incarnation-helper",
    )
    .await;
    let earlier = state
        .handle_for(&launch)
        .await
        .expect("the launch's handle")
        .incarnation();
    let recorded = state
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .provenance()
        .await
        .expect("the helper mob's creation record");
    println!("ROW the helper mob's creation record: {recorded:?}");
    assert!(
        matches!(
            &recorded,
            MobProvenance::Member {
                parent_mob_id,
                parent_incarnation,
                ..
            } | MobProvenance::OperatorMember {
                parent_mob_id,
                parent_incarnation,
                ..
            } if *parent_mob_id == launch && *parent_incarnation == earlier
        ),
        "the helper mob's creation record does not name the launch's mob at its incarnation: {recorded:?}"
    );
    state
        .mob_destroy(&launch)
        .await
        .expect("destroy the launch's mob");
    assert!(
        known(&state, &helper).await,
        "the helper mob outlives the mob its creator sat in"
    );

    let anew = state
        .mob_create_definition(definition("creator-incarnation"))
        .await
        .expect("create a mob of the same id");
    assert_eq!(anew, launch);
    let later = state
        .handle_for(&launch)
        .await
        .expect("the new mob's handle")
        .incarnation();
    println!("ROW the id's incarnation before {earlier:?} and after {later:?}");
    assert_ne!(
        earlier, later,
        "the mob created anew is another incarnation"
    );
    let _tools = seat_a_planner(&state, &launch).await;

    let held = state
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .acquire_owner()
        .expect("a foreground owner of the helper mob");
    let helper_itself = composed_words(&state, &helper).await;
    println!("ROW the helper mob itself, held: {helper_itself}");
    assert_eq!(helper_itself["standing"], json!("busy"), "{helper_itself}");

    let answered = asked_until(
        "the mob created anew, beside the earlier incarnation's helper mob",
        || composed_words(&state, &launch),
        bare_idle,
    )
    .await;
    for _ in 0..5 {
        assert_eq!(
            composed_words(&state, &launch).await,
            answered,
            "asked again beside the earlier incarnation's helper mob"
        );
    }
    drop(held);
    destroy_all(&state).await;
}

/// A MEMBER THAT DELEGATED ONCE AND WAS RETIRED. The ordinary life of a
/// worker: the planner makes one delegation, the call ends, and the
/// planner is retired. Its delegation left a mob of its own behind (the
/// session's implicit delegation mob, which the host created for the
/// member and which records the member as its creator); that mob has no
/// work and outlives the retire while it stays loaded. `mob/standing` of
/// the launch's mob answers `idle` with the mark: the leftover mob is read
/// as a mob below, and it is quiet. It is not `unknown`, and it is not a
/// bare `idle` that read nothing below.
#[tokio::test(flavor = "multi_thread")]
async fn a_retired_member_that_delegated_once_leaves_its_mob_idle() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let launch = state
        .mob_create_definition(definition("creator-delegated"))
        .await
        .expect("create the launch's mob");
    let planner_tools = seat_a_planner(&state, &launch).await;
    let planner = planner_session(&state, &launch).await;
    // The planner's one delegation. The call creates the session's implicit
    // delegation mob first. On this fixture's tool surface, which has no
    // parent tool scope to narrow a helper to, the call then ends with a
    // refusal and seats no helper; a delegation that ran to its end leaves
    // the same mob behind, with its helper retired. Either way the mob the
    // delegation created has no work.
    let asks = serde_json::value::RawValue::from_string(
        json!({
            "task": "say hi",
            "member_id": "helper",
            "result_label": "delegate_result",
            "max_text_bytes": 4096
        })
        .to_string(),
    )
    .expect("raw args");
    let delegated = planner_tools
        .dispatch(ToolCallView {
            id: "delegation-row",
            name: "delegate",
            args: &asks,
        })
        .await;
    println!(
        "ROW the planner's delegate call ended: {}",
        match &delegated {
            Ok(_) => "with its helper's result".to_string(),
            Err(refused) => format!("refused ({refused})"),
        }
    );
    let implicit = MobId::from(format!("implicit-{planner}").as_str());
    assert!(
        known(&state, &implicit).await,
        "the delegation left the planner's implicit mob"
    );
    let record = state
        .handle_for(&implicit)
        .await
        .expect("the implicit mob's handle")
        .provenance()
        .await
        .expect("the implicit mob's creation record");
    println!("ROW the implicit mob's creation record: {record:?}");
    assert!(
        matches!(
            &record,
            MobProvenance::Member { parent_mob_id, creator_identity, .. }
            | MobProvenance::OperatorMember { parent_mob_id, creator_identity, .. }
                if *parent_mob_id == launch && creator_identity.as_str() == "planner"
        ),
        "the implicit mob records the planner as its creator: {record:?}"
    );
    let seated = asked_until(
        "the planner seated, its delegation ended",
        || composed_words(&state, &launch),
        |words| words["standing"] == json!("idle"),
    )
    .await;
    assert!(seated["composed"].is_object(), "{seated}");

    state
        .mob_retire(&launch, AgentIdentity::from("planner"))
        .await
        .expect("retire the planner");
    assert!(
        known(&state, &implicit).await,
        "the implicit mob outlives the planner's retire"
    );
    let own = composed_words(&state, &implicit).await;
    println!("ROW the leftover delegation mob itself: {own}");
    let retired = asked_until(
        "the planner retired after one delegation",
        || composed_words(&state, &launch),
        |words| with_the_mark(words, "idle"),
    )
    .await;
    for _ in 0..5 {
        assert_eq!(
            composed_words(&state, &launch).await,
            retired,
            "asked again after the retire"
        );
    }
    destroy_all(&state).await;
}

/// How the planner of a scene left its session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlannerLeft {
    Respawned,
    Retired,
}

/// One scene for the tool: the launch's mob `creator-tool-<scene>` with a
/// planner that created `helpers` mobs and then was respawned or retired.
/// The state, the launch's mob and the helper mobs.
async fn a_scene_where_the_planner(
    root: &std::path::Path,
    scene: &str,
    helpers: usize,
    left: PlannerLeft,
) -> (Arc<MobMcpState>, MobId, Vec<MobId>) {
    let state = on_demand_state(root);
    let launch = state
        .mob_create_definition(definition(&format!("creator-tool-{scene}")))
        .await
        .expect("create the launch's mob");
    let planner = seat_a_planner(&state, &launch).await;
    let mut created = Vec::new();
    for helper in 0..helpers {
        let helper = format!("creator-tool-{scene}-helper-{helper}");
        created.push(a_quiet_mob_created_with(&planner, &helper).await);
    }
    composed_idle(&state, &launch, "the planner's mobs are quiet").await;
    match left {
        PlannerLeft::Respawned => {
            state
                .mob_respawn(&launch, AgentIdentity::from("planner"), None)
                .await
                .expect("respawn the planner");
        }
        PlannerLeft::Retired => state
            .mob_retire(&launch, AgentIdentity::from("planner"))
            .await
            .expect("retire the planner"),
    }
    (state, launch, created)
}

/// The standing the tool carries for `launch`, asked until `wanted` holds
/// and then asked again: the answer stays.
async fn the_tools_standing(
    tools: &Arc<dyn AgentToolDispatcher>,
    launch: &MobId,
    when: &str,
    wanted: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let asks = json!({ "mob_id": launch.as_str(), "include_standing": true });
    let answered = asked_until(
        when,
        || async { call_json(tools, "mob_list_members", asks.clone()).await["standing"].clone() },
        wanted,
    )
    .await;
    for _ in 0..5 {
        assert_eq!(
            call_json(tools, "mob_list_members", asks.clone()).await["standing"],
            answered,
            "{when}: asked again"
        );
    }
    answered
}

/// What the tool of a caller that manages the launch's mob carries for it
/// in a scene whose planner created nothing and then left, as text.
async fn the_tools_answer_where_the_planner_created_nothing(
    scene: &str,
    left: PlannerLeft,
) -> String {
    let root = tempfile::tempdir().expect("tempdir");
    let (state, launch, _) = a_scene_where_the_planner(root.path(), scene, 0, left).await;
    let tools = tools_managing(&state, &[&launch]).await;
    let answered = the_tools_standing(&tools, &launch, "the tool, no mob below", bare_idle).await;
    destroy_all(&state).await;
    answered.to_string()
}

/// THE TOOL, AFTER THE PLANNER WAS RESPAWNED OR RETIRED. A caller that
/// manages the launch's mob and not the helper mob its planner created
/// reads the bytes of a mob whose planner created nothing, after the
/// planner was respawned and after it was retired: the helper mob is left
/// out, and nothing in the answer says that it exists. A caller that
/// manages both reads, after the retirement, the helper mob with the
/// launch's mob: `idle` with the mark, as `mob/standing` does. Once the
/// helper mob is not loaded, that caller too reads the bytes of a mob
/// whose planner created nothing, and its read loads nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_leaves_out_a_mob_of_a_planner_that_left_unless_its_caller_may_view_it() {
    let none_respawned = &the_tools_answer_where_the_planner_created_nothing(
        "none-respawned",
        PlannerLeft::Respawned,
    )
    .await;
    let none_retired =
        &the_tools_answer_where_the_planner_created_nothing("none-retired", PlannerLeft::Retired)
            .await;

    for (scene, left, none) in [
        ("one-respawned", PlannerLeft::Respawned, none_respawned),
        ("one-retired", PlannerLeft::Retired, none_retired),
    ] {
        let root = tempfile::tempdir().expect("tempdir");
        let (state, launch, created) = a_scene_where_the_planner(root.path(), scene, 1, left).await;
        let helper = created.first().expect("the helper mob");
        assert!(known(&state, helper).await, "the helper mob is still there");
        let tools = tools_managing(&state, &[&launch]).await;
        let answered = the_tools_standing(
            &tools,
            &launch,
            "the tool, a mob below its caller may not view",
            bare_idle,
        )
        .await;
        assert_eq!(
            &answered.to_string(),
            none,
            "{scene}: not the answer of a mob whose planner created nothing"
        );
        assert!(
            !answered.to_string().contains("creator-tool-"),
            "the answer names a mob: {answered}"
        );
        destroy_all(&state).await;
    }

    // The caller that manages both mobs, after the retirement.
    let root = tempfile::tempdir().expect("tempdir");
    let (state, launch, created) =
        a_scene_where_the_planner(root.path(), "viewed-retired", 1, PlannerLeft::Retired).await;
    let helper = created.first().expect("the helper mob");
    let tools = tools_managing(&state, &[&launch, helper]).await;
    let viewed = the_tools_standing(
        &tools,
        &launch,
        "the tool, a mob below its caller may view",
        |words| with_the_mark(words, "idle"),
    )
    .await;
    let owners = standing_until(
        &state,
        &launch,
        "mob/standing beside the same mob",
        |words| with_the_mark(words, "idle"),
    )
    .await;
    for word in ["standing", "counts", "composed"] {
        assert_eq!(viewed[word], owners[word], "{word}: {viewed} and {owners}");
    }
    assert!(
        !viewed.to_string().contains("creator-tool-"),
        "the answer names a mob: {viewed}"
    );

    unload(&state, &[&launch, helper]).await;
    load(&state, &launch).await;
    assert!(
        not_loaded(&state, helper).await,
        "loading the launch's mob left the helper mob not loaded"
    );
    let dormant = the_tools_standing(
        &tools,
        &launch,
        "the tool, the helper mob not loaded",
        bare_idle,
    )
    .await;
    assert_eq!(
        &dormant.to_string(),
        none_retired,
        "a mob below that is not loaded: not the answer of a mob whose planner created nothing"
    );
    assert!(
        not_loaded(&state, helper).await,
        "the tool's read loaded the helper mob"
    );
    destroy_all(&state).await;
}

/// A NAMED MEMBER READS THE SAME WHETHER ITS MOB IS LOADED OR NOT
/// (`MobMcpState::members_standing`). The planner is quiet and read:
/// `idle`, one member read. While its mob is NOT LOADED the answer is the
/// same bytes: the planner is found in the stored roster and read as a
/// member that was not woken, from what the store holds for its session,
/// and the read loads nothing. Loaded again, the planner has not run and
/// nothing woke it: the runtime holds no registration of its session, and
/// the answer is the first one again, byte for byte. An answer that told
/// the three apart would tell a caller that its member's mob was unloaded
/// since the member last ran. Nothing is woken to answer: the mob below
/// stays not loaded.
///
/// A member the stored roster does not hold is no member read: `unknown`
/// with no cause, as for a loaded mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_named_member_reads_the_same_whether_its_mob_is_loaded_or_not() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "named-reload", "named-reload-helper").await;
    let named = [AgentIdentity::from("planner")];
    let (host, mob, members) = (&state, &launch, &named);
    let asked = || async move {
        json!(
            host.members_standing(mob, members)
                .await
                .expect("the named members' standing")
        )
    };
    let read_quiet = json!({ "standing": "idle", "members_read": 1 });

    let before = asked_until("the planner, its mob loaded", asked, |words| {
        *words == read_quiet
    })
    .await;
    let nobody = [AgentIdentity::from("nobody-of-this-mob")];
    let absent = &nobody;
    let asked_of_nobody = || async move {
        json!(
            host.members_standing(mob, absent)
                .await
                .expect("the named members' standing")
        )
    };
    let nobody_loaded = answer_of_a_finished_read(
        "a name the roster does not hold, its mob loaded",
        asked_of_nobody,
    )
    .await;

    unload(&state, &[&launch, &helper]).await;
    let unloaded = asked_until("the planner, its mob not loaded", asked, |words| {
        *words == read_quiet
    })
    .await;
    assert_eq!(unloaded.to_string(), before.to_string());
    assert!(
        not_loaded(&state, &launch).await,
        "reading the named member loaded its mob"
    );
    let nobody_unloaded = answer_of_a_finished_read(
        "a name the roster does not hold, its mob not loaded",
        asked_of_nobody,
    )
    .await;
    println!(
        "ROW a name the roster does not hold, loaded and not: {nobody_loaded} {nobody_unloaded}"
    );
    assert_eq!(nobody_unloaded.to_string(), nobody_loaded.to_string());
    assert_eq!(
        nobody_unloaded,
        json!({ "standing": "unknown", "members_read": 0 })
    );

    load(&state, &launch).await;
    let after = asked_until(
        "the planner, its mob loaded again and the planner not run since",
        asked,
        |words| *words == read_quiet,
    )
    .await;
    assert_eq!(after.to_string(), before.to_string());
    assert!(
        not_loaded(&state, &helper).await,
        "reading the named member loaded the mob below"
    );
    destroy_all(&state).await;
}

/// AN OWED KICKOFF IS THE NAMED MEMBER'S OWN WORK, WHETHER ITS MOB IS
/// LOADED OR NOT. The planner is seated and quiet and its mob is unloaded.
/// The row then writes into the mob's journal a kickoff of the planner at
/// `pending`: the row a seat writes for a kickoff it owes, as a process
/// that ended before the kickoff's input was admitted leaves the journal.
/// No session holds that work: the store of the planner's session has
/// nothing of it.
///
/// NOT LOADED, the planner reads `busy`, one member read, from the stored
/// row alone, and the read loads nothing. A start would wake the planner
/// for that kickoff, so `idle` would be said over work that is owed.
///
/// LOADED, the mob's machine recovers the kickoff. The host holds the
/// planner's run starts while it recovers it (its own hold on a restored
/// member, staged before the load), and the mob does not start a held
/// member's kickoff: the kickoff stays owed on a session with no work of
/// its own. Three answers are taken while the machine publishes the
/// kickoff owed (read before and after each answer): each is the same
/// bytes as the answer of the mob that was not loaded. Then the host
/// releases its hold, the mob starts the kickoff, and once its outcome is
/// recorded the planner is read from its session again and ends quiet.
#[tokio::test(flavor = "multi_thread")]
async fn a_named_member_with_a_kickoff_owed_reads_busy_whether_its_mob_is_loaded_or_not() {
    use meerkat_mob::MobEventStore as _;
    use meerkat_mob::MobMemberKickoffPhase as Phase;
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "named-kickoff", "named-kickoff-helper").await;
    unload(&state, &[&launch, &helper]).await;
    let planner = AgentIdentity::from("planner");
    // The row carries the kickoff's objective, as a seat's row does: a
    // start binds the member to it, and the kickoff cannot be marked
    // starting without it.
    let kickoff: meerkat_mob::MobMemberKickoffSnapshot = serde_json::from_value(json!({
        "objective_id": meerkat_core::interaction::ObjectiveId::new(),
        "phase": "pending",
        "updated_at": { "secs_since_epoch": 0, "nanos_since_epoch": 0 },
    }))
    .expect("a kickoff row at pending");
    let mob_root = MobMcpState::persistent_mob_root(&root.path().join("mob-stores"));
    meerkat_mob::SqliteMobStores::open(MobMcpState::persistent_storage_path(&mob_root, &launch))
        .expect("open the launch's store")
        .event_store()
        .append(meerkat_mob::NewMobEvent::for_test(
            launch.clone(),
            meerkat_mob::MobEventKind::MemberKickoffUpdated {
                member: planner.clone(),
                kickoff,
            },
        ))
        .await
        .expect("record the owed kickoff");
    let named = [planner.clone()];
    let (host, mob, members) = (&state, &launch, &named);
    let asked = || async move {
        json!(
            host.members_standing(mob, members)
                .await
                .expect("the named members' standing")
        )
    };
    let read_busy = json!({ "standing": "busy", "members_read": 1 });
    let read_quiet = json!({ "standing": "idle", "members_read": 1 });
    assert!(
        not_loaded(&state, &launch).await,
        "the host holds the launch's mob not loaded"
    );
    let stored: Vec<(String, bool, Option<meerkat_core::SessionId>)> = state
        .stored_members(&launch)
        .await
        .expect("the read is the console owner's")
        .expect("the stored roster of a mob that is not loaded")
        .iter()
        .map(|row| {
            (
                row.agent_identity.to_string(),
                row.kickoff_owed,
                row.bridge_session_id.clone(),
            )
        })
        .collect();
    println!("ROW the stored rows: member, kickoff owed, session: {stored:?}");
    // The answer judged below is that of a read that finished. A read that
    // ran past the product's bound for one answer says nothing of the
    // kickoff, so the row asks again.
    let cold =
        answer_of_a_finished_read("the planner, a kickoff owed, its mob not loaded", asked).await;
    let still_not_loaded = not_loaded(&state, &launch).await;

    // The host holds the planner's run starts while it recovers it (its
    // own hold on a restored member), staged before the mob is loaded: the
    // mob does not start a held member's kickoff, so the kickoff stays
    // owed, on a session with no work, until the row releases the hold.
    let session = stored
        .first()
        .and_then(|(_, _, session)| session.clone())
        .expect("the planner's stored session");
    state
        .runtime_adapter
        .as_ref()
        .expect("the host's runtime")
        .stage_registration_run_start_hold_only(
            &session,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        );
    let handle = state.handle_for(&launch).await.expect("the mob loads");
    // What the machine publishes for the planner's kickoff, read before
    // and after every answer.
    let owed_now = || async {
        handle
            .list_all_members()
            .await
            .iter()
            .find(|entry| entry.agent_identity == planner)
            .and_then(|entry| entry.kickoff.as_ref().map(|kickoff| kickoff.phase))
            .is_some_and(|phase| matches!(phase, Phase::Pending | Phase::Starting))
    };
    // What the mob holds of the planner: its status, its kickoff as the
    // machine publishes it, and whether it is seated and not materialized.
    let entry_now = || async {
        let status = handle
            .member_status(&planner)
            .await
            .map(|snapshot| snapshot.status)
            .map_err(|error| error.to_string());
        let kickoff = handle
            .list_all_members()
            .await
            .iter()
            .find(|entry| entry.agent_identity == planner)
            .and_then(|entry| {
                entry
                    .kickoff
                    .as_ref()
                    .map(|kickoff| (kickoff.phase, kickoff.error.clone()))
            });
        format!(
            "status {status:?}, kickoff {kickoff:?}, not materialized {}",
            handle.member_unmaterialized(&planner)
        )
    };
    let mut while_owed = Vec::new();
    let held = tokio::time::timeout(HANG_GUARD, async {
        while while_owed.len() < 3 {
            let before = owed_now().await;
            let words = asked().await;
            // As for the answer taken above: only a read that finished.
            if before && owed_now().await && !read_ran_out_of_time(&words) {
                while_owed.push(words.to_string());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    println!(
        "ROW the planner, its mob loaded and its run starts held, the answers while its \
         machine held the kickoff owed: {while_owed:?}"
    );
    println!("ROW the planner's entry while held: {}", entry_now().await);

    // The gate opens: the host releases its hold, the mob starts the
    // kickoff, and once its outcome is recorded the planner is read from
    // its session again.
    let released = handle
        .release_member_run_starts(&planner, meerkat_mob::HostRunStartHoldReason::HostRecovery)
        .await;
    let settled = tokio::time::timeout(HANG_GUARD, async {
        loop {
            let words = asked().await;
            if !owed_now().await && words == read_quiet {
                break words;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    println!(
        "ROW the planner, the hold released ({released:?}) and the kickoff's outcome recorded: \
         {settled:?}"
    );
    println!(
        "ROW the planner's entry after the release: {}; its last answer: {}",
        entry_now().await,
        asked().await
    );

    // Every check is judged, and the failure names each one that failed.
    let busy = read_busy.to_string();
    let checks = [
        (
            "the stored row marks the kickoff owed",
            stored
                .iter()
                .map(|(member, owed, _)| (member.as_str(), *owed))
                .collect::<Vec<_>>()
                == [("planner", true)],
        ),
        ("not loaded: busy, one member read", cold == read_busy),
        ("not loaded: the read loaded nothing", still_not_loaded),
        (
            "loaded and held: an answer was taken while the kickoff was owed",
            held.is_ok() && !while_owed.is_empty(),
        ),
        (
            "loaded and held: every such answer is busy, one member read",
            while_owed.iter().all(|words| *words == busy),
        ),
        (
            "loaded and not loaded: the same bytes",
            while_owed.first() == Some(&cold.to_string()),
        ),
        ("the host's release is taken", released.is_ok()),
        (
            "after the release: the kickoff's outcome is recorded and the planner reads quiet",
            settled.is_ok(),
        ),
    ];
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(check, _)| *check)
        .collect();
    assert!(failed.is_empty(), "the checks that failed: {failed:#?}");
    drop(handle);
    destroy_all(&state).await;
}

/// WHAT THE NAMED MEMBERS' WORD IS FOR A MOB THAT IS NOT SERVED AND NOT
/// SIMPLY NOT LOADED. A mob of the id exists and its store may not be read
/// now (its unload or its load is in flight, it is held, quarantined or
/// was replaced, or the set is not complete): `unknown` with
/// `sessions_not_readable` and no member read, never idle and never the
/// set's own word, which would tell the caller the mob's load state. The
/// read of a mob that is not served is never handed a served mob's
/// observation, and answers it as it answers the rest. An id the set holds
/// no mob of, and a mob this state destroyed, keep the set's word.
#[tokio::test(flavor = "multi_thread")]
async fn the_named_members_of_a_mob_whose_store_may_not_be_read_are_unknown() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, _helper) =
        planner_owning_a_quiet_helper(&state, "named-states", "named-states-helper").await;
    let named = [AgentIdentity::from("planner")];
    let observed = state
        .mob_idle_observation(&launch)
        .await
        .expect("the served mob's observation");
    assert!(
        matches!(observed, crate::HostedMobIdle::Observed(_)),
        "the launch mob is served: {observed:?}"
    );
    // Every answer is printed before the first is judged.
    let mut unknowns = Vec::new();
    for unserved in [
        observed,
        crate::HostedMobIdle::Unloading,
        crate::HostedMobIdle::Held,
        crate::HostedMobIdle::Quarantined,
        crate::HostedMobIdle::Loading,
        crate::HostedMobIdle::Changed,
        crate::HostedMobIdle::SetIncomplete,
    ] {
        let name = match &unserved {
            crate::HostedMobIdle::Observed(_) => "Observed".to_string(),
            other => format!("{other:?}"),
        };
        let answered = json!(
            state
                .unserved_members_standing(&launch, &named, &unserved)
                .await
        );
        println!("ROW the named members, the mob {name}: {answered}");
        unknowns.push((name, answered));
    }
    let absent = json!(
        state
            .unserved_members_standing(&launch, &named, &crate::HostedMobIdle::Absent)
            .await
    );
    println!("ROW the named members, no mob of the id: {absent}");
    let destroyed = json!(
        state
            .unserved_members_standing(&launch, &named, &crate::HostedMobIdle::Destroyed)
            .await
    );
    println!("ROW the named members, a mob this state destroyed: {destroyed}");
    for (name, answered) in &unknowns {
        assert_eq!(
            *answered,
            json!({
                "standing": "unknown",
                "causes": ["sessions_not_readable"],
                "members_read": 0
            }),
            "{name}"
        );
    }
    assert_eq!(absent, json!({ "standing": "absent", "members_read": 0 }));
    assert_eq!(
        destroyed,
        json!({ "standing": "finished", "members_read": 0 })
    );
    destroy_all(&state).await;
}

/// What a roster row holds that a store's journal holds too, in one
/// order, for comparing a cold row with a loaded one.
type RosterFacts = (
    AgentIdentity,
    meerkat_mob::Generation,
    ProfileName,
    std::collections::BTreeMap<String, String>,
    Option<AgentIdentity>,
    Option<meerkat_core::ForkBuildSource>,
    Option<SessionId>,
);

/// THE STORED ROSTER OF A MOB THAT IS NOT LOADED IS READ WITHOUT LOADING
/// IT (`MobMcpState::stored_members`). While the mob is loaded there is no
/// dormant store to read and the read answers nothing: a loaded mob's
/// roster is its handle's. Once the mob is not loaded the read answers its
/// members as the journal holds them, and each cold row holds the facts
/// the loaded roster's entry held: identity, generation, role, labels,
/// spawner, fork source and session. The read loads nothing: the mob and
/// the mob below are still not loaded after it, and the set holds no
/// handle of either. An id the set does not know answers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_stored_roster_of_a_mob_that_is_not_loaded_is_read_without_loading_it() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "stored-roster", "stored-roster-helper").await;
    let loaded: Vec<RosterFacts> = state
        .handle_for(&launch)
        .await
        .expect("the launch's handle")
        .list_all_members()
        .await
        .iter()
        .map(|entry| {
            (
                entry.agent_identity.clone(),
                entry.generation,
                entry.role.clone(),
                entry.labels.clone(),
                entry.spawned_by.clone(),
                entry.fork_source.clone(),
                entry.bridge_session_id().cloned(),
            )
        })
        .collect();
    assert_eq!(loaded.len(), 1, "the planner alone: {loaded:?}");
    assert_eq!(
        state
            .stored_members(&launch)
            .await
            .expect("the read is the console owner's"),
        None,
        "a loaded mob has no dormant store to read"
    );

    unload(&state, &[&launch, &helper]).await;
    let planner_session = loaded
        .first()
        .and_then(|facts| facts.6.clone())
        .expect("the planner's session");
    // The unload ends the planner's session here; its teardown may still
    // run when the unload answers, so wait for its comms runtime to go. A
    // session that stayed live could not show a wake, and the row says so.
    let mut live_before = true;
    for _ in 0..200 {
        live_before = state
            .session_service
            .comms_runtime(&planner_session)
            .await
            .is_some();
        if !live_before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    println!("ROW the planner's session live before the stored read: {live_before}");
    assert!(
        !live_before,
        "the unload left the planner's session live: the row could not show a wake"
    );
    let opens_before = state.store_opens_for_test();
    let stored = state
        .stored_members(&launch)
        .await
        .expect("the read is the console owner's")
        .expect("the stored roster of a mob that is not loaded");
    println!("ROW the stored roster of a mob that is not loaded: {stored:?}");
    assert_eq!(
        state.store_opens_for_test() - opens_before,
        1,
        "one open of that one store, and no other store opened"
    );
    let live_after = state
        .session_service
        .comms_runtime(&planner_session)
        .await
        .is_some();
    println!("ROW the planner's session live after the stored read: {live_after}");
    assert!(
        !live_after,
        "reading the stored roster woke the planner's session"
    );
    let cold: Vec<RosterFacts> = stored
        .iter()
        .map(|member| {
            (
                member.agent_identity.clone(),
                member.generation,
                member.role.clone(),
                member.labels.clone(),
                member.spawned_by.clone(),
                member.fork_source.clone(),
                member.bridge_session_id.clone(),
            )
        })
        .collect();
    assert_eq!(cold, loaded, "a cold row holds the loaded entry's facts");
    assert!(
        stored.iter().all(|member| !member.retirement_started),
        "no retirement of the planner was begun: {stored:?}"
    );

    // Nothing was loaded for it, and no actor was built.
    assert!(
        not_loaded(&state, &launch).await,
        "reading the stored roster loaded the mob"
    );
    assert!(
        not_loaded(&state, &helper).await,
        "reading the stored roster loaded the mob below"
    );
    let handles = state.mob_handles_snapshot().await.unwrap_or_default();
    assert!(
        handles
            .iter()
            .all(|(mob_id, _)| *mob_id != launch && *mob_id != helper),
        "reading the stored roster built an actor"
    );
    assert_eq!(
        state
            .stored_members(&MobId::from("stored-roster-no-such-mob"))
            .await
            .expect("the read is the console owner's"),
        None
    );
    destroy_all(&state).await;
}

/// A STORE THAT COULD NOT BE READ IS AN ERROR, NOT "NO STORE". The mob is
/// not loaded and its stored roster reads. Then its store file no longer
/// holds a store. The read answers an error: a caller is not told what it
/// is told for an id the host has no mob of, or for a loaded mob (`None`),
/// and never an empty roster. An id the host does not know still answers
/// `None`, and nothing was loaded.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_roster_whose_store_cannot_be_read_is_an_error() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) = planner_owning_a_quiet_helper(
        &state,
        "stored-roster-unreadable",
        "stored-roster-unreadable-helper",
    )
    .await;
    unload(&state, &[&launch, &helper]).await;
    assert!(
        state
            .stored_members(&launch)
            .await
            .expect("the read is the console owner's")
            .is_some(),
        "the control: the store reads"
    );

    let mob_root = MobMcpState::persistent_mob_root(&root.path().join("mob-stores"));
    let store = MobMcpState::persistent_storage_path(&mob_root, &launch);
    std::fs::write(&store, b"not a sqlite database").expect("overwrite the mob's store");
    for sidecar in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{sidecar}", store.display()));
    }

    let answered = state.stored_members(&launch).await;
    println!("ROW the stored roster of a store that cannot be read: {answered:?}");
    assert!(
        answered.is_err(),
        "a store that could not be read answered {answered:?}"
    );
    assert_eq!(
        state
            .stored_members(&MobId::from("stored-roster-unreadable-no-such-mob"))
            .await
            .expect("the read is the console owner's"),
        None
    );
    assert!(
        not_loaded(&state, &launch).await,
        "reading the stored roster loaded the mob"
    );
}

/// Record the mobs the host's after-destroy hook is called for. The hook is
/// where a host releases what it still holds of a destroyed mob, and it is
/// called before the destroyed mob's storage is cleaned up.
fn record_releases(state: &Arc<MobMcpState>) -> Arc<std::sync::Mutex<Vec<MobId>>> {
    let released: Arc<std::sync::Mutex<Vec<MobId>>> = Arc::default();
    let seen = Arc::clone(&released);
    state
        .set_after_destroy(Arc::new(move |mob: &MobId| {
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(mob.clone());
        }))
        .expect("bind the after-destroy hook");
    released
}

/// The mobs the hook was called for, each once, in the order of its first
/// call (a storage cleanup that is tried again calls the hook again).
fn releases_in_order(released: &Arc<std::sync::Mutex<Vec<MobId>>>) -> Vec<MobId> {
    let mut order: Vec<MobId> = Vec::new();
    for mob in released
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
    {
        if !order.contains(mob) {
            order.push(mob.clone());
        }
    }
    order
}

/// THE DESTROY OF A MOB ENDS THE MOBS ITS MEMBERS MADE, BEFORE ANYTHING OF
/// THE MOB IS RELEASED. The planner of the launch's mob created a helper
/// mob, which ends with its creator's session. The host destroys the
/// launch's mob. That destroy archives the planner's session, so the helper
/// mob is owed its end from then on, and the destroy gives it: the helper
/// mob is no mob of the host when the destroy answers, and the host was
/// told to release the helper mob before it was told to release the
/// launch's mob.
#[tokio::test(flavor = "multi_thread")]
async fn the_destroy_of_a_mob_ends_a_loaded_mob_its_member_made_first() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let released = record_releases(&state);
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "destroy-ends-loaded", "destroy-ends-loaded-helper")
            .await;
    assert!(
        !not_loaded(&state, &helper).await,
        "the control: the helper mob is loaded"
    );

    let answered = state.mob_destroy(&launch).await;
    let order = releases_in_order(&released);
    println!(
        "ROW the destroy of the launch's mob answered ok {}; released, in order: {order:?}",
        answered.is_ok()
    );
    answered.expect("destroy the launch's mob");
    assert!(
        !known(&state, &helper).await,
        "the helper mob outlived the destroy of the mob its creator sat in"
    );
    assert_eq!(
        order,
        vec![helper.clone(), launch.clone()],
        "the helper mob was not ended before the launch's mob was released"
    );
    destroy_all(&state).await;
}

/// A MOB A MEMBER MADE THAT IS NOT LOADED ENDS WITH THE DESTROY TOO. Both
/// mobs are unloaded and only the launch's mob is loaded again, as on a
/// host that unloads its idle mobs. The destroy of the launch's mob finds
/// the helper mob by its owner record, which the host reads without
/// loading the mob, and ends it before the launch's mob is released.
#[tokio::test(flavor = "multi_thread")]
async fn the_destroy_of_a_mob_ends_a_mob_its_member_made_that_is_not_loaded() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let released = record_releases(&state);
    let (launch, helper) = planner_owning_a_quiet_helper(
        &state,
        "destroy-ends-dormant",
        "destroy-ends-dormant-helper",
    )
    .await;
    unload(&state, &[&launch, &helper]).await;
    load(&state, &launch).await;
    assert!(
        not_loaded(&state, &helper).await,
        "the control: loading the launch's mob left the helper mob not loaded"
    );

    let answered = state.mob_destroy(&launch).await;
    let order = releases_in_order(&released);
    println!(
        "ROW the destroy beside a helper mob that is not loaded answered ok {}; released, in order: {order:?}",
        answered.is_ok()
    );
    answered.expect("destroy the launch's mob");
    assert!(
        !known(&state, &helper).await,
        "the helper mob that was not loaded outlived the destroy of the mob its creator sat in"
    );
    assert_eq!(
        order,
        vec![helper.clone(), launch.clone()],
        "the helper mob was not ended before the launch's mob was released"
    );
    destroy_all(&state).await;
}

/// A MOB MADE BY A MEMBER OF A MOB A MEMBER MADE ENDS TOO. The planner of
/// the launch's mob created a helper mob, and a member of that helper mob
/// created a mob of its own. The destroy of the launch's mob ends the
/// helper mob, whose own destroy ends the mob its member made: the three
/// are released innermost first.
#[tokio::test(flavor = "multi_thread")]
async fn the_destroy_of_a_mob_ends_the_mobs_made_below_the_mobs_its_members_made() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let released = record_releases(&state);
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "destroy-ends-nested", "destroy-ends-nested-helper")
            .await;
    let helpers_tools = seat_a_planner(&state, &helper).await;
    let innermost = a_quiet_mob_created_with(&helpers_tools, "destroy-ends-nested-innermost").await;
    assert!(
        known(&state, &innermost).await,
        "the control: the innermost mob is a mob of the host"
    );

    let answered = state.mob_destroy(&launch).await;
    let order = releases_in_order(&released);
    println!(
        "ROW the destroy over two levels of mobs answered ok {}; released, in order: {order:?}",
        answered.is_ok()
    );
    answered.expect("destroy the launch's mob");
    for (mob, what) in [(&helper, "helper"), (&innermost, "innermost")] {
        assert!(
            !known(&state, mob).await,
            "the {what} mob outlived the destroy of the launch's mob"
        );
    }
    assert_eq!(
        order,
        vec![innermost.clone(), helper.clone(), launch.clone()],
        "the mobs were not released innermost first"
    );
    destroy_all(&state).await;
}

/// A MOB MADE BY A MEMBER THAT WAS RETIRED BEFORE THE DESTROY ENDS WITH THE
/// DESTROY TOO. The planner created a helper mob and was retired: the
/// helper mob stands on, as a retire leaves it, and the planner is on no
/// roster any more. What still says whose the helper mob is, is its
/// creation record, which names the launch's mob at this incarnation. The
/// destroy of the launch's mob finds the helper mob by that record and
/// ends it before the launch's mob is released.
#[tokio::test(flavor = "multi_thread")]
async fn the_destroy_of_a_mob_ends_a_mob_made_by_a_member_retired_earlier() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let released = record_releases(&state);
    let (launch, helper) = planner_owning_a_quiet_helper(
        &state,
        "destroy-ends-retired",
        "destroy-ends-retired-helper",
    )
    .await;
    state
        .mob_retire(&launch, AgentIdentity::from("planner"))
        .await
        .expect("retire the planner");
    assert!(
        known(&state, &helper).await,
        "the control: the helper mob stands after its creator's retire"
    );

    let answered = state.mob_destroy(&launch).await;
    let order = releases_in_order(&released);
    println!(
        "ROW the destroy after the creator's retire answered ok {}; released, in order: {order:?}",
        answered.is_ok()
    );
    answered.expect("destroy the launch's mob");
    assert!(
        !known(&state, &helper).await,
        "the helper mob of a member retired earlier outlived the destroy of the launch's mob"
    );
    assert_eq!(
        order,
        vec![helper.clone(), launch.clone()],
        "the helper mob was not ended before the launch's mob was released"
    );
    destroy_all(&state).await;
}

/// A MOB A MEMBER MADE THAT CANNOT BE ENDED KEEPS THE DESTROY INCOMPLETE,
/// AND NOTHING OF THE DESTROYED MOB IS RELEASED MEANWHILE. A handle of the
/// helper mob is held outside the host, so the helper mob's own destroy
/// cannot settle its storage and answers incomplete. The destroy of the
/// launch's mob then answers incomplete too: the host is not told to
/// release the launch's mob, and the launch's store is still on disk. Once
/// the handle is let go, the same caller's destroy completes: the helper
/// mob is gone, the launch's mob is released and its store is removed.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_a_member_made_that_cannot_be_ended_keeps_the_destroy_incomplete() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let released = record_releases(&state);
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "destroy-ends-held", "destroy-ends-held-helper")
            .await;
    let mob_root = MobMcpState::persistent_mob_root(&root.path().join("mob-stores"));
    let launch_store = MobMcpState::persistent_storage_path(&mob_root, &launch);
    assert!(
        launch_store.exists(),
        "the control: the launch's mob has a store on disk"
    );
    let held = state
        .handle_for(&helper)
        .await
        .expect("a handle of the helper mob");

    let first = state.mob_destroy(&launch).await;
    let order = releases_in_order(&released);
    println!(
        "ROW the destroy beside a helper mob that cannot be ended: incomplete {}; released: {order:?}; the launch's store on disk: {}",
        matches!(first, Err(crate::MobMcpDestroyError::Incomplete { .. })),
        launch_store.exists()
    );
    assert!(
        matches!(first, Err(crate::MobMcpDestroyError::Incomplete { .. })),
        "the destroy did not answer incomplete beside a mob its member made that still stood: {first:?}"
    );
    assert!(
        !order.contains(&launch),
        "the host was told to release the launch's mob while a mob its member made still stood"
    );
    assert!(
        launch_store.exists(),
        "the launch's store was removed while a mob its member made still stood"
    );

    drop(held);
    let retried = state.mob_destroy(&launch).await;
    let order = releases_in_order(&released);
    println!(
        "ROW the same destroy asked again once the helper mob can be ended: ok {}; released: {order:?}; the launch's store on disk: {}",
        retried.is_ok(),
        launch_store.exists()
    );
    retried.expect("the destroy completes once the helper mob can be ended");
    assert!(
        !known(&state, &helper).await,
        "the helper mob outlived the completed destroy"
    );
    assert!(
        order.contains(&launch),
        "the completed destroy did not release the launch's mob"
    );
    assert!(
        !launch_store.exists(),
        "the completed destroy left the launch's store on disk"
    );
    destroy_all(&state).await;
}

/// WHO SEATED A MEMBER IS READ THE SAME FROM ITS MOB'S STORE AS FROM THE
/// LOADED MOB. The planner sits in the launch's mob, seated by the host's
/// call; with its own tool it created the mob below and seated one member
/// in it (`mob_spawn_member`). While both mobs are loaded the row takes
/// each member's seat from its mob's handle. After both were unloaded,
/// `stored_members_with_seats` answers for each mob the same members, each
/// with the seat its handle answered: the member below still names the
/// planner, its generation and the launch's mob as its creator. Nothing is
/// loaded for the read.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_members_seat_is_the_seat_its_loaded_mob_answered() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(root.path());
    let (launch, helper) =
        planner_owning_a_quiet_helper(&state, "stored-seat", "stored-seat-helper").await;
    let mut loaded = std::collections::BTreeMap::new();
    for mob in [&launch, &helper] {
        let handle = state.handle_for(mob).await.expect("the mob's handle");
        for entry in handle.list_all_members().await {
            let seat = handle.member_seat(&entry.agent_identity).await;
            assert!(
                seat.is_some(),
                "the loaded mob reads a seat of {}",
                entry.agent_identity
            );
            loaded.insert((mob.clone(), entry.agent_identity), seat);
        }
    }
    println!("ROW the seats the loaded mobs answer: {loaded:?}");
    assert_eq!(loaded.len(), 2, "one member in each mob: {loaded:?}");
    let below = loaded
        .iter()
        .find(|((mob, _), _)| mob == &helper)
        .and_then(|(_, seat)| seat.as_ref())
        .and_then(meerkat_mob::MemberSeat::recorded)
        .map(|recorded| {
            (
                recorded.parent_mob_id.clone(),
                recorded.creator_identity.clone(),
            )
        });
    assert_eq!(
        below,
        Some((launch.clone(), AgentIdentity::from("planner"))),
        "the member below is seated for the planner of the launch's mob"
    );

    unload(&state, &[&launch, &helper]).await;
    let mut stored = std::collections::BTreeMap::new();
    for mob in [&launch, &helper] {
        let rows = state
            .stored_members_with_seats(mob)
            .await
            .expect("the read is the console owner's")
            .expect("the stored roster of a mob that is not loaded");
        for row in rows {
            stored.insert((mob.clone(), row.member.agent_identity), row.seat);
        }
    }
    println!("ROW the seats the stores answer: {stored:?}");
    assert_eq!(
        stored, loaded,
        "each member reads the same seat from its mob's store as from its loaded mob"
    );
    assert!(
        not_loaded(&state, &launch).await && not_loaded(&state, &helper).await,
        "reading the stored seats loaded a mob"
    );
    assert_eq!(
        state
            .stored_members_with_seats(&MobId::from("stored-seat-no-such-mob"))
            .await
            .expect("the read is the console owner's"),
        None
    );
    destroy_all(&state).await;
}
