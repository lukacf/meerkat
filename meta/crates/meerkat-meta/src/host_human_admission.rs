//! Keep a Console interaction in its original admission attempt while an
//! edited member drains. The Console has already accepted the interaction.

use std::future::Future;

use meerkat_mob::{AgentIdentity, MemberWakeRefusal, MobError, MobHandle};
use tokio::time::{Instant, timeout_at};

/// The caller captures the immutable runtime, fence, delivery identity,
/// turn options and deadline once. Only the actor's typed pre-admission
/// refusal proves that no work was submitted. Neither a receipt nor an
/// unknown outcome may ever re-enter the actor.
pub(crate) async fn admit<T, Attempt>(
    handle: &MobHandle,
    identity: &AgentIdentity,
    session: Option<&meerkat_core::SessionId>,
    deadline: Instant,
    attempt: impl Fn() -> Attempt,
) -> Result<T, MobError>
where
    Attempt: Future<Output = Result<T, MobError>>,
{
    let Some(session) = session else {
        return attempt().await;
    };
    admit_with_release(identity, deadline, attempt, || {
        handle.wait_member_build_release(identity, session)
    })
    .await
}

async fn admit_with_release<T, Attempt, Wait>(
    identity: &AgentIdentity,
    deadline: Instant,
    attempt: impl Fn() -> Attempt,
    wait: impl Fn() -> Wait,
) -> Result<T, MobError>
where
    Attempt: Future<Output = Result<T, MobError>>,
    Wait: Future<Output = Result<(), MobError>>,
{
    loop {
        let result = attempt().await;
        if !matches!(
            &result,
            Err(MobError::MemberWakeRefused {
                member_id,
                refusal: MemberWakeRefusal::BuildReleasePending,
            }) if member_id == identity
        ) {
            return result;
        }
        // The watch can race with the close. Core checks the exact
        // registration even when the member is already live again.
        // No detached work survives a dropped admission future.
        match timeout_at(deadline, wait()).await {
            Ok(Ok(())) if Instant::now() < deadline => {}
            Ok(Err(error)) => return Err(error),
            _ => return result,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::Cell;
    use std::future::{pending, ready};
    use std::time::Duration;

    use super::*;

    fn refused(name: &str, refusal: MemberWakeRefusal) -> MobError {
        MobError::MemberWakeRefused {
            member_id: AgentIdentity::from(name),
            refusal,
        }
    }

    fn edited() -> MobError {
        refused("desk", MemberWakeRefusal::BuildReleasePending)
    }

    #[tokio::test(start_paused = true)]
    async fn two_edits_can_park_the_same_attempt_before_a_single_admission() {
        let releases = Cell::new(0);
        let admissions = Cell::new(0);
        let result = admit_with_release(
            &AgentIdentity::from("desk"),
            Instant::now() + Duration::from_secs(1),
            || {
                ready(if releases.get() < 2 {
                    Err(edited())
                } else {
                    admissions.set(admissions.get() + 1);
                    Ok("native receipt")
                })
            },
            || {
                releases.set(releases.get() + 1);
                ready(Ok(()))
            },
        )
        .await;
        assert_eq!(result.unwrap(), "native receipt");
        assert_eq!(admissions.get(), 1);
        assert_eq!(releases.get(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn other_member_refusals_and_unknown_execution_fate_are_terminal() {
        for error in [
            refused("other", MemberWakeRefusal::BuildReleasePending),
            refused("desk", MemberWakeRefusal::ResumeGateUnavailable),
            MobError::ActorCommandTimedOut {
                command_kind: "SubmitWork",
                stage: "reply",
            },
        ] {
            let original = error.to_string();
            let error = Cell::new(Some(error));
            let result = admit_with_release(
                &AgentIdentity::from("desk"),
                Instant::now() + Duration::from_secs(1),
                || ready(Err::<(), _>(error.take().expect("only one attempt"))),
                || -> std::future::Ready<Result<(), MobError>> {
                    panic!("no wait on any other outcome")
                },
            )
            .await;
            assert_eq!(result.unwrap_err().to_string(), original);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn release_timeout_keeps_the_original_refusal_and_absolute_deadline() {
        let attempts = Cell::new(0);
        let deadline = Instant::now() + Duration::from_secs(1);
        let result = admit_with_release(
            &AgentIdentity::from("desk"),
            deadline,
            || {
                attempts.set(attempts.get() + 1);
                ready(Err::<(), _>(edited()))
            },
            pending,
        )
        .await;
        assert_eq!(Instant::now(), deadline);
        assert_eq!(attempts.get(), 1);
        assert!(matches!(
            result,
            Err(MobError::MemberWakeRefused {
                refusal: MemberWakeRefusal::BuildReleasePending,
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_while_parked_drops_the_observation_without_dispatch() {
        let attempts = Cell::new(0);
        let (release, observer) = tokio::sync::watch::channel(());
        let desk = AgentIdentity::from("desk");
        {
            let admission = admit_with_release(
                &desk,
                Instant::now() + Duration::from_secs(1),
                || {
                    attempts.set(attempts.get() + 1);
                    ready(Err::<(), _>(edited()))
                },
                move || {
                    let mut changes = observer.clone();
                    async move {
                        changes.changed().await.unwrap();
                        Ok(())
                    }
                },
            );
            tokio::select! {
                biased;
                _ = admission => panic!("the release has not happened"),
                () = ready(()) => {}
            }
        }
        assert_eq!(attempts.get(), 1);
        assert!(release.send(()).is_err());
    }
}
