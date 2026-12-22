//! Nostr-backed ContextVM transport. The host supplies a relay pool and
//! drives the service event loop. Each session signs with a fresh client key.
//! Inner kind 25910 events travel in encrypted CEP-4 wraps. A plain-text mode
//! would conflict with the transport requirements of NAP-CVM #31 at 28cf1bd.
//!
//! The reference provider requests explicit gating on the first direct
//! message of each session, following [CEP-8](https://docs.contextvm.org/reference/ceps/cep-8/).
//! A server that uses transparent notifications instead can still serve free
//! calls. Neither mode grants authority to spend. The reference provider
//! surfaces verified payment challenges to the CVM service for a terminal
//! error. It never echoes payment controls to the napplet.

mod client;
mod discovery;
mod progress;
mod wire;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, atomic::AtomicUsize};
use std::time::Duration;

use super::{
    CvmDiscoverQuery, CvmRequestHandle, CvmRequestOptions, CvmResult, CvmServer, CvmServerRef,
    CvmSessionId, CvmTransport, CvmTransportError::*, CvmTransportExecution,
    message::canonical_relays, transport::lock,
};
use ::nostr::prelude::{Event, PublicKey};
use client::Client;
use serde_json::{Value, json};

/// Query or subscription for [`CvmRelayPool`]. Addressed subscriptions are
/// restricted to encrypted gifts for a single shell-held public key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CvmNostrFilter {
    /// Accepted event kinds.
    pub kinds: Vec<u16>,
    /// Required `p` tag, absent for discovery.
    pub recipient: Option<PublicKey>,
    /// Limit hint, absent for open subscriptions.
    pub limit: Option<usize>,
}

/// Stop a live subscription. The transport invokes it once on session teardown.
pub trait CvmSubCloser: Send {
    /// Stop accepting events and return the relay hold.
    fn close(&mut self);
}

/// The network adapter for [`create_nostr_cvm_transport`].
///
/// Each operation receives only approved origins. The host owns network
/// execution and must honor cancellation before I/O. Incoming events are
/// verified again by the transport, including the inner signature and recipient.
pub trait CvmRelayPool: Send + Sync + 'static {
    /// Collect public announcements until end-of-stored-events or the deadline.
    fn query(
        &self,
        relays: &[String],
        filter: &CvmNostrFilter,
        execution: &CvmTransportExecution,
    ) -> impl Future<Output = CvmResult<Vec<Event>>> + Send;
    /// Register the recipient callback before the first publication.
    fn subscribe(
        &self,
        relays: &[String],
        filter: &CvmNostrFilter,
        receive: Arc<dyn Fn(Event) + Send + Sync>,
    ) -> CvmResult<Box<dyn CvmSubCloser>>;
    /// Publish once. Return success when one of the selected relays accepts it.
    fn publish(
        &self,
        relays: &[String],
        event: Event,
        execution: &CvmTransportExecution,
    ) -> impl Future<Output = CvmResult<()>> + Send;
}

/// Host-supplied network options for ContextVM.
pub struct NostrCvmTransportOptions<P> {
    /// A relay pool supplied by the host.
    pub pool: P,
    /// Fallback destinations when the caller supplied no hints.
    pub default_relays: Vec<String>,
    /// Use kind 21059 for ephemeral wraps. False selects regular kind 1059.
    pub ephemeral_wrap: bool,
    /// Name advertised during MCP initialization.
    pub client_name: String,
    /// Version advertised during MCP initialization.
    pub client_version: String,
    /// Idle interval before a CEP-41 peer is probed.
    pub stream_idle_timeout: Duration,
    /// Maximum wait for the corresponding pong.
    pub stream_probe_timeout: Duration,
}

impl<P> NostrCvmTransportOptions<P> {
    /// Start with ephemeral wraps, no default relays and web's stream timers.
    pub fn new(pool: P) -> Self {
        Self {
            pool,
            default_relays: Vec::new(),
            ephemeral_wrap: true,
            client_name: "kehto-cvm".into(),
            client_version: "1.0.0".into(),
            stream_idle_timeout: Duration::from_secs(30),
            stream_probe_timeout: Duration::from_secs(10),
        }
    }
}

/// Encrypted MCP transport with independent signing and correlation per session.
pub struct NostrCvmTransport<P> {
    options: NostrCvmTransportOptions<P>,
    clients: Mutex<BTreeMap<CvmSessionId, Arc<Client>>>,
    transfers: Arc<AtomicUsize>,
}

