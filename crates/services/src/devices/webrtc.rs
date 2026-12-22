//! Planning, approval and dispatch for NAP-WEBRTC at napplet/naps#59.

use super::decode_webrtc_bytes;
use super::ports::{DeviceWindowCleanup, parse};
use super::session::{DeviceError, DeviceResult, Events, authorize, reply};
use super::webrtc_peer::*;
use crate::{approval::resource, permissions_enabled};
use kehto_firewall::{
    PermissionCategory, PermissionRequirement, PermissionScope, normalize_permission_scope,
};
use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

/// Private destinations selected by the host before creating a peer or
/// publishing signaling data.
#[derive(Clone, Debug)]
pub struct WebrtcOpenPlan {
    /// WebSocket relay URLs, including any relevant path.
    pub signaling_relay_urls: Vec<String>,
    /// Explicit STUN and TURN endpoints. Credentials remain private.
    pub ice_endpoints: Vec<String>,
    /// Private peer or room resource key.
    pub resource: String,
}

fn network(scope: PermissionScope) -> PermissionRequirement {
    PermissionRequirement {
        category: PermissionCategory::Network,
        domain: "webrtc".into(),
        operation: "webrtc.open".into(),
        scope,
    }
}

impl WebrtcOpenPlan {
    fn normalize(&mut self) -> DeviceResult<Vec<PermissionRequirement>> {
        if self.resource.is_empty() {
            return Err(DeviceError::SIGNALING_UNAVAILABLE);
        }
        let mut requirements = vec![
            PermissionRequirement::interface("webrtc"),
            resource("webrtc", "webrtc.open", &self.resource),
        ];
        let mut origins = BTreeSet::new();
        let mut seen = BTreeSet::new();
        self.signaling_relay_urls.retain_mut(|url| {
            *url = url.trim().to_owned();
            seen.insert(url.clone())
        });
        for relay in &self.signaling_relay_urls {
            let url = Url::parse(relay).map_err(|_| DeviceError::SIGNALING_UNAVAILABLE)?;
            if !matches!(url.scheme(), "ws" | "wss")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err(DeviceError::SIGNALING_UNAVAILABLE);
            }
            let origin = url.origin().ascii_serialization();
            if origins.insert(origin.clone()) {
                requirements.push(network(PermissionScope::origin(origin)));
            }
        }
        seen.clear();
        self.ice_endpoints.retain(|url| seen.insert(url.clone()));
        for endpoint in &self.ice_endpoints {
            let scope = PermissionScope::ice(endpoint);
            normalize_permission_scope(&scope).map_err(|_| DeviceError("Invalid ICE endpoint"))?;
            requirements.push(network(scope));
        }
        Ok(requirements)
    }
}

/// Pure destination selection. The callback receives the authenticated window ID.
pub type WebrtcPlanOpen =
    Box<dyn FnMut(&WebrtcOpenRequest, &str) -> DeviceResult<WebrtcOpenPlan> + Send>;
/// Create the native session using only destinations in the approved plan.
pub type WebrtcOpen = Box<
    dyn FnMut(
            &WebrtcOpenRequest,
            &WebrtcServiceContext,
            &WebrtcOpenPlan,
        ) -> DeviceResult<WebrtcSession>
        + Send,
>;
/// Send a single application payload through an established data channel.
pub type WebrtcSend<T> = Box<dyn FnMut(&str, &T, &WebrtcServiceContext) -> DeviceResult<()> + Send>;
/// Disconnect the native transport and its signaling subscriptions.
pub type WebrtcClose =
    Box<dyn FnMut(&str, Option<&str>, &WebrtcServiceContext) -> DeviceResult<()> + Send>;

