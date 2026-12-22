//! One-shot cancellation notifications for host workers.
//!
//! A worker may resume while its caller still owns a policy or service lock.
//! Wake it over a channel. Never call user code on the cancelling thread.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvError, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

type Subscribers = BTreeMap<u64, Arc<Notification>>;

/// A single sender shared by the request, permission generation and endpoint.
/// Taking it closes the channel after the first notification, even when
/// several sources cancel concurrently.
#[derive(Debug)]
struct Notification(Mutex<Option<Sender<()>>>);

impl Notification {
    fn wake(&self) {
        let sender = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            let _ = sender.send(());
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct CancellationSource {
    cancelled: AtomicBool,
    subscribers: Mutex<Subscribers>,
}

impl CancellationSource {
    fn subscribers(&self) -> MutexGuard<'_, Subscribers> {
        self.subscribers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn has_listeners(&self) -> bool {
        !self.subscribers().is_empty()
    }

    pub(crate) fn cancel(&self) {
        if !self.cancelled.swap(true, Ordering::AcqRel) {
            // Release the source lock before sending. No cancellation or
            // unsubscription path holds two source locks simultaneously.
            let pending = std::mem::take(&mut *self.subscribers());
            for notification in pending.into_values() {
                notification.wake();
            }
        }
    }
}

/// A one-shot cancellation notification from [`super::ApprovalSignal::listen`].
///
/// Send this handle to a worker to wait without polling. Dropping the handle
/// unsubscribes it from all cancellation sources. The channel disconnects after
/// delivering the notification or when all cancellation sources disappear.
/// A timeout leaves the subscription active.
#[derive(Debug)]
#[must_use = "dropping the listener removes the subscription"]
pub struct ApprovalListener {
    id: u64,
    sources: Vec<Weak<CancellationSource>>,
    receiver: Receiver<()>,
}

impl ApprovalListener {
    pub(super) fn new<'a>(sources: impl IntoIterator<Item = &'a Arc<CancellationSource>>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let notification = Arc::new(Notification(Mutex::new(Some(sender))));
        let mut listener = Self {
            id: super::next_id(),
            sources: Vec::with_capacity(3),
            receiver,
        };
        for source in sources {
            // Check under the same lock the cancelling thread drains. Either
            // the cancellation is visible now, or that drain will find us.
            let mut subscribers = source.subscribers();
            if source.cancelled() {
                drop(subscribers);
                notification.wake();
                break;
            }
            subscribers.insert(listener.id, notification.clone());
            listener.sources.push(Arc::downgrade(source));
        }
        listener
    }

    fn release(&self) {
        for source in self.sources.iter().filter_map(Weak::upgrade) {
            source.subscribers().remove(&self.id);
        }
    }

    /// Block the calling thread until cancellation or disconnection.
    /// Never wait while holding a lock needed by the cancelling operation.
    pub fn wait(self) -> Result<(), RecvError> {
        self.receiver.recv()
    }

    /// Check without blocking. [`TryRecvError::Empty`] means no cancellation yet.
    pub fn try_wait(&self) -> Result<(), TryRecvError> {
        self.receiver.try_recv().inspect(|()| self.release())
    }

    /// Wait at most `timeout` on the calling thread. A timeout consumes nothing.
    pub fn wait_timeout(&self, timeout: Duration) -> Result<(), RecvTimeoutError> {
        self.receiver
            .recv_timeout(timeout)
            .inspect(|()| self.release())
    }
}

impl Drop for ApprovalListener {
    fn drop(&mut self) {
        self.release();
    }
}
