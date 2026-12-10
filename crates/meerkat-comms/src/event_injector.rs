//! Concrete `EventInjector` implementation wrapping `InboxSender`.

use crate::inbox::{AdmissionOutcome, DropReason, InboxSender};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::types::InboxItem;
use meerkat_core::PlainEventSource;
use meerkat_core::event_injector::{EventInjector, EventInjectorError};
use meerkat_core::types::{ContentInput, HandlingMode, RenderMetadata};

/// Shared subscriber registry for interaction-scoped event streaming.
///
/// Maps interaction UUIDs to event senders. Entries are inserted by
/// `inject_with_subscription()` and removed (one-shot) by
/// `CommsRuntime::interaction_subscriber()`.
pub type SubscriberRegistry = std::sync::Arc<
    parking_lot::Mutex<
        std::collections::HashMap<uuid::Uuid, tokio::sync::mpsc::Sender<meerkat_core::AgentEvent>>,
    >,
>;

/// Create an empty subscriber registry.
pub fn new_subscriber_registry() -> SubscriberRegistry {
    std::sync::Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()))
}

/// How many ids of its own injector's subscriptions a comms runtime
/// remembers.
///
/// An id is read only while the delivery of its subscription is still
/// queued: the drain takes the subscription's sender for the delivery's
/// admission and gives it back when that admission fails and the delivery is
/// kept. A queue holds at most its capacity of deliveries (1024 by default),
/// its deliveries leave it from the front, a full queue refuses an
/// injection, and a refused injection records no id, so the ids of the
/// queued deliveries are among the newest 1024. The figure is four times
/// that, the same as the bound of the abandoned-stream projection: a margin
/// that costs two copies of a 16-byte id for each place. Were an id pushed
/// out while its delivery is still queued, it would lose the give-back and
/// nothing else: its subscription would read a closed stream when an
/// admission of the delivery fails.
pub(crate) const INJECTED_SUBSCRIPTION_IDS_CAPACITY: usize = 4096;

/// The ids of the subscriptions a comms runtime's own event injector made
/// without a stream reservation. Bounded: the oldest id leaves when a new one
/// would exceed the capacity, and nothing else ends an id. It is read for
/// one decision only, whether a subscription's sender that has no stream
/// entry may go back into the subscriber registry.
pub(crate) struct InjectedSubscriptionIds {
    capacity: usize,
    order: std::collections::VecDeque<uuid::Uuid>,
    ids: std::collections::HashSet<uuid::Uuid>,
}

impl InjectedSubscriptionIds {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            order: std::collections::VecDeque::new(),
            ids: std::collections::HashSet::new(),
        }
    }

    /// Record the id of a subscription whose event is queued. The oldest ids
    /// leave until the new one fits.
    pub(crate) fn remember(&mut self, id: uuid::Uuid) {
        if self.capacity == 0 || !self.ids.insert(id) {
            return;
        }
        self.order.push_back(id);
        while self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
    }

    pub(crate) fn contains(&self, id: &uuid::Uuid) -> bool {
        self.ids.contains(id)
    }
}

/// The id set a comms runtime shares with the event injectors it hands out.
pub(crate) type SharedInjectedSubscriptionIds =
    std::sync::Arc<parking_lot::Mutex<InjectedSubscriptionIds>>;

/// Create an empty id set of the standing capacity.
pub(crate) fn new_injected_subscription_ids() -> SharedInjectedSubscriptionIds {
    std::sync::Arc::new(parking_lot::Mutex::new(
        InjectedSubscriptionIds::with_capacity(INJECTED_SUBSCRIPTION_IDS_CAPACITY),
    ))
}

/// Injects plain events into the comms inbox.
///
/// This is the concrete implementation of `EventInjector` that wraps an
/// `InboxSender`. Surfaces receive `Arc<dyn EventInjector>` — this type
/// never leaks into meerkat-core.
pub struct CommsEventInjector {
    sender: InboxSender,
    subscriber_registry: SubscriberRegistry,
    /// The id set of the comms runtime that handed this injector out. An
    /// injector built by [`Self::new`] has none: the sender of a subscription
    /// it makes is not given back when the admission of its delivery fails.
    injected_subscription_ids: Option<SharedInjectedSubscriptionIds>,
}

impl CommsEventInjector {
    /// Create a new injector wrapping the given inbox sender and subscriber registry.
    ///
    /// An injector built here shares no record of its subscriptions with a
    /// comms runtime. When the admission of a subscription's delivery fails
    /// and the delivery is kept for a later attempt, the subscription reads a
    /// closed stream. The injector a comms runtime hands out keeps such a
    /// subscription open.
    pub fn new(sender: InboxSender, registry: SubscriberRegistry) -> Self {
        Self {
            sender,
            subscriber_registry: registry,
            injected_subscription_ids: None,
        }
    }

