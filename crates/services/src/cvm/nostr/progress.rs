use super::CvmTransportExecution;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAX_TRANSFERS: usize = 8;
const MAX_BYTES: usize = 100 * 1024 * 1024;
const MAX_CHUNKS: u64 = 10_000;
const MAX_GAPS: usize = 256;
const MAX_BUFFER: usize = 8 * 1024 * 1024;
const MAX_SAFE: u64 = 9_007_199_254_740_991;

struct Transfer<'a> {
    active: &'a AtomicUsize,
    start: u64,
    count: u64,
    size: usize,
    digest: String,
    chunks: BTreeMap<u64, String>,
    bytes: usize,
    accepted: bool,
}

impl Drop for Transfer<'_> {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<'a> Transfer<'a> {
    fn start(start: u64, frame: &Value, active: &'a AtomicUsize) -> Option<Self> {
        let digest = frame["digest"].as_str()?;
        let count = frame["totalChunks"].as_u64()?;
        let size = usize::try_from(frame["totalBytes"].as_u64()?).ok()?;
        if frame["completionMode"] != "render"
            || !(1..=MAX_BYTES).contains(&size)
            || !(1..=MAX_CHUNKS).contains(&count)
            || start > MAX_SAFE - count - 1
        {
            return None;
        }
        active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_TRANSFERS).then_some(n + 1)
            })
            .ok()?;
        Some(Self {
            active,
            start,
            count,
            size,
            digest: digest.strip_prefix("sha256:").unwrap_or(digest).into(),
            chunks: BTreeMap::new(),
            bytes: 0,
            accepted: false,
        })
    }

    fn finish(self, end: u64) -> Option<Value> {
        if self.bytes != self.size || self.chunks.len() as u64 != self.count {
            return None;
        }
        let first = end.checked_sub(self.count)?;
        if first != self.start + 1 && !(self.accepted && first == self.start + 2) {
            return None;
        }
        let mut text = String::with_capacity(self.size);
        for index in first..end {
            text.push_str(self.chunks.get(&index)?);
        }
        if hex::encode(Sha256::digest(text.as_bytes())) != self.digest {
            return None;
        }
        serde_json::from_str(&text).ok()
    }
}

struct Stream {
    token: Value,
    last: u64,
    sent: u64,
    next: u64,
    waiting: BTreeMap<u64, Value>,
    buffered: usize,
    activity: Instant,
    probe: Option<(String, Instant)>,
}

impl Stream {
    fn control(&mut self, mut frame: Value) -> Value {
        self.sent += 1;
        frame["type"] = json!("open-stream");
        json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":self.token,"progress":self.sent,"cvm":frame}})
    }

    fn chunk(
        &mut self,
        message: &Value,
        progress: u64,
        execution: &CvmTransportExecution,
    ) -> Result<(), &'static str> {
        let frame = &message["params"]["cvm"];
        let index = frame["chunkIndex"]
            .as_u64()
            .filter(|n| *n <= MAX_SAFE)
            .ok_or("malformed chunk")?;
        let bytes = frame["data"].as_str().ok_or("malformed chunk")?.len();
        if index < self.next {
            return Ok(());
        }
        if let Some(old) = self.waiting.get(&index) {
            return if old == message {
                Ok(())
            } else {
                Err("conflicting duplicate chunk")
            };
        }
        if progress <= self.last {
            return Err("non-monotonic progress");
        }
        if index > self.next
            && (self.waiting.len() >= MAX_GAPS || self.buffered + bytes > MAX_BUFFER)
        {
            return Err("gap buffer exhausted");
        }
        self.waiting.insert(index, message.clone());
        self.buffered += bytes;
        let mut last = self.last;
        let mut end = self.next;
        while let Some(next) = self.waiting.get(&end) {
            let next_progress = next["params"]["progress"].as_u64().unwrap_or_default();
            if next_progress <= last {
                return Err("non-monotonic chunk order");
            }
            last = next_progress;
            end += 1;
        }
        while self.next < end {
            let item = self
                .waiting
                .remove(&self.next)
                .expect("validated contiguous chunk");
            self.buffered -= item["params"]["cvm"]["data"]
                .as_str()
                .unwrap_or_default()
                .len();
            if !execution.emit(item) {
                return Err("receiver busy");
            }
            self.next += 1;
        }
        self.last = last;
        self.activity = execution.now();
        Ok(())
    }
}

pub(super) struct Progress<'a> {
    active: &'a AtomicUsize,
    transfer: Option<Transfer<'a>>,
    stream: Option<Stream>,
    ended: bool,
    outbound: Option<Value>,
}

