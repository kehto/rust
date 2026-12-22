//! An in-memory test transport. Its origin list is an input from the host.
//! No connection leaves the process and this helper grants no runtime access.

use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};
use url::{Position, Url};

/// Why an in-memory echo socket could not be opened.
#[derive(Debug, PartialEq, Eq)]
pub enum LoopbackOpenError {
    /// The input was not an absolute URL.
    InvalidUrl,
    /// The host did not list the normalized origin.
    BlockedByCsp(String),
}

impl fmt::Display for LoopbackOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUrl => "invalid-url",
            Self::BlockedByCsp(_) => "blocked-by-csp",
        })
    }
}

impl std::error::Error for LoopbackOpenError {}

/// Result of an attempted echo connection.
pub type LoopbackOpenResult = Result<LoopbackSocket, LoopbackOpenError>;

#[derive(Debug, Default)]
struct Frames {
    closed: bool,
    sent: Vec<String>,
    queue: VecDeque<String>,
}

/// A local echo queue. Clones access the same frames and close flag.
#[derive(Clone, Debug)]
pub struct LoopbackSocket {
    url: String,
    frames: Arc<Mutex<Frames>>,
}

impl LoopbackSocket {
    fn frames(&self) -> MutexGuard<'_, Frames> {
        self.frames.lock().expect("loopback frames")
    }

    /// The URL supplied when opening this socket.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Whether a frame can still be sent.
    pub fn is_open(&self) -> bool {
        !self.frames().closed
    }

    /// Return all accepted frames in send order, including ones already received.
    pub fn sent(&self) -> Vec<String> {
        self.frames().sent.clone()
    }

    /// Echo a text frame. Returns false after closing.
    pub fn send(&self, data: &str) -> bool {
        let mut frames = self.frames();
        if frames.closed {
            return false;
        }
        frames.sent.push(data.into());
        frames.queue.push_back(data.into());
        true
    }

    /// Take the oldest unread echo.
    pub fn receive(&self) -> Option<String> {
        self.frames().queue.pop_front()
    }

    /// Close all handles and discard unread echoes. Repeated calls are harmless.
    pub fn close(&self) {
        let mut frames = self.frames();
        frames.closed = true;
        frames.queue.clear();
    }
}

/// A collection of local echo sockets with exact origin matching.
pub struct MockLoopbackNetwork {
    origins: Vec<String>,
    sockets: Vec<LoopbackSocket>,
}

/// Create an offline echo network with an explicit list of canonical URL origins.
/// The helper implements no message routes and never changes the host's network policy.
///
/// ```
/// use kehto_mocks::create_mock_loopback_network;
/// let mut net = create_mock_loopback_network(["wss://events.example.org"]);
/// let socket = net.open("wss://events.example.org/feed").unwrap();
/// assert!(socket.send("ping"));
/// assert_eq!(socket.receive().as_deref(), Some("ping"));
/// ```
pub fn create_mock_loopback_network(
    origins: impl IntoIterator<Item = impl Into<String>>,
) -> MockLoopbackNetwork {
    MockLoopbackNetwork {
        origins: origins.into_iter().map(Into::into).collect(),
        sockets: vec![],
    }
}

impl MockLoopbackNetwork {
    /// Origins supplied by the host, in their original order.
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// All successful connections, including closed ones.
    pub fn sockets(&self) -> &[LoopbackSocket] {
        &self.sockets
    }

    /// Open a new local echo queue. Use the same normalized scheme, host and
    /// optional nondefault port as the web test double, without dereferencing any URL.
    pub fn open(&mut self, url: &str) -> LoopbackOpenResult {
        let parsed = Url::parse(url).map_err(|_| LoopbackOpenError::InvalidUrl)?;
        let host = &parsed[Position::BeforeHost..Position::AfterPort];
        let origin = format!("{}://{host}", parsed.scheme());
        if !self.origins.contains(&origin) {
            return Err(LoopbackOpenError::BlockedByCsp(origin));
        }
        let socket = LoopbackSocket {
            url: url.into(),
            frames: Arc::default(),
        };
        self.sockets.push(socket.clone());
        Ok(socket)
    }
}