    /// The injector a comms runtime hands out: the ids of the subscriptions
    /// it makes are recorded in the runtime's id set.
    pub(crate) fn for_runtime(
        sender: InboxSender,
        registry: SubscriberRegistry,
        injected_subscription_ids: SharedInjectedSubscriptionIds,
    ) -> Self {
        Self {
            sender,
            subscriber_registry: registry,
            injected_subscription_ids: Some(injected_subscription_ids),
        }
    }

    /// Inject a plain event stamped with a caller-chosen interaction id.
    ///
    /// Unlike [`EventInjector::inject`] (which injects with `interaction_id:
    /// None`), this stamps the injected inbox item with `interaction_id`, so a
    /// caller that returns the same id as a public handle yields a *correlated*
    /// interaction id — the returned handle correlates with the injected event
    /// rather than being a fresh unrelated UUID. No subscriber channel is
    /// reserved (that is
    /// [`SubscribableInjector::inject_with_subscription`](meerkat_core::event_injector::SubscribableInjector::inject_with_subscription)'s
    /// job); this is the non-stream correlation case.
    pub fn inject_with_interaction_id(
        &self,
        interaction_id: uuid::Uuid,
        content: ContentInput,
        source: PlainEventSource,
        handling_mode: HandlingMode,
        render_metadata: Option<RenderMetadata>,
    ) -> Result<(), EventInjectorError> {
        let body = content.text_content();
        let blocks = match content {
            ContentInput::Text(_) => None,
            ContentInput::Blocks(blocks) => Some(blocks),
        };
        match self.sender.send_classified(InboxItem::PlainEvent {
            body,
            source,
            handling_mode,
            interaction_id: Some(interaction_id),
            blocks,
            render_metadata,
            objective_id: None,
            input_identity: None,
        }) {
            AdmissionOutcome::Admitted => Ok(()),
            AdmissionOutcome::Dropped { reason } => Err(drop_reason_to_injector_error(reason)),
        }
    }
}

impl EventInjector for CommsEventInjector {
    fn inject(
        &self,
        content: ContentInput,
        source: PlainEventSource,
        handling_mode: HandlingMode,
        render_metadata: Option<RenderMetadata>,
    ) -> Result<(), EventInjectorError> {
        let body = content.text_content();
        let blocks = match content {
            ContentInput::Text(_) => None,
            ContentInput::Blocks(blocks) => Some(blocks),
        };
        match self.sender.send_classified(InboxItem::PlainEvent {
            body,
            source,
            handling_mode,
            interaction_id: None,
            blocks,
            render_metadata,
            objective_id: None,
            input_identity: None,
        }) {
            AdmissionOutcome::Admitted => Ok(()),
            AdmissionOutcome::Dropped { reason } => Err(drop_reason_to_injector_error(reason)),
        }
    }
}

fn drop_reason_to_injector_error(reason: DropReason) -> EventInjectorError {
    match reason {
        DropReason::InboxFull => EventInjectorError::Full,
        DropReason::SessionClosed => EventInjectorError::Closed,
        // Plain events never hit the peer-auth gate (auth classification is
        // external-envelope-only), but an ingress-stage rejection still maps
        // to Closed from the caller's perspective — the event did not reach
        // the agent.
        DropReason::UntrustedSender | DropReason::ClassificationRejected => {
            EventInjectorError::Closed
        }
    }
}

impl meerkat_core::event_injector::SubscribableInjector for CommsEventInjector {
    fn inject_with_delivery_identity(
        &self,
        input_identity: meerkat_core::service::StartTurnInputIdentity,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        content: ContentInput,
        source: PlainEventSource,
        handling_mode: HandlingMode,
        render_metadata: Option<RenderMetadata>,
    ) -> Result<(), EventInjectorError> {
        let correlation_id = uuid::Uuid::parse_str(&input_identity.correlation_id)
            .map_err(|_| EventInjectorError::Closed)?;
        let body = content.text_content();
        let blocks = match content {
            ContentInput::Text(_) => None,
            ContentInput::Blocks(blocks) => Some(blocks),
        };
        match self.sender.send_classified(InboxItem::PlainEvent {
            body,
            source,
            handling_mode,
            interaction_id: Some(correlation_id),
            blocks,
            render_metadata,
            objective_id,
            input_identity: Some(input_identity),
        }) {
            AdmissionOutcome::Admitted => Ok(()),
            AdmissionOutcome::Dropped { reason } => Err(drop_reason_to_injector_error(reason)),
        }
    }

