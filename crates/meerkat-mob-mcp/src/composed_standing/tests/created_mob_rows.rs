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

/// Unload passes until the host holds every one of `mobs` as not loaded.
async fn unload(state: &Arc<MobMcpState>, mobs: &[&MobId]) {
    let unloaded = tokio::time::timeout(Duration::from_mins(1), async {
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
async fn asked_until<Asked>(
    when: &str,
    mut ask: impl FnMut() -> Asked,
    wanted: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value
where
    Asked: std::future::Future<Output = serde_json::Value>,
{
    let mut last = serde_json::Value::Null;
    let settled = tokio::time::timeout(Duration::from_secs(30), async {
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
    let nobody_loaded = json!(
        state
            .members_standing(&launch, &nobody)
            .await
            .expect("the named members' standing")
    );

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
    let nobody_unloaded = json!(
        state
            .members_standing(&launch, &nobody)
            .await
            .expect("the named members' standing")
    );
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
    let cold = asked().await;
    println!("ROW the planner, a kickoff owed, its mob not loaded: {cold}");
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
    let held = tokio::time::timeout(Duration::from_secs(30), async {
        while while_owed.len() < 3 {
            let before = owed_now().await;
            let words = asked().await;
            if before && owed_now().await {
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
    let settled = tokio::time::timeout(Duration::from_secs(30), async {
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
