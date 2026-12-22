//! Host-owned channels for media buffers. An applet never receives these ports.

use super::WorkerError;
use std::sync::mpsc::{self, Receiver, SyncSender};

/// A bidirectional media port. Ownership moves with the receiving worker.
pub struct MediaPort {
    /// Send a buffer to the peer. Use `try_send` for real-time producers.
    pub sender: SyncSender<Vec<u8>>,
    /// Receive buffers sent by the peer.
    pub receiver: Receiver<Vec<u8>>,
}

/// Make a pair of connected, bounded ports for a host-defined stream format.
///
/// ```
/// use kehto_shell::media_channel;
/// let (player, decoder) = media_channel(2);
/// decoder.sender.try_send(vec![0, 0, 0, 0]).unwrap();
/// assert_eq!(player.receiver.try_recv().unwrap().len(), 4);
/// ```
pub fn media_channel(capacity: usize) -> (MediaPort, MediaPort) {
    let (a, rx_a) = mpsc::sync_channel(capacity);
    let (b, rx_b) = mpsc::sync_channel(capacity);
    (
        MediaPort {
            sender: a,
            receiver: rx_b,
        },
        MediaPort {
            sender: b,
            receiver: rx_a,
        },
    )
}

/// A named media port transferred into the runtime or a service.
pub struct NamedMediaPort {
    /// Name supplied by the host, for example `pcm`.
    pub name: String,
    /// The receiving side of the channel.
    pub port: MediaPort,
}

pub(super) type MediaSender = SyncSender<NamedMediaPort>;

pub(super) fn attach(
    sender: &MediaSender,
    name: String,
    port: MediaPort,
) -> Result<(), WorkerError> {
    sender
        .try_send(NamedMediaPort { name, port })
        .map_err(WorkerError::from)
}