    fn inject_with_turn_identity(
        &self,
        interaction_id: Option<meerkat_core::interaction::InteractionId>,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        content: ContentInput,
        source: PlainEventSource,
        handling_mode: HandlingMode,
        render_metadata: Option<RenderMetadata>,
    ) -> Result<(), EventInjectorError> {
        let body = content.text_content();
        let blocks = match content {
            ContentInput::Text(_) => None,
            ContentInput::Blocks(blocks) => Some(blocks),
        };
        match self.sender.send_classified(InboxItem::PlainEvent {
            body,
            source,
            handling_mode,
            interaction_id: interaction_id.map(|id| id.0),
            blocks,
            render_metadata,
            objective_id,
            input_identity: None,
        }) {
            AdmissionOutcome::Admitted => Ok(()),
            AdmissionOutcome::Dropped { reason } => Err(drop_reason_to_injector_error(reason)),
        }
    }

    fn inject_with_subscription(
        &self,
        content: ContentInput,
        source: PlainEventSource,
        handling_mode: HandlingMode,
        render_metadata: Option<RenderMetadata>,
    ) -> Result<meerkat_core::event_injector::InteractionSubscription, EventInjectorError> {
        let id = uuid::Uuid::new_v4();
        let (tx, rx) = tokio::sync::mpsc::channel(4096);
        let body = content.text_content();
        let blocks = match content {
            ContentInput::Text(_) => None,
            ContentInput::Blocks(blocks) => Some(blocks),
        };

        // The runtime's id set is locked from before the sender is
        // registered until the id is recorded: the give-back of a sender the
        // drain took reads the set only after that, so it never misses the
        // id of an event that is queued. A refused injection records no id
        // and so pushes no standing id out.
        let mut injected_ids = self
            .injected_subscription_ids
            .as_ref()
            .map(|ids| ids.lock());

        // Store subscriber in registry
        self.subscriber_registry.lock().insert(id, tx);

        // Send to inbox with interaction_id
        if let AdmissionOutcome::Dropped { reason } =
            self.sender.send_classified(InboxItem::PlainEvent {
                body,
                source,
                handling_mode,
                interaction_id: Some(id),
                blocks,
                render_metadata,
                objective_id: None,
                input_identity: None,
            })
        {
            // Clean up subscriber on send failure
            self.subscriber_registry.lock().remove(&id);
            return Err(drop_reason_to_injector_error(reason));
        }
        if let Some(ids) = injected_ids.as_mut() {
            ids.remember(id);
        }
        drop(injected_ids);

        Ok(meerkat_core::event_injector::InteractionSubscription {
            id: meerkat_core::InteractionId(id),
            events: rx,
        })
    }