/// Host-owned WebRTC and Nostr signaling callbacks. No audio, camera or
/// screen-capture authority is implied by any of these operations.
#[derive(Default)]
pub struct WebrtcServiceOptions {
    /// Select resources without network I/O.
    pub plan_open: Option<WebrtcPlanOpen>,
    /// Run after all selected destinations are approved.
    pub open: Option<WebrtcOpen>,
    /// Serialize and transmit an opaque JSON value.
    pub send: Option<WebrtcSend<Value>>,
    /// Transmit these decoded bytes as a single binary payload.
    pub send_bytes: Option<WebrtcSend<[u8]>>,
    /// Stop a single peer or room session.
    pub close: Option<WebrtcClose>,
    /// Stop all peer and signaling work owned by the window.
    pub revoke_window: Option<DeviceWindowCleanup>,
    /// Additional cleanup at window retirement.
    pub destroy_window: Option<DeviceWindowCleanup>,
}

struct Entry {
    context: WebrtcServiceContext,
    limit: Option<usize>,
}

impl Entry {
    fn check(&self, size: usize) -> DeviceResult<()> {
        if self.limit.is_some_and(|limit| size > limit) {
            return Err(DeviceError::PAYLOAD_TOO_LARGE);
        }
        Ok(())
    }
}

/// Runtime handler for host-mediated peer sessions.
pub struct WebrtcService {
    options: WebrtcServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    sessions: BTreeMap<String, BTreeMap<String, Entry>>,
}

/// Build the WebRTC service. The host supplies a pure planner and the actual
/// transport. No peer opens without an attached approval policy.
///
/// ```
/// use kehto_services::{WebrtcServiceOptions,create_webrtc_service};
/// use kehto_runtime::ServiceHandler;
/// let handler = create_webrtc_service(WebrtcServiceOptions::default());
/// assert_eq!(handler.descriptor().name, "webrtc");
/// ```
pub fn create_webrtc_service(options: WebrtcServiceOptions) -> WebrtcService {
    WebrtcService {
        options,
        runtime: None,
        sessions: BTreeMap::new(),
    }
}

const NO_APPROVAL: DeviceError = DeviceError("webrtc approval unavailable");
const INVALID: DeviceError = DeviceError("invalid request");

impl WebrtcService {
    fn open(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) -> DeviceResult<()> {
        let open = self
            .options
            .open
            .as_mut()
            .filter(|_| self.options.close.is_some() || self.options.revoke_window.is_some())
            .ok_or(DeviceError("webrtc.open unavailable"))?;
        let req: WebrtcOpenRequest = parse(&msg["request"]).map_err(|_| NO_APPROVAL)?;
        if !req.scope.valid() || !permissions_enabled(self.runtime.as_ref()) {
            return Err(NO_APPROVAL);
        }
        let runtime = self.runtime.as_ref().ok_or(NO_APPROVAL)?;
        let endpoint = runtime.endpoint(window).ok_or(DeviceError::POLICY_DENIED)?;
        let planner = self.options.plan_open.as_mut().ok_or(NO_APPROVAL)?;
        let mut plan = planner(&req, window)?;
        let requirements = plan.normalize()?;
        let signal = authorize(runtime, window, "webrtc.open", &requirements)?;
        let events = Events::new("webrtc.event", endpoint, signal.clone());
        let ctx = WebrtcServiceContext::new(window, signal, events, req.scope.clone());
        let session = open(&req, &ctx, &plan).inspect_err(|_| ctx.events.close())?;
        let id = &session.id;
        let entries = self.sessions.entry(window.into()).or_default();
        entries.retain(|previous, entry| {
            let ended = entry.context.events.ended();
            if ended && previous == id {
                entry.context.events.close();
            }
            !ended
        });
        if id.is_empty() || entries.contains_key(id) || ctx.signal.aborted() {
            ctx.events.close();
            if let Some(close) = &mut self.options.close {
                let _ = close(id, Some("policy denied"), &ctx);
            }
            return Err(DeviceError::POLICY_DENIED);
        }
        let mut public = json!(session);
        public["scope"] = json!(req.scope);
        ctx.events
            .publish(id, reply(msg, Ok(json!({"session":public}))), send);
        if !ctx.events.ended() && session.state != WebrtcState::Closed {
            ctx.establish(&session);
            entries.insert(
                session.id,
                Entry {
                    context: ctx,
                    limit: session.max_payload_bytes,
                },
            );
        } else {
            ctx.events.close();
        }
        Ok(())
    }

