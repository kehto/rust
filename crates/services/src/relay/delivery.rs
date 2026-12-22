use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};

use serde_json::Value;

/// One observation from a relay transport. The host retains the socket and its credentials.
#[derive(Clone, Debug, PartialEq)]
pub enum RelayDelivery {
    /// A signed Nostr event, with optional URLs at which this event was observed.
    Event {
        /// The event payload supplied to the runtime's read mediation.
        event: Value,
        /// Omit to use the planned URLs. An empty set suppresses attribution.
        observed_relay_urls: Option<Vec<String>>,
    },
    /// The relay has finished delivering stored events. Live delivery may continue.
    Eose,
    /// The upstream transport ended this subscription.
    Closed(Option<String>),
}

impl RelayDelivery {
    /// Deliver an event when the transport does not report individual observations.
    pub fn event(event: Value) -> Self {
        Self::Event {
            event,
            observed_relay_urls: None,
        }
    }
}

/// A callback that can move to a transport thread or to the host's executor.
/// Stop producing events when the callback returns false.
pub type RelayCallback = Box<dyn Fn(RelayDelivery) -> bool + Send + Sync>;

// One bounded receiver per generation. An old callback cannot enqueue into a
// new registration, even when both the window ID and subscription ID repeat.
pub(super) const BUFFER_LIMIT: usize = 1024;

pub(super) struct DeliveryQueue<T> {
    sender: SyncSender<T>,
    receiver: Receiver<T>,
    overflow: Arc<AtomicBool>,
}

impl<T: Send + 'static> DeliveryQueue<T> {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel(BUFFER_LIMIT);
        Self {
            sender,
            receiver,
            overflow: Arc::default(),
        }
    }

    pub fn callback(
        &self,
        tag: impl Fn(RelayDelivery) -> T + Send + Sync + 'static,
    ) -> RelayCallback {
        let sender = self.sender.clone();
        let overflow = self.overflow.clone();
        Box::new(move |item| match sender.try_send(tag(item)) {
            Ok(()) => true,
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(_)) => {
                overflow.store(true, Ordering::Release);
                false
            }
        })
    }

    pub fn overflowed(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }

    pub fn pop(&self) -> Option<T> {
        self.receiver.try_recv().ok()
    }
}