    fn inject_with_interaction_id(
        &self,
        interaction_id: meerkat_core::InteractionId,
        content: ContentInput,
        source: PlainEventSource,
        handling_mode: HandlingMode,
        render_metadata: Option<RenderMetadata>,
    ) -> Result<(), EventInjectorError> {
        CommsEventInjector::inject_with_interaction_id(
            self,
            interaction_id.0,
            content,
            source,
            handling_mode,
            render_metadata,
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::classify::test_support;
    use crate::inbox::Inbox;
    use crate::trust::TrustStore;

    #[cfg(feature = "workspace-tests")]
    fn classified_inbox() -> (Inbox, InboxSender) {
        Inbox::new_classified(test_support::classification_context(
            TrustStore::new(),
            false,
        ))
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn test_comms_event_injector_sends_to_inbox() {
        let (inbox, sender) = classified_inbox();
        let injector = CommsEventInjector::new(sender, new_subscriber_registry());

        injector
            .inject(
                "hello".to_string().into(),
                PlainEventSource::Tcp,
                HandlingMode::Queue,
                None,
            )
            .unwrap();

        let items = inbox.test_classified_entries_snapshot();
        assert_eq!(items.len(), 1);
        match &items[0].item {
            InboxItem::PlainEvent { body, source, .. } => {
                assert_eq!(body, "hello");
                assert_eq!(*source, PlainEventSource::Tcp);
            }
            other => panic!("Expected PlainEvent, got {other:?}"),
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn test_comms_event_injector_reports_full() {
        let (_inbox, sender) = Inbox::new_classified_with_capacity_for_test(
            test_support::classification_context(TrustStore::new(), false),
            1,
        );
        let injector = CommsEventInjector::new(sender, new_subscriber_registry());

        // First should succeed
        injector
            .inject(
                "first".to_string().into(),
                PlainEventSource::Tcp,
                HandlingMode::Queue,
                None,
            )
            .unwrap();

        // Second should fail with Full
        let result = injector.inject(
            "second".to_string().into(),
            PlainEventSource::Tcp,
            HandlingMode::Queue,
            None,
        );
        assert!(
            matches!(result, Err(EventInjectorError::Full)),
            "Expected Full error"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn test_comms_event_injector_as_dyn() {
        use std::sync::Arc;

        let (inbox, sender) = classified_inbox();
        let injector: Arc<dyn EventInjector> =
            Arc::new(CommsEventInjector::new(sender, new_subscriber_registry()));

        injector
            .inject(
                "via dyn".to_string().into(),
                PlainEventSource::Webhook,
                HandlingMode::Queue,
                None,
            )
            .unwrap();

        let items = inbox.test_classified_entries_snapshot();
        assert_eq!(items.len(), 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn test_inject_with_subscription_stores_subscriber_and_sends_item() {
        use meerkat_core::event_injector::SubscribableInjector;

        let registry = new_subscriber_registry();
        let (inbox, sender) = classified_inbox();
        let injector = CommsEventInjector::new(sender, registry.clone());

        let sub = injector
            .inject_with_subscription(
                "tracked".to_string().into(),
                PlainEventSource::Rpc,
                HandlingMode::Queue,
                None,
            )
            .unwrap();

        // Verify item in inbox has interaction_id
        let items = inbox.test_classified_entries_snapshot();
        assert_eq!(items.len(), 1);
        match &items[0].item {
            InboxItem::PlainEvent {
                body,
                interaction_id,
                ..
            } => {
                assert_eq!(body, "tracked");
                assert_eq!(*interaction_id, Some(sub.id.0));
            }
            other => panic!("Expected PlainEvent, got {other:?}"),
        }

        // Subscriber should be in registry
        assert!(registry.lock().contains_key(&sub.id.0));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn test_inject_with_subscription_cleans_up_on_full() {
        use meerkat_core::event_injector::SubscribableInjector;

        let registry = new_subscriber_registry();
        let (_inbox, sender) = Inbox::new_classified_with_capacity_for_test(
            test_support::classification_context(TrustStore::new(), false),
            1,
        );
        let injector = CommsEventInjector::new(sender, registry.clone());

        // Fill the inbox
        injector
            .inject(
                "first".to_string().into(),
                PlainEventSource::Tcp,
                HandlingMode::Queue,
                None,
            )
            .unwrap();

        // This should fail and clean up registry
        let result = injector.inject_with_subscription(
            "second".to_string().into(),
            PlainEventSource::Tcp,
            HandlingMode::Queue,
            None,
        );
        assert!(matches!(result, Err(EventInjectorError::Full)));

        // Registry should be empty (cleaned up)
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn test_inject_with_subscription_cleans_up_on_closed_inbox() {
        use meerkat_core::event_injector::SubscribableInjector;

        let registry = new_subscriber_registry();
        let (inbox, sender) = Inbox::new_transport_only();
        drop(inbox); // close receiver

        let injector = CommsEventInjector::new(sender, registry.clone());
        let result = injector.inject_with_subscription(
            "closed".to_string().into(),
            PlainEventSource::Tcp,
            HandlingMode::Queue,
            None,
        );

        assert!(matches!(result, Err(EventInjectorError::Closed)));
        assert!(registry.lock().is_empty(), "registry should be cleaned up");
    }

    /// The id set of a comms runtime's injector holds the newest ids up to
    /// its capacity: the oldest leaves when a new one comes, and an id
    /// recorded twice takes one place.
    #[test]
    fn the_injected_id_set_keeps_the_newest_ids_up_to_its_capacity() {
        let (first, second, third) = (
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4(),
        );
        let mut ids = InjectedSubscriptionIds::with_capacity(2);
        ids.remember(first);
        ids.remember(second);
        assert!(ids.contains(&first) && ids.contains(&second));

        ids.remember(third);
        assert!(!ids.contains(&first), "the oldest id leaves");
        assert!(ids.contains(&second) && ids.contains(&third));

        ids.remember(third);
        assert!(
            ids.contains(&second),
            "an id recorded twice takes one place and pushes none out"
        );
    }

    /// A refused injection records no id, so it pushes no standing id out of
    /// a full set.
    #[test]
    fn a_refused_injection_records_no_id_and_pushes_none_out() {
        use meerkat_core::event_injector::SubscribableInjector;

        let registry = new_subscriber_registry();
        let (inbox, sender) = Inbox::new_transport_only();
        drop(inbox); // close receiver
        let standing = uuid::Uuid::new_v4();
        let ids: SharedInjectedSubscriptionIds = std::sync::Arc::new(parking_lot::Mutex::new(
            InjectedSubscriptionIds::with_capacity(1),
        ));
        ids.lock().remember(standing);

        let injector = CommsEventInjector::for_runtime(sender, registry.clone(), ids.clone());
        let result = injector.inject_with_subscription(
            "closed".to_string().into(),
            PlainEventSource::Tcp,
            HandlingMode::Queue,
            None,
        );

        assert!(matches!(result, Err(EventInjectorError::Closed)));
        assert!(registry.lock().is_empty(), "registry should be cleaned up");
        assert!(
            ids.lock().contains(&standing),
            "a refused injection pushes no standing id out of a full set"
        );
    }
}
