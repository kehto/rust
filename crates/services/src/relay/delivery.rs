use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};

use kehto_runtime::DeliveryWaker;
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
/// Release transport locks before invoking this callback. It may wake the host
/// event loop. Stop producing events when the callback returns false.
pub type RelayCallback = Box<dyn Fn(RelayDelivery) -> bool + Send + Sync>;

// One bounded receiver per generation. An old callback cannot enqueue into a
// new registration, even when both the window ID and subscription ID repeat.
pub(super) const BUFFER_LIMIT: usize = 1024;

pub(super) struct DeliveryQueue<T> {
    sender: SyncSender<T>,
    receiver: Receiver<T>,
    overflow: Arc<AtomicBool>,
    notified: Arc<AtomicBool>,
    waker: Option<DeliveryWaker>,
}

impl<T: Send + 'static> DeliveryQueue<T> {
    pub fn new(waker: Option<DeliveryWaker>) -> Self {
        let (sender, receiver) = mpsc::sync_channel(BUFFER_LIMIT);
        Self {
            sender,
            receiver,
            overflow: Arc::default(),
            // Synchronous callbacks from subscribe are drained by the caller.
            notified: Arc::new(AtomicBool::new(true)),
            waker,
        }
    }

    pub fn begin_drain(&self) {
        self.notified.store(false, Ordering::Release);
    }

    pub fn pause_wakes(&self) {
        self.notified.store(true, Ordering::Release);
    }

    pub fn callback(
        &self,
        tag: impl Fn(RelayDelivery) -> T + Send + Sync + 'static,
    ) -> RelayCallback {
        let sender = self.sender.clone();
        let overflow = self.overflow.clone();
        let notified = self.notified.clone();
        let waker = self.waker.clone();
        Box::new(move |item| match sender.try_send(tag(item)) {
            Ok(()) => {
                if !notified.swap(true, Ordering::AcqRel)
                    && let Some(wake) = &waker
                {
                    // Notification is best effort. The accepted item remains queued.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
                }
                true
            }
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

// A one-shot responder drops its sender before notifying the host. Dropping
// without a reply must also wake the receiver so it can observe disconnection.
struct WakeOnClose(Option<DeliveryWaker>);

impl Drop for WakeOnClose {
    fn drop(&mut self) {
        if let Some(wake) = &self.0 {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
        }
    }
}

/// A single result from a provider on another thread or executor.
///
/// Complete this after releasing any host locks. Sending wakes the runtime
/// when configured. Dropping the responder signals a failed lookup.
pub struct RelayReply<T> {
    channel: mpsc::Sender<T>,
    completion: WakeOnClose,
}

impl<T> RelayReply<T> {
    pub(super) fn channel(wake: Option<DeliveryWaker>) -> (Self, Receiver<T>) {
        let (channel, receiver) = mpsc::channel();
        (
            Self {
                channel,
                completion: WakeOnClose(wake),
            },
            receiver,
        )
    }

    /// Deliver one response. The original value is returned if the request ended.
    pub fn send(mut self, value: T) -> Result<(), mpsc::SendError<T>> {
        let result = self.channel.send(value);
        if result.is_err() {
            self.completion.0 = None;
        }
        result
    }
}
