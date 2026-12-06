//! The roster's guard: [`MobHandle::while_member_generation`] runs an
//! operation only while the roster holds a member at the generation the
//! caller names, [`MobHandle::while_member_generation_known_ended`] only
//! while the mob knows that generation was held and has since ended, and
//! each holds the roster's read side across it.

use super::*;
use crate::{MemberGenerationEnd, RosterGuard};

fn generation_of(roster: &Roster, identity: &AgentIdentity) -> Generation {
    roster
        .get_by_identity(identity)
        .expect("the member's entry")
        .generation
}

#[tokio::test]
async fn an_operation_runs_only_while_the_roster_holds_the_member_at_that_generation() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let identity = AgentIdentity::from("w-guard");
    handle
        .spawn_spec(SpawnMemberSpec::new("worker", identity.as_str()))
        .await
        .expect("spawn");
    let seated = generation_of(&handle.roster().await, &identity);

    let mut ran = 0;
    assert_eq!(
        handle.while_member_generation(&identity, seated, || ran += 1),
        RosterGuard::Ran(())
    );
    let another = Generation::new(seated.get() + 1);
    assert_eq!(
        handle.while_member_generation(&identity, another, || ran += 1),
        RosterGuard::NotSo,
        "another generation of the member"
    );
    assert_eq!(
        handle.while_member_generation(&AgentIdentity::from("nobody"), seated, || ran += 1),
        RosterGuard::NotSo,
        "a name the roster does not hold"
    );
    assert_eq!(ran, 1, "the operation ran once");

    // A roster change in progress: the operation is not run, and it runs
    // again once the change is over. The read never waits.
    let changing = handle.hold_roster_write_for_test().await;
    assert_eq!(
        handle.while_member_generation(&identity, seated, || ran += 1),
        RosterGuard::RosterChanging,
        "while the roster is being changed: nothing was read, so it is not \"not so\""
    );
    drop(changing);
    assert_eq!(
        handle.while_member_generation(&identity, seated, || ran += 1),
        RosterGuard::Ran(()),
        "after the change"
    );
    assert_eq!(ran, 2);

    // While the operation is inside, a roster change waits for it.
    let waited = handle.while_member_generation(&identity, seated, || {
        let writer = Arc::clone(&handle.roster).try_write_owned();
        writer.is_err()
    });
    assert_eq!(
        waited,
        RosterGuard::Ran(true),
        "no roster write is admitted meanwhile"
    );
}

#[tokio::test]
async fn a_generation_has_ended_only_where_the_mob_knows_it_was_held_and_ended() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let identity = AgentIdentity::from("w-ended");
    let nobody = AgentIdentity::from("nobody");
    assert_eq!(
        handle.member_generation_ended(&nobody, Generation::INITIAL),
        MemberGenerationEnd::CannotTell,
        "a name the mob never placed: it cannot tell"
    );
    handle
        .spawn_spec(SpawnMemberSpec::new("worker", identity.as_str()))
        .await
        .expect("spawn");
    let seated = generation_of(&handle.roster().await, &identity);
    let never_held = Generation::new(seated.get() + 1);

    let mut ran = 0;
    assert_eq!(
        handle.member_generation_ended(&identity, seated),
        MemberGenerationEnd::Stands,
        "the roster holds the member at that generation: it stands"
    );
    assert_eq!(
        handle.while_member_generation_known_ended(&identity, seated, || ran += 1),
        RosterGuard::NotSo,
        "nothing runs on a seat that stands"
    );
    assert_eq!(
        handle.member_generation_ended(&identity, never_held),
        MemberGenerationEnd::CannotTell,
        "a generation the mob never placed the member in: it cannot tell"
    );
    assert_eq!(
        handle.while_member_generation_known_ended(&identity, never_held, || ran += 1),
        RosterGuard::NotSo,
        "nothing runs on a generation that was never held"
    );
    assert_eq!(
        handle.while_member_generation_known_ended(&nobody, seated, || ran += 1),
        RosterGuard::NotSo,
        "nothing runs for a name the mob never placed"
    );
    assert_eq!(ran, 0);

    // Retired with no successor: the retirement is on the machine's record.
    handle.retire(identity.clone()).await.expect("retire");
    for _ in 0..400 {
        if handle.member_generation_ended(&identity, seated) == MemberGenerationEnd::Ended {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(
        handle.member_generation_ended(&identity, seated),
        MemberGenerationEnd::Ended,
        "retired on record: it has ended"
    );
    assert!(
        handle.roster().await.get_by_identity(&identity).is_none(),
        "the roster holds the member no longer"
    );
    assert_eq!(
        handle.member_generation_ended(&identity, never_held),
        MemberGenerationEnd::CannotTell,
        "a generation above every one the member was placed in, after its retirement"
    );

    // A roster change in progress: nothing is read, which is not "cannot
    // tell", and nothing runs.
    let changing = handle.hold_roster_write_for_test().await;
    assert_eq!(
        handle.member_generation_ended(&identity, seated),
        MemberGenerationEnd::RosterChanging
    );
    assert_eq!(
        handle.while_member_generation_known_ended(&identity, seated, || ran += 1),
        RosterGuard::RosterChanging,
        "while the roster is being changed: nothing was read"
    );
    drop(changing);
    assert_eq!(
        handle.while_member_generation_known_ended(&identity, seated, || ran += 1),
        RosterGuard::Ran(()),
        "after the member is gone"
    );

    // Placed again under the same name: a later generation, so the first
    // one has ended and the new one stands.
    handle
        .spawn_spec(SpawnMemberSpec::new("worker", identity.as_str()))
        .await
        .expect("spawn again");
    let successor = generation_of(&handle.roster().await, &identity);
    assert!(
        successor > seated,
        "a member placed again holds a later generation, never an earlier one"
    );
    assert_eq!(
        handle.member_generation_ended(&identity, seated),
        MemberGenerationEnd::Ended,
        "a later generation is placed: the first has ended"
    );
    assert_eq!(
        handle.while_member_generation_known_ended(&identity, seated, || ran += 1),
        RosterGuard::Ran(()),
    );
    assert_eq!(
        handle.member_generation_ended(&identity, successor),
        MemberGenerationEnd::Stands,
        "the successor's generation stands"
    );
    assert_eq!(
        handle.while_member_generation_known_ended(&identity, successor, || ran += 1),
        RosterGuard::NotSo,
    );
    assert_eq!(ran, 2, "the operation ran twice");

    // While the operation is inside, a roster change waits for it.
    let waited = handle.while_member_generation_known_ended(&identity, seated, || {
        let writer = Arc::clone(&handle.roster).try_write_owned();
        writer.is_err()
    });
    assert_eq!(
        waited,
        RosterGuard::Ran(true),
        "no roster write is admitted meanwhile"
    );
}