    fn action(&mut self, window: &str, msg: &Value, kind: &str) -> DeviceResult<Value> {
        if kind == "webrtc.sendBytes" && self.options.send_bytes.is_none() {
            return Err(DeviceError::UNSUPPORTED);
        }
        let id = msg["sessionId"]
            .as_str()
            .ok_or(DeviceError::SESSION_NOT_FOUND)?;
        let entries = self
            .sessions
            .get_mut(window)
            .ok_or(DeviceError::SESSION_NOT_FOUND)?;
        let entry = entries
            .get(id)
            .filter(|entry| entry.context.events.live())
            .ok_or(DeviceError::SESSION_NOT_FOUND)?;
        let ctx = &entry.context;
        match kind {
            "webrtc.send" => {
                let send = self
                    .options
                    .send
                    .as_mut()
                    .ok_or(DeviceError("webrtc.send unavailable"))?;
                let data = msg.get("payload").ok_or(INVALID)?;
                if entry.limit.is_some() {
                    let bytes = serde_json_canonicalizer::to_vec(data).map_err(|_| INVALID)?;
                    entry.check(bytes.len())?;
                }
                send(id, data, ctx)?;
            }
            "webrtc.sendBytes" => {
                let data = msg["bytes"]
                    .as_str()
                    .and_then(decode_webrtc_bytes)
                    .ok_or(INVALID)?;
                entry.check(data.len())?;
                self.options
                    .send_bytes
                    .as_mut()
                    .ok_or(DeviceError::UNSUPPORTED)?(id, &data, ctx)?;
            }
            _ => {
                if msg.get("reason").is_some_and(|r| !r.is_string()) {
                    return Err(INVALID);
                }
                let close = self
                    .options
                    .close
                    .as_mut()
                    .ok_or(DeviceError("webrtc.close unavailable"))?;
                // While close is in flight, discard transport echoes. A failed
                // close restores delivery unless the transport itself ended.
                ctx.events.closing(true);
                if let Err(error) = close(id, msg["reason"].as_str(), ctx) {
                    ctx.events.closing(false);
                    return Err(error);
                }
                ctx.events.close();
                entries.remove(id);
            }
        }
        Ok(json!({}))
    }

    fn retire(&mut self, window: &str, revoked: bool) {
        for (id, entry) in self.sessions.remove(window).unwrap_or_default() {
            let ended = entry.context.events.ended();
            if revoked {
                entry.context.events.revoke(&id);
            }
            entry.context.events.close();
            if !ended
                && self.options.revoke_window.is_none()
                && let Some(close) = &mut self.options.close
            {
                let _ = close(
                    &id,
                    Some(if revoked {
                        "policy denied"
                    } else {
                        "window destroyed"
                    }),
                    &entry.context,
                );
            }
        }
        if let Some(stop) = &mut self.options.revoke_window {
            stop(window);
        }
    }
}

impl ServiceHandler for WebrtcService {
    fn descriptor(&self) -> ServiceDescriptor {
        super::descriptor(
            "webrtc",
            "NAP-WEBRTC reference handler for shell-mediated WebRTC sessions",
        )
    }
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }
    fn on_unregistered(&mut self) {
        for window in self.sessions.keys().cloned().collect::<Vec<_>>() {
            self.retire(&window, false);
        }
        self.runtime = None;
    }
    fn on_window_destroyed(&mut self, window: &str) {
        self.retire(window, false);
        if let Some(cleanup) = &mut self.options.destroy_window {
            cleanup(window);
        }
    }
    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() {
            self.on_permission_revoked(window);
        }
    }
    fn on_permission_revoked(&mut self, window: &str) {
        self.retire(window, true);
    }
    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        match msg["type"].as_str() {
            Some("webrtc.open") => {
                if let Err(error) = self.open(window, msg, send) {
                    send(reply(msg, Err(error)));
                }
            }
            Some(kind @ ("webrtc.send" | "webrtc.sendBytes" | "webrtc.close")) => {
                send(reply(msg, self.action(window, msg, kind)))
            }
            _ => {}
        }
    }
}
