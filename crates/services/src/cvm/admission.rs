use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use kehto_runtime::ServiceEndpoint;
use serde_json::{Value, json};

use super::message::{id_key, valid_id};
use super::transport::{Lifetime, Sessions, lock};
use super::{
    CvmConcurrencyOptions, CvmPayment, CvmRequestHandle, CvmResult, CvmTransport,
    CvmTransportError::*,
};

pub(super) struct Reply {
    pub kind: String,
    pub id: Value,
}

impl Reply {
    pub fn from_message(message: &Value) -> Option<Self> {
        let kind = message.get("type")?.as_str()?;
        if !matches!(kind, "cvm.discover" | "cvm.request" | "cvm.close")
            && !super::registry::recognized(kind)
        {
            return None;
        }
        Some(Self {
            kind: kind.into(),
            id: message.get("id").cloned().unwrap_or_else(|| json!("")),
        })
    }

    pub fn send(&self, result: CvmResult<Value>, send: &mut dyn FnMut(Value)) {
        let mut reply = match result {
            Ok(data) => data,
            Err(error) => json!({"error":error.to_string()}),
        };
        reply["type"] = json!(format!("{}.result", self.kind));
        reply["id"] = self.id.clone();
        send(reply);
    }
}

pub(super) type Task = Pin<Box<dyn Future<Output = CvmResult<Value>> + Send>>;

pub(super) struct Job {
    pub reply: Reply,
    pub work: Task,
    pub handle: CvmRequestHandle,
    pub lifetime: Lifetime,
    pub payment: CvmPayment,
    pub cancellation: bool,
    pub target: Option<CvmRequestHandle>,
}

impl Job {
    fn poll(&mut self) -> Poll<CvmResult<Value>> {
        let mut cx = Context::from_waker(&self.lifetime.waker);
        self.lifetime.remaining()?;
        let result = self.work.as_mut().poll(&mut cx);
        self.lifetime.remaining()?;
        if self.lifetime.payment_requested.load(Ordering::Acquire) {
            return Poll::Ready(Err(self.payment.unsupported()));
        }
        result
    }

    fn concerns(&self, pubkey: &str) -> bool {
        lock(&self.lifetime.servers).contains(pubkey)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.lifetime.cancelled.store(true, Ordering::Release);
    }
}

/// State is owned by a specific registration, even when two windows share
/// the same Nostr server and use identical client and server request IDs.
#[derive(Default)]
pub(super) struct Owner {
    pub endpoint: Option<ServiceEndpoint>,
    pub sessions: Sessions,
    pub claims: BTreeMap<(String, String), CvmRequestHandle>,
    running: Vec<Job>,
    waiting: VecDeque<Job>,
}

pub(super) enum Cancellation {
    Local,
    Publish(Option<CvmRequestHandle>),
}

impl Owner {
    pub fn current(&self) -> bool {
        self.endpoint
            .as_ref()
            .is_none_or(ServiceEndpoint::is_current)
    }
    pub fn active(&self) -> usize {
        self.running.iter().filter(|j| !j.cancellation).count()
    }
    pub fn queued(&self) -> usize {
        self.waiting.len()
    }

    pub fn cancellation(
        &mut self,
        pubkey: &str,
        id: &Value,
        send: &mut dyn FnMut(Value),
    ) -> CvmResult<Cancellation> {
        if !valid_id(id) {
            return Err(InvalidMessage);
        }
        let handle = *self
            .claims
            .get(&(pubkey.into(), id_key(id)))
            .ok_or(InvalidMessage)?;
        if let Some(position) = self.waiting.iter().position(|j| j.handle == handle) {
            // The draft has no caller-cancelled error. As in kehto/web #510,
            // the endpoint that ends its own work gets "session closed".
            let job = self
                .waiting
                .remove(position)
                .expect("position from waiting queue");
            job.reply.send(Err(SessionClosed), send);
            return Ok(Cancellation::Local);
        }
        let pending = self.running.iter().any(|j| j.handle == handle)
            && !self.running.iter().any(|j| j.target == Some(handle));
        Ok(Cancellation::Publish(pending.then_some(handle)))
    }

