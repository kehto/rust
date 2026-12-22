//! NAP-COMMON, napplet/naps #67 at 8cd0eae.

mod types;
mod validation;

pub use types::*;
pub use validation::merge_follows;

use super::{decode_nip19, encode_nip19, lower_hex, nip19};
use crate::{LegacyWarning, permissions_enabled};
use indexmap::IndexSet;
use kehto_runtime::{
    ServiceDescriptor, ServiceHandler, ServiceRuntimeContext, UnrecognizedTypeDiagnostic,
};
use serde_json::{Value, json};

const LEGACY: &str = "[FW-COMMON-LEGACY-001] Configure immutable COMMON relay planning for approval-aware social operations. Warning once per service instance.";

/// Offline identifier helpers and host-owned social actions.
pub struct CommonService {
    options: CommonServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    ignored: UnrecognizedTypeDiagnostic,
}

/// Create a service with just the operations your host supports.
///
/// ```
/// use kehto_services::{CommonServiceOptions,create_common_service};
/// use kehto_runtime::ServiceHandler;
/// let mut handler = create_common_service(CommonServiceOptions::default());
/// let request = serde_json::json!({"type":"common.encodeNip19","id":"u",
///     "input":{"type":"npub","hex":"fe".repeat(32)}});
/// handler.handle_message("w",&request,&mut |reply| assert_eq!(reply["ok"], true));
/// ```
pub fn create_common_service(options: CommonServiceOptions) -> CommonService {
    CommonService {
        options,
        runtime: None,
        ignored: Default::default(),
    }
}

struct Access<'a> {
    runtime: Option<&'a ServiceRuntimeContext>,
    window: &'a str,
    plan: Option<&'a CommonRelayPlanner>,
    warning: &'a mut LegacyWarning,
}

impl Access<'_> {
    fn run<T>(
        &mut self,
        operation: CommonRelayOperation,
        target: Option<&Value>,
        resources: &[&str],
        action: impl FnOnce(&CommonServiceContext<'_>) -> CommonResult<T>,
    ) -> CommonResult<T> {
        let relays;
        let context = if let Some(runtime) = self.runtime.filter(|r| permissions_enabled(Some(r))) {
            let plan = self
                .plan
                .and_then(|plan| plan(operation, target))
                .filter(|urls| !urls.is_empty())
                .ok_or("invalid request")?;
            relays = plan
                .into_iter()
                .collect::<IndexSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            CommonServiceContext::authorized(
                runtime,
                self.window,
                "common",
                operation.name(),
                resources,
                Some(&relays),
            )?
        } else {
            self.warning.warn_once(LEGACY);
            CommonServiceContext::host_only(self.window)
        };
        context.check()?;
        let result = action(&context);
        context.check()?;
        result
    }
}

fn encode(input: &Value) -> CommonResult<Value> {
    if input.is_null() {
        return Err("invalid input");
    }
    let parsed =
        serde_json::from_value(input.clone()).map_err(|_| match input["type"].as_str() {
            Some("npub" | "note" | "naddr" | "nprofile" | "nevent" | "nrelay") => "invalid input",
            _ => nip19::UNSUPPORTED,
        })?;
    let value = encode_nip19(&parsed)?;
    Ok(json!({"value":value,"nip19Type":input["type"]}))
}

fn decode(input: &Value) -> CommonResult<Value> {
    let mut result = json!(decode_nip19(input.as_str().ok_or("invalid value")?)?);
    result["nip19Type"] = result["type"].take();
    // The envelope writes its message name over the input discriminator.
    Ok(result)
}

