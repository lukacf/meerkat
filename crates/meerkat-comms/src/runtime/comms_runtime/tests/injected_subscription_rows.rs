//! The sender of a subscription that this runtime's own event injector made,
//! taken by the lookup and given back.
//!
//! Such a subscription reserves no interaction stream, so the stream
//! registry never holds an entry for it. Its sender still has to go back:
//! the drain takes it for the admission of the subscription's delivery, and
//! when that admission fails the delivery is kept for a later attempt whose
//! run the subscription's caller reads.

use super::*;
use meerkat_core::event_injector::InteractionSubscription;
use meerkat_core::types::{ContentInput, HandlingMode};
use tokio::sync::mpsc::error::TryRecvError;

/// A comms runtime whose inbox admits a plain event: the session's peer
/// authority is installed, as on a runtime that serves a session.
fn inproc_runtime(label: &str) -> CommsRuntime {
    inproc_only_with_test_peer_authority(&format!("{label}-{}", Uuid::new_v4().simple()))
}

/// Inject an event with a subscription through the injector the runtime
/// hands out.
fn subscribe(runtime: &CommsRuntime) -> InteractionSubscription {
    runtime
        .interaction_event_injector()
        .inject_with_subscription(
            ContentInput::Text("hello".to_string()),
            PlainEventSource::Rpc,
            HandlingMode::Queue,
            None,
        )
        .expect("the event is queued with its subscription")
}

/// A sender taken by the lookup and given back is found by the next lookup,
/// and the subscription is open throughout: its receiver reads an empty
/// stream, not a closed one. The sender found is the subscription's own:
/// once it is dropped the receiver reads the stream as closed.
#[tokio::test]
async fn a_subscription_sender_given_back_is_found_again_and_its_subscription_stays_open() {
    let runtime = inproc_runtime("injected-give-back");
    let mut subscription = subscribe(&runtime);

    let taken = CoreCommsRuntime::interaction_subscriber(&runtime, &subscription.id)
        .expect("the subscription's sender is found by the lookup");
    assert!(
        CoreCommsRuntime::interaction_subscriber(&runtime, &subscription.id).is_none(),
        "the lookup removes the sender"
    );
    CoreCommsRuntime::return_interaction_subscriber(&runtime, &subscription.id, taken);
    assert!(
        matches!(subscription.events.try_recv(), Err(TryRecvError::Empty)),
        "a subscription whose sender was given back is still open"
    );

    let found = CoreCommsRuntime::interaction_subscriber(&runtime, &subscription.id)
        .expect("a subscription's sender given back is found by the next lookup");
    assert!(
        matches!(subscription.events.try_recv(), Err(TryRecvError::Empty)),
        "the subscription is open while the sender found is held"
    );
    drop(found);
    assert!(
        matches!(
            subscription.events.try_recv(),
            Err(TryRecvError::Disconnected)
        ),
        "the sender found was the subscription's own: without it the stream is closed"
    );
}

/// Nothing goes back once the subscription's receiver is gone: nobody reads
/// the stream, so the next lookup is empty.
#[tokio::test]
async fn a_subscription_sender_is_not_given_back_once_its_receiver_is_gone() {
    let runtime = inproc_runtime("injected-receiver-gone");
    let subscription = subscribe(&runtime);
    let id = subscription.id;

    let taken = CoreCommsRuntime::interaction_subscriber(&runtime, &id)
        .expect("the subscription's sender is found by the lookup");
    drop(subscription);
    CoreCommsRuntime::return_interaction_subscriber(&runtime, &id, taken);
    assert!(
        CoreCommsRuntime::interaction_subscriber(&runtime, &id).is_none(),
        "a subscription whose receiver is gone gets nothing back"
    );
}

/// A give-back never replaces a sender that is registered under the id: the
/// next lookup finds the registered one.
#[tokio::test]
async fn a_give_back_never_replaces_a_sender_registered_under_the_id() {
    let runtime = inproc_runtime("injected-registered");
    let subscription = subscribe(&runtime);

    let taken = CoreCommsRuntime::interaction_subscriber(&runtime, &subscription.id)
        .expect("the subscription's sender is found by the lookup");
    let (registered, _registered_events) = mpsc::channel::<meerkat_core::AgentEvent>(1);
    runtime
        .subscriber_registry
        .lock()
        .insert(subscription.id.0, registered.clone());
    CoreCommsRuntime::return_interaction_subscriber(&runtime, &subscription.id, taken);

    let found = CoreCommsRuntime::interaction_subscriber(&runtime, &subscription.id)
        .expect("the registered sender is found by the lookup");
    assert!(
        found.same_channel(&registered),
        "the sender found is the registered one, not the one given back"
    );
}

/// The runtime remembers a bounded number of its injector's subscriptions.
/// A subscription whose id newer ones pushed out loses the give-back and
/// nothing else: the lookup still finds its sender, and when the sender is
/// given back it is dropped, so the subscription reads its stream as closed.
/// A subscription the runtime still remembers is given back.
#[tokio::test]
async fn a_subscription_pushed_out_of_the_runtimes_record_loses_only_the_give_back() {
    let runtime = inproc_runtime("injected-bound");
    *runtime.injected_subscription_ids.lock() =
        crate::event_injector::InjectedSubscriptionIds::with_capacity(2);
    let mut oldest = subscribe(&runtime);
    let _second = subscribe(&runtime);
    let mut newest = subscribe(&runtime);

    let taken = CoreCommsRuntime::interaction_subscriber(&runtime, &oldest.id)
        .expect("the lookup finds the sender of a subscription whose id was pushed out");
    assert!(
        matches!(oldest.events.try_recv(), Err(TryRecvError::Empty)),
        "the subscription is open while its sender is held"
    );
    CoreCommsRuntime::return_interaction_subscriber(&runtime, &oldest.id, taken);
    assert!(
        CoreCommsRuntime::interaction_subscriber(&runtime, &oldest.id).is_none(),
        "a subscription whose id was pushed out gets nothing back"
    );
    assert!(
        matches!(oldest.events.try_recv(), Err(TryRecvError::Disconnected)),
        "its receiver reads the stream as closed"
    );

    let taken = CoreCommsRuntime::interaction_subscriber(&runtime, &newest.id)
        .expect("the newest subscription's sender is found by the lookup");
    CoreCommsRuntime::return_interaction_subscriber(&runtime, &newest.id, taken);
    let _found = CoreCommsRuntime::interaction_subscriber(&runtime, &newest.id)
        .expect("a subscription the runtime still remembers is given back");
    assert!(
        matches!(newest.events.try_recv(), Err(TryRecvError::Empty)),
        "and it is still open"
    );
}