    pub fn admit(&mut self, job: Job, limits: CvmConcurrencyOptions, send: &mut dyn FnMut(Value)) {
        if job.cancellation || self.active() < limits.max_in_flight {
            self.running.push(job);
        } else if self.waiting.len() < limits.max_queued {
            self.waiting.push_back(job);
        } else {
            // The draft defines no separate load-shedding code. Match web's
            // bounded admission policy rather than dropping the envelope.
            job.reply.send(Err(PolicyDenied), send);
        }
    }

    pub fn advance(
        &mut self,
        limits: CvmConcurrencyOptions,
        now: Instant,
        timeout: Duration,
        send: &mut dyn FnMut(Value),
    ) {
        // A transport can process several progress frames and a terminal reply
        // in one poll. Deliver frames before completing their parent request.
        let mut completed = Vec::new();
        self.pump(limits, &mut |reply| completed.push(reply));
        self.drain_events(now, timeout, send);
        for reply in completed {
            send(reply);
        }
    }

    fn pump(&mut self, limits: CvmConcurrencyOptions, send: &mut dyn FnMut(Value)) {
        self.waiting.retain(|job| {
            if job.lifetime.remaining().is_err() {
                job.reply.send(Err(RelayTimeout), send);
                return false;
            }
            true
        });
        let mut index = 0;
        loop {
            while self.active() < limits.max_in_flight {
                let Some(next) = self.waiting.pop_front() else {
                    break;
                };
                self.running.push(next);
            }
            let Some(job) = self.running.get_mut(index) else {
                break;
            };
            match job.poll() {
                Poll::Pending => index += 1,
                Poll::Ready(result) => {
                    let finished = self.running.remove(index);
                    if let Some(target) = finished.target
                        && result.is_ok()
                        && let Some(i) = self.running.iter().position(|j| j.handle == target)
                    {
                        self.running.remove(i).reply.send(Err(SessionClosed), send);
                        if i < index {
                            index -= 1;
                        }
                    }
                    finished.reply.send(result, send);
                }
            }
        }
    }

    pub fn take_response(&self, pubkey: &str, id: &Value, now: Instant) -> bool {
        lock(&self.sessions)
            .get_mut(pubkey)
            .and_then(|session| session.requests.remove(&id_key(id)))
            .is_some_and(|deadline| deadline > now)
    }

    fn drain_events(&self, now: Instant, timeout: Duration, send: &mut dyn FnMut(Value)) {
        let mut events = Vec::new();
        {
            let mut sessions = lock(&self.sessions);
            for session in sessions.values_mut() {
                session.requests.retain(|_, deadline| *deadline > now);
                for event in session.events.try_iter().take(256) {
                    if event.signal.aborted() {
                        continue;
                    }
                    let message = event.message;
                    if let Some(id) = message.get("id") {
                        let key = id_key(id);
                        if session.requests.contains_key(&key) {
                            continue;
                        }
                        session.requests.insert(key, now + timeout);
                    }
                    events.push(
                        json!({"type":"cvm.event","server":session.server,"message":message}),
                    );
                }
            }
        }
        for event in events {
            send(event);
        }
    }

    pub fn close<T: CvmTransport>(
        &mut self,
        transport: &T,
        pubkey: &str,
        send: &mut dyn FnMut(Value),
    ) -> CvmResult<()> {
        let mut retire = |job: &Job| {
            if !job.concerns(pubkey) {
                return true;
            }
            job.reply.send(Err(SessionClosed), send);
            false
        };
        self.running.retain(&mut retire);
        self.waiting.retain(retire);
        self.claims.retain(|(server, _), _| server != pubkey);
        let session = lock(&self.sessions).remove(pubkey);
        if let Some(session) = session {
            transport.close(&session.server, session.id)?;
        }
        Ok(())
    }

    pub fn retire<T: CvmTransport>(mut self, transport: &T) {
        self.running.clear();
        self.waiting.clear();
        let sessions = std::mem::take(&mut *lock(&self.sessions));
        for session in sessions.into_values() {
            let _ = transport.close(&session.server, session.id);
        }
    }
}
