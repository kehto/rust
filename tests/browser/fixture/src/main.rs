//! Test-only host over stdin/stdout. Only Playwright's parent driver talks to it.
//! Each verified document gets its own slot. Keeping retired slots lets us check
//! that even a late callback cannot reach a replacement under the same window ID.

mod approval;
mod inc;

use kehto_mocks::{MockOptions, create_mock_nap_environment};
use kehto_nip::{NostrEvent, verify_artifact};
use kehto_runtime::Runtime;
use kehto_services::{
    UploadRequest, UploadResult, UploadServiceOptions, Uploader, UploaderContext,
    create_upload_service,
};
use kehto_shell::{
    FrameDelivery, FrameId, ShellBridge, WEB_APPROVAL_JS, WEB_INC_JS, WEB_PROJECTION_JS,
    create_shell_bridge,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Command {
    Script,
    IncScript,
    ApprovalScript,
    Approval {
        request: Value,
    },
    Prepare {
        window: String,
        event: NostrEvent,
        html: String,
        domains: Vec<String>,
        #[serde(rename = "typedIncLimit")]
        typed_inc_limit: Option<u32>,
    },
    Hello {
        slot: usize,
    },
    Message {
        slot: usize,
        message: Value,
        #[serde(rename = "payloadBytes")]
        payload_bytes: Option<usize>,
    },
    Close {
        slot: usize,
    },
}

/// The reference service receives real bytes but keeps the upload in memory.
#[derive(Default)]
struct MemoryStore(Vec<Vec<u8>>);

impl Uploader for MemoryStore {
    fn upload(
        &mut self,
        request: &UploadRequest,
        ctx: &mut UploaderContext,
    ) -> std::result::Result<UploadResult, String> {
        self.0.push(request.data.clone());
        let url = format!("https://example.test/{}", ctx.upload_id);
        let mut result = UploadResult::complete("memory", url, &request.data);
        result.mime_type = request.mime_type.clone();
        Ok(result)
    }
}

struct Host {
    bridge: ShellBridge<Runtime>,
    slots: Vec<FrameId>,
    approvals: approval::Approvals,
    inc: inc::Projection,
}

impl Host {
    fn new() -> Self {
        let mut runtime = Runtime::default();
        // Native runtime domains stay native. Mock ancillary services so the
        // full browser namespace can run without reaching relays or devices.
        let mocks = create_mock_nap_environment(MockOptions {
            except: vec!["upload".to_owned()],
            ..MockOptions::default()
        });
        mocks.register(&mut runtime);
        let uploader = create_upload_service(UploadServiceOptions::new(MemoryStore::default()));
        runtime.register_service("upload", uploader);
        Self {
            bridge: create_shell_bridge(runtime),
            slots: Vec::new(),
            approvals: approval::Approvals::default(),
            inc: inc::Projection::default(),
        }
    }

    fn frame(&self, slot: usize) -> Result<FrameId> {
        self.slots.get(slot).copied().ok_or("unknown slot".into())
    }

    fn route(&self, deliveries: Vec<FrameDelivery>) -> Result<Vec<Value>> {
        let mut replies = Vec::new();
        for delivery in deliveries {
            if !self.bridge.can_deliver(&delivery) {
                continue;
            }
            let slot = self
                .slots
                .iter()
                .position(|&id| id == delivery.frame_id)
                .ok_or("delivery for an unregistered frame")?;
            replies.push(json!({"slot": slot, "message": delivery.message}));
        }
        Ok(replies)
    }

    fn execute(&mut self, line: &str) -> Result<Value> {
        match serde_json::from_str(line)? {
            Command::Script => Ok(json!(WEB_PROJECTION_JS)),
            Command::IncScript => Ok(json!(WEB_INC_JS)),
            Command::ApprovalScript => Ok(json!(WEB_APPROVAL_JS)),
            Command::Approval { request } => self.approvals.command(request),
            Command::Prepare {
                window,
                event,
                html,
                domains,
                typed_inc_limit,
            } => {
                let artifact = verify_artifact(&event, html.as_bytes())?;
                let mut doc = self.bridge.prepare_napplet(&window, &artifact, domains)?;
                let slot = self.slots.len();
                if let Some(limit) = typed_inc_limit {
                    self.inc.prepare(&mut doc, &artifact, slot, limit)?;
                }
                self.slots.push(doc.frame_id);
                Ok(json!({
                    "slot": slot,
                    "srcdoc": doc.srcdoc,
                    "artifactHash": artifact.artifact_hash(),
                }))
            }
            Command::Hello { slot } => Ok(json!(self.bridge.accept_hello(self.frame(slot)?))),
            Command::Close { slot } => {
                let id = self.frame(slot)?;
                let mut replies = self.inc.retire(&self.bridge, id);
                let retired = self.bridge.close_frame(id);
                let pushes = self.bridge.drain_deliveries();
                replies.extend(self.route(pushes)?);
                Ok(json!({"retired":retired, "replies":replies}))
            }
            Command::Message {
                slot,
                message,
                payload_bytes,
            } => {
                let id = self.frame(slot)?;
                if self.inc.uses(id)
                    && message["type"]
                        .as_str()
                        .is_some_and(|name| name.starts_with("inc."))
                {
                    return self.inc.dispatch(&self.bridge, id, &message, payload_bytes);
                }
                let replies = self.bridge.handle_message(id, &message);
                self.route(replies).map(Value::Array)
            }
        }
    }
}

fn run(input: impl BufRead, mut output: impl Write) -> Result<()> {
    let mut host = Host::new();
    for line in input.lines() {
        let reply = match host.execute(&line?) {
            Ok(value) => json!({ "value": value }),
            Err(error) => json!({ "error": error.to_string() }),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}

fn main() -> Result<()> {
    run(io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_artifact() -> (Value, &'static str) {
        // The web-generated fixture requires relay, although its HTML names keys.
        let event = serde_json::from_str(include_str!(
            "../../../../crates/nip/tests/fixtures/named.json"
        ))
        .unwrap();
        let html = include_str!("../../../../crates/nip/tests/fixtures/named.html");
        (event, html)
    }

    #[test]
    fn management_commands_are_independent_of_napplet_registrations() {
        let mut host = Host::new();
        let request = json!({"kind":"manage","command":{"action":"refresh"}});
        let command = json!({"op":"approval","request":request});
        let response = host.execute(&command.to_string()).unwrap();
        assert_eq!(response["available"], true);
        assert_eq!(response["grants"], json!([]));
        assert!(host.slots.is_empty());
    }

    #[test]
    fn projected_inc_keeps_each_snapshot_in_its_bound_parent() {
        let mut host = Host::new();
        let (event, html) = signed_artifact();
        let mut command = |input: Value| host.execute(&input.to_string());
        assert_eq!(command(json!({"op":"incScript"})).unwrap(), WEB_INC_JS);
        for (window, limit) in [("a", 128), ("b", 64)] {
            let prepared = command(json!({
                "op":"prepare", "window":window, "event":event, "html":html,
                "domains":["relay","inc"], "typedIncLimit":limit
            }))
            .unwrap();
            assert!(
                prepared["srcdoc"]
                    .as_str()
                    .unwrap()
                    .contains("typedIncLimit")
            );
        }
        let subscribe = json!({"op":"message", "slot":1, "message":{
            "type":"inc.subscribe", "id":"listen", "topic":"series"
        }});
        assert!(command(subscribe.clone()).is_err());
        for slot in 0..2 {
            assert_eq!(command(json!({"op":"hello","slot":slot})).unwrap(), true);
        }
        assert_eq!(command(subscribe).unwrap()[0]["withPayload"], false);
        let emit = |size| {
            json!({"op":"message","slot":0,"payloadBytes":size,
            "message":{"type":"inc.emit","topic":"series"}})
        };
        assert_eq!(command(emit(65)).unwrap(), json!([]));
        let delivery = command(emit(64)).unwrap();
        assert_eq!(delivery[0]["withPayload"], true);
        assert!(delivery[0]["message"].get("payload").is_none());
        let endpoint = &delivery[0]["message"]["sender"];
        let opened = command(json!({"op":"message","slot":1,"message":{
            "type":"inc.channel.open","id":"open","target":endpoint
        }}))
        .unwrap();
        assert_eq!(opened[0]["slot"], 0);
        let closed = command(json!({"op":"close","slot":0})).unwrap();
        assert_eq!(closed["replies"][0]["slot"], 1);
        assert_eq!(closed["replies"][0]["message"]["reason"], "peer destroyed");
    }

    #[test]
    fn invalid_commands_leave_the_slot_available_for_verified_bytes() {
        let mut host = Host::new();
        let (event, html) = signed_artifact();
        let prepare = |source: &str, grants: &[&str]| {
            json!({"op":"prepare","window":"w","event":event,"html":source,"domains":grants})
                .to_string()
        };
        assert_eq!(
            host.execute(r#"{"op":"script"}"#).unwrap(),
            WEB_PROJECTION_JS
        );
        assert!(host.execute(&prepare("altered", &["relay"])).is_err());
        assert!(host.execute(&prepare(html, &[])).is_err());
        assert!(host.execute(r#"{"op":"close","slot":0}"#).is_err());
        assert!(
            host.execute(r#"{"op":"message","slot":0,"message":{}}"#)
                .is_err()
        );
        let doc = host.execute(&prepare(html, &["relay"])).unwrap();
        assert_eq!(doc["slot"], 0);
        assert_eq!(doc["artifactHash"], event["tags"][1][1]);
        assert!(
            doc["srcdoc"]
                .as_str()
                .unwrap()
                .contains("<body>Verified</body>")
        );
    }

    #[test]
    fn a_held_reply_cannot_reach_a_replacement_document() {
        let mut host = Host::new();
        let (event, html) = signed_artifact();
        let command = json!({
            "op":"prepare","window":"w","event":event,"html":html,"domains":["relay","storage"]
        })
        .to_string();
        host.execute(&command).unwrap();
        assert!(host.bridge.accept_hello(host.slots[0]));
        let held = host.bridge.handle_message(
            host.slots[0],
            &json!({"type":"storage.keys","id":"original"}),
        );
        assert_eq!(held.len(), 1);
        assert!(host.bridge.can_deliver(&held[0]));
        assert!(host.bridge.close_frame(host.slots[0]));
        host.execute(&command).unwrap();
        assert!(host.bridge.accept_hello(host.slots[1]));
        assert!(host.route(held).unwrap().is_empty());
    }

    #[test]
    fn replies_follow_the_original_registration_until_close() {
        let (event, html) = signed_artifact();
        let commands = [
            json!({"op":"hello","slot":0}),
            json!({"op":"prepare","window":"w","event":event,"html":html,"domains":["relay","upload"]}),
            json!({"op":"hello","slot":0}),
            json!({"op":"message","slot":0,"message":{
                "type":"upload.upload","id":"fixture",
                "request":{"data":[0,1,200,255],"mimeType":"application/octet-stream"}
            }}),
            json!({"op":"close","slot":0}),
            json!({"op":"message","slot":0,"message":{"type":"upload.info","id":"retired"}}),
        ];
        let input = commands
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output).unwrap();
        let replies: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(replies.len(), commands.len());
        assert_eq!(replies[0]["error"], "unknown slot");
        assert_eq!(replies[1]["value"]["slot"], 0);
        assert_eq!(replies[2]["value"], true);
        let reply = &replies[3]["value"][0];
        assert_eq!(reply["slot"], 0);
        assert_eq!(reply["message"]["id"], "fixture");
        assert_eq!(reply["message"]["result"]["size"], 4);
        assert_eq!(replies[4]["value"]["retired"], true);
        assert_eq!(replies[5]["value"], json!([]));
    }
}