impl CommonService {
    fn run(&mut self, window: &str, kind: &str, input: &Value) -> CommonResult<Value> {
        use CommonRelayOperation::*;
        let hooks = &mut self.options;
        let mut access = Access {
            window,
            runtime: self.runtime.as_ref(),
            plan: hooks.plan_relays.as_deref(),
            warning: &mut hooks.warning,
        };
        let target = &input["target"];
        match kind {
            "common.encodeNip19" | "common.decodeNip19" => {
                CommonServiceContext::local(access.runtime, window, "common", kind)?.check()?;
                if kind == "common.encodeNip19" {
                    encode(&input["input"])
                } else {
                    decode(&input["value"])
                }
            }
            "common.getProfile" => {
                let lookup = hooks
                    .get_profile
                    .as_mut()
                    .ok_or("profile lookup unavailable")?;
                let raw = target.as_str().ok_or("invalid-profile-target")?;
                let key = validation::profile(raw)?;
                let found = access.run(Profile, Some(target), &[raw], |ctx| lookup(&key, ctx))?;
                if let Some(read) = &found.result
                    && (read.event["kind"] != 0 || read.event["pubkey"] != key.pubkey)
                {
                    return Err("invalid-profile-target");
                }
                let mut result = json!(found);
                result["pubkey"] = key.pubkey.into();
                Ok(result)
            }
            "common.follows" => {
                let lookup = hooks.follows.as_mut().ok_or("follows lookup unavailable")?;
                let pubkeys = access.run(Follows, None, &[], lookup)?;
                if !pubkeys.iter().all(|key| lower_hex(key)) {
                    return Err("invalid-pubkey");
                }
                Ok(json!({"pubkeys":pubkeys}))
            }
            "common.follow" | "common.unfollow" => {
                let (op, action) = if kind == "common.follow" {
                    (Follow, hooks.follow.as_mut().ok_or("follow unavailable")?)
                } else {
                    (
                        Unfollow,
                        hooks.unfollow.as_mut().ok_or("unfollow unavailable")?,
                    )
                };
                let input = &input["pubkeys"];
                let keys: Vec<String> =
                    serde_json::from_value(input.clone()).map_err(|_| "invalid-pubkey")?;
                validation::decode_pubkeys(&keys)?;
                let resources = keys.iter().map(String::as_str).collect::<Vec<_>>();
                let result = access.run(op, Some(input), &resources, |ctx| action(&keys, ctx))?;
                Ok(json!(result))
            }
            "common.react" => {
                let action = hooks.react.as_mut().ok_or("react unavailable")?;
                let (id, reaction, href) = validation::reaction(input)?;
                let result = access.run(React, Some(&input["targetEventId"]), &[id], |ctx| {
                    action(id, reaction, href, ctx)
                })?;
                Ok(json!(result))
            }
            _ => {
                let action = hooks.report.as_mut().ok_or("report unavailable")?;
                let report =
                    serde_json::from_value(target.clone()).map_err(|_| "invalid-target")?;
                let key = validation::report_resource(&report)?;
                let reason = serde_json::from_value(input["reason"].clone())
                    .map_err(|_| "invalid-report-reason")?;
                let text = input["text"].as_str().ok_or("invalid-target")?;
                let result = access.run(Report, Some(target), &[key], |ctx| {
                    action(&report, reason, text, ctx)
                })?;
                Ok(json!(result))
            }
        }
    }
}

impl ServiceHandler for CommonService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("common", "1.0.0")
    }

    fn on_registered(&mut self, runtime: ServiceRuntimeContext) {
        self.runtime = Some(runtime);
    }
    fn on_unregistered(&mut self) {
        self.runtime = None;
    }

    fn handle_message(&mut self, window: &str, input: &Value, send: &mut dyn FnMut(Value)) {
        let kind = input["type"].as_str().unwrap_or_default();
        if !matches!(
            kind,
            "common.encodeNip19"
                | "common.decodeNip19"
                | "common.getProfile"
                | "common.follows"
                | "common.follow"
                | "common.unfollow"
                | "common.react"
                | "common.report"
        ) {
            if let Some(warning) = self.ignored.report("common", kind) {
                eprintln!("{warning}");
            }
            return;
        }
        let mut reply = match self.run(window, kind, input) {
            Ok(mut result) => {
                result["ok"] = true.into();
                result
            }
            Err(error) => {
                let mut result = json!({"ok":false,"error":error});
                match kind {
                    "common.getProfile" => {
                        result["pubkey"] = input["target"].as_str().unwrap_or_default().into()
                    }
                    "common.follows" => result["pubkeys"] = json!([]),
                    _ => {}
                }
                result
            }
        };
        reply["type"] = format!("{kind}.result").into();
        reply["id"] = input["id"].as_str().unwrap_or_default().into();
        send(reply);
    }
}