impl<'a> Progress<'a> {
    pub fn new(active: &'a AtomicUsize) -> Self {
        Self {
            active,
            transfer: None,
            stream: None,
            ended: false,
            outbound: None,
        }
    }

    pub fn receive(&mut self, message: Value, execution: &CvmTransportExecution) -> Option<Value> {
        if message["method"] != "notifications/progress" {
            return Some(message);
        }
        let params = &message["params"];
        let frame = &params["cvm"];
        match frame["type"].as_str() {
            Some("oversized-transfer") => self.oversized(params["progress"].as_u64()?, frame),
            Some("open-stream") => {
                if let Err(reason) = self.open(&message, params["progress"].as_u64()?, execution) {
                    self.abort(reason);
                }
                None
            }
            _ => {
                execution.emit(message);
                None
            }
        }
    }

    fn oversized(&mut self, index: u64, frame: &Value) -> Option<Value> {
        let kind = frame["frameType"].as_str()?;
        if kind == "start" {
            self.transfer = None;
            self.transfer = Transfer::start(index, frame, self.active);
            return None;
        }
        let transfer = self.transfer.as_mut()?;
        match kind {
            "accept" => {
                if index == transfer.start + 1 {
                    transfer.accepted = true;
                } else {
                    self.transfer = None;
                }
            }
            "chunk" if index > transfer.start && !transfer.chunks.contains_key(&index) => {
                let data = frame["data"].as_str()?;
                transfer.bytes += data.len();
                if transfer.chunks.len() as u64 >= transfer.count || transfer.bytes > transfer.size
                {
                    self.transfer = None;
                } else {
                    transfer.chunks.insert(index, data.into());
                }
            }
            "end" => return self.transfer.take()?.finish(index),
            "abort" => self.transfer = None,
            _ => {}
        }
        None
    }

    fn abort(&mut self, reason: &str) {
        if let Some(mut stream) = self.stream.take() {
            self.outbound = Some(stream.control(json!({"frameType":"abort","reason":reason})));
            self.ended = true;
        }
    }

    fn open(
        &mut self,
        message: &Value,
        progress: u64,
        execution: &CvmTransportExecution,
    ) -> Result<(), &'static str> {
        if self.ended || progress > MAX_SAFE {
            return Ok(());
        }
        let frame = &message["params"]["cvm"];
        let kind = frame["frameType"].as_str().unwrap_or_default();
        let Some(stream) = &mut self.stream else {
            if kind == "start" {
                self.stream = Some(Stream {
                    token: message["params"]["progressToken"].clone(),
                    last: progress,
                    sent: 0,
                    next: 0,
                    waiting: BTreeMap::new(),
                    buffered: 0,
                    activity: execution.now(),
                    probe: None,
                });
                execution.emit(message.clone());
            }
            return Ok(());
        };
        match kind {
            "start" => return Err("duplicate start"),
            "chunk" => return stream.chunk(message, progress, execution),
            "ping" if frame["nonce"].as_str().is_none_or(|s| s.len() > 64) => return Ok(()),
            "pong"
                if stream
                    .probe
                    .as_ref()
                    .is_none_or(|(id, _)| frame["nonce"] != *id) =>
            {
                return Ok(());
            }
            "accept" | "close" | "abort" | "ping" | "pong" => {}
            _ => return Ok(()),
        }
        if progress <= stream.last {
            return Err("non-monotonic progress");
        }
        stream.last = progress;
        stream.activity = execution.now();
        match kind {
            "ping" => {
                self.outbound =
                    Some(stream.control(json!({"frameType":"pong","nonce":frame["nonce"]})))
            }
            "pong" => stream.probe = None,
            "accept" => {
                execution.emit(message.clone());
            }
            _ => {
                if kind == "close"
                    && (!stream.waiting.is_empty()
                        || frame.get("lastChunkIndex").is_some_and(|v| {
                            v.as_u64()
                                .is_none_or(|n| n >= MAX_SAFE || stream.next != n + 1)
                        }))
                {
                    return Err("close with unresolved chunk gaps");
                }
                execution.emit(message.clone());
                self.stream = None;
                self.ended = true;
            }
        }
        Ok(())
    }

    pub fn control(&mut self, now: Instant, idle: Duration, timeout: Duration) -> Option<Value> {
        if let Some(stream) = &mut self.stream {
            if let Some((_, sent)) = &stream.probe {
                if now.duration_since(*sent) >= timeout {
                    self.abort("probe timeout");
                }
            } else if now.duration_since(stream.activity) >= idle {
                let nonce = Uuid::new_v4().to_string();
                self.outbound = Some(stream.control(json!({"frameType":"ping","nonce":nonce})));
                stream.probe = Some((nonce, now));
            }
        }
        self.outbound.take()
    }
}