/// Build a ContextVM transport with a host-provided relay pool.
///
/// Pass the result to [`super::CvmServiceOptions::new`]. The service handles
/// admission, approvals and deadlines for both direct and registry operations.
///
/// ```
/// use kehto_runtime::Runtime;
/// use kehto_services::{
///     CvmRelayPool, CvmResult, CvmServiceOptions, NostrCvmTransportOptions,
///     create_cvm_service, create_nostr_cvm_transport,
/// };
///
/// fn install_cvm(runtime: &mut Runtime, pool: impl CvmRelayPool) -> CvmResult<()> {
///     let mut options = NostrCvmTransportOptions::new(pool);
///     options.default_relays.push("wss://relay.example".into());
///     let transport = create_nostr_cvm_transport(options)?;
///     let service = create_cvm_service(CvmServiceOptions::new(transport))?;
///     runtime.register_service("cvm", service);
///     Ok(())
/// }
/// ```
pub fn create_nostr_cvm_transport<P: CvmRelayPool>(
    mut options: NostrCvmTransportOptions<P>,
) -> CvmResult<NostrCvmTransport<P>> {
    options.default_relays = canonical_relays(&options.default_relays)?;
    if options.stream_idle_timeout.is_zero() || options.stream_probe_timeout.is_zero() {
        return Err(InvalidTimeout);
    }
    Ok(NostrCvmTransport {
        options,
        clients: Mutex::default(),
        transfers: Arc::default(),
    })
}

impl<P: CvmRelayPool> NostrCvmTransport<P> {
    fn relays(&self, relays: &[String]) -> Vec<String> {
        if relays.is_empty() {
            self.options.default_relays.clone()
        } else {
            relays.to_vec()
        }
    }

    async fn prepare(
        &self,
        server: &CvmServerRef,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> CvmResult<Arc<Client>> {
        execution.check()?;
        let id = execution.session.ok_or(SessionClosed)?;
        let key = PublicKey::from_hex(&server.pubkey).map_err(|_| InvalidRequest)?;
        let client = lock(&self.clients)
            .entry(id)
            .or_insert_with(|| {
                Arc::new(Client::new(key, execution.clone(), self.transfers.clone()))
            })
            .clone();
        client.subscribe(&self.options.pool, &server.relays)?;
        if options.initialize {
            client
                .initialize(&self.options, options.payment, &server.relays, execution)
                .await?;
        }
        execution.check()?;
        Ok(client)
    }
}

impl<P: CvmRelayPool> CvmTransport for NostrCvmTransport<P> {
    fn plan_discover(&self, query: &CvmDiscoverQuery) -> CvmResult<Vec<String>> {
        Ok(self.relays(&query.relays))
    }
    fn plan_request(&self, server: &CvmServerRef) -> CvmResult<Vec<String>> {
        let relays = self.relays(&server.relays);
        if relays.is_empty() {
            return Err(ServerNotFound);
        }
        Ok(relays)
    }
    async fn discover(
        &self,
        query: &CvmDiscoverQuery,
        execution: &CvmTransportExecution,
    ) -> CvmResult<Vec<CvmServer>> {
        discovery::discover(&self.options.pool, query, execution).await
    }

    async fn request(
        &self,
        server: &CvmServerRef,
        message: &Value,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> CvmResult<Value> {
        let client = self.prepare(server, options, execution).await?;
        client
            .send(&self.options, &server.relays, message, execution)
            .await
    }

    async fn publish(
        &self,
        server: &CvmServerRef,
        message: &Value,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> CvmResult<()> {
        let client = self.prepare(server, options, execution).await?;
        client
            .publish(&self.options, &server.relays, message, execution)
            .await
    }

    async fn cancel(
        &self,
        server: &CvmServerRef,
        handle: CvmRequestHandle,
        message: &Value,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> CvmResult<bool> {
        let client = self.prepare(server, options, execution).await?;
        let Some(id) = client.correlation(handle) else {
            return Ok(false);
        };
        let mut mapped = message.clone();
        mapped["params"]["requestId"] = json!(id);
        client
            .publish(&self.options, &server.relays, &mapped, execution)
            .await?;
        Ok(true)
    }

    fn close(&self, _server: &CvmServerRef, session: CvmSessionId) -> CvmResult<()> {
        let old = lock(&self.clients).remove(&session);
        drop(old);
        Ok(())
    }
    fn dispose(&self) {
        let clients = std::mem::take(&mut *lock(&self.clients));
        drop(clients);
    }
}
