//! A MOB BELOW THAT THE CALLER OF AN AGENT'S TOOL MAY NOT VIEW IS LEFT OUT.
//!
//! The read leaves such a mob out before it is observed and marks the mob
//! it was found below. These rows state what the decision is then given:
//! the tree the same read would have taken had the left-out mob not
//! existed, mob for mob, so that the composed answer is the same answer.

use super::*;

/// The planner's mob as the read takes it while the planner owns the
/// helper mob (one member) and a second mob the caller may not view (one
/// member, `s.inner`): two unmatched operations, the second mob left out.
fn planner_beside_a_left_out_mob(quiet: &MobIdleObservation, s: &Sessions) -> TreeMob {
    let mut asked = held_still(
        None,
        &owned_unread(quiet, 2),
        &[&s.planner, &s.worker],
        &[
            Some(&s.planner),
            Some(&s.worker),
            Some(&s.helper),
            Some(&s.inner),
        ],
    );
    asked.hidden_below = true;
    asked
}

/// What the decision reads of a tree: each mob's two observations and
/// whether it held still. The operations a mob's sessions hold and the
/// mark of a left-out mob are inputs of [`leave_out_hidden`], not of the
/// decision.
fn as_decided(
    tree: &[TreeMob],
) -> Vec<(Option<MobIdleObservation>, Option<MobIdleObservation>, bool)> {
    tree.iter()
        .map(|mob| (mob.first, mob.second, mob.held_still))
        .collect()
}

/// A LEFT-OUT MOB BESIDE A MOB THAT WAS READ. The planner owns the helper
/// mob, which was read, and a second mob, which was left out. What the
/// caller is given is the tree of the planner and the helper mob alone:
/// one unmatched operation, the helper's, and the same decision, `idle`
/// while the helper mob is quiet and `busy` while it is busy.
#[tokio::test]
async fn a_left_out_mob_beside_a_read_mob_leaves_the_tree_of_the_read_mob() {
    let quiet = &quiet().await;
    let s = Sessions::new();
    let without = planner_and_quiet_helper(quiet, &s);

    let mut with = vec![
        planner_beside_a_left_out_mob(quiet, &s),
        held_still(Some(&s.planner), quiet, &[&s.helper], &[Some(&s.helper)]),
    ];
    // As it was read, the tree is not covered: an operation is left over.
    assert_eq!(compose(&with), None);
    leave_out_hidden(&mut with);
    println!(
        "ROW a left-out mob beside a quiet read mob: {:?}",
        compose(&with)
    );
    assert_eq!(as_decided(&with), as_decided(&without));
    assert_eq!(compose(&with), Some(ComposedStanding::Idle));
    assert_eq!(compose(&with), compose(&without));

    let mut asked_once = planner_beside_a_left_out_mob(quiet, &s);
    asked_once.second = None;
    asked_once.held_still = false;
    let mut with_busy = vec![asked_once, busy_leaf(&s.planner, quiet, &[&s.helper])];
    leave_out_hidden(&mut with_busy);
    println!(
        "ROW a left-out mob beside a busy read mob: {:?}",
        compose(&with_busy)
    );
    assert_eq!(with_busy[0].first, Some(owned_unread(quiet, 1)));
    assert_eq!(compose(&with_busy), Some(ComposedStanding::Busy));
}

/// A LEFT-OUT MOB ALONE. Every mob found below the planner's mob was left
/// out. What the caller is given is the mob with no mob below it, in each
/// phase of a member below: seated (the cause), being seated or retired
/// (busy by that member alone), and both. It is the quiet mob's own
/// observation, and nothing is composed over it.
#[tokio::test]
async fn a_mob_whose_mobs_below_were_all_left_out_reads_as_with_none() {
    let quiet = &quiet().await;
    let s = Sessions::new();
    let asked_alone = |observation: &MobIdleObservation| {
        let mut asked = held_still(
            None,
            observation,
            &[&s.planner, &s.worker],
            &[Some(&s.planner), Some(&s.worker), Some(&s.inner)],
        );
        asked.hidden_below = true;
        asked
    };
    let mut in_transit = *quiet;
    in_transit.accounted.member_work = 1;
    in_transit.accounted.member_work_seating_only = 1;
    assert_eq!(in_transit.standing(), MobStanding::Busy);
    let mut seated_and_in_transit = in_transit;
    seated_and_in_transit.unread.owned_mob_members_unread = 1;

    for (when, observation) in [
        ("a member seated", owned_unread(quiet, 1)),
        ("a member being seated or retired", in_transit),
        ("one seated, one in transit", seated_and_in_transit),
    ] {
        let mut tree = vec![asked_alone(&observation)];
        leave_out_hidden(&mut tree);
        println!(
            "ROW every mob below left out, {when}: {:?}",
            tree[0].first.map(|read| read.standing())
        );
        assert_eq!(tree[0].first, Some(*quiet), "{when}");
        assert_eq!(tree[0].second, Some(*quiet), "{when}");
        assert_eq!(compose(&tree), None, "{when}");
    }

    // The mob's own work stays its own: a member with work of its own
    // beside a seating in flight keeps the mob busy.
    let mut own_work = in_transit;
    own_work.accounted.member_work = 2;
    let mut tree = vec![asked_alone(&own_work)];
    leave_out_hidden(&mut tree);
    assert_eq!(
        tree[0].first.map(|read| read.standing()),
        Some(MobStanding::Busy)
    );
}

/// NO MOB LEFT OUT, NOTHING CHANGED. A tree no mob was left out of is
/// given as it was read: the console owner's read, and an agent's whose
/// caller may view every mob below.
#[tokio::test]
async fn a_tree_no_mob_was_left_out_of_is_given_as_it_was_read() {
    let quiet = &quiet().await;
    let s = Sessions::new();
    for tree in [
        planner_and_quiet_helper(quiet, &s),
        planner_and_two_helpers(quiet, &s),
    ] {
        let mut given = tree.clone();
        leave_out_hidden(&mut given);
        assert_eq!(given, tree);
    }
}
