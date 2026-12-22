//! Deliberately incomplete third-party target. Every malformed reply starts
//! with a real web fixture and changes one part of its wire contract.

use kehto_conformance::*;
use serde_json::{Value, json};

struct IncompleteTarget;
struct PartialSession {
    shell: ShellMode,
    rejected: u64,
}

impl ConformanceTarget for IncompleteTarget {
    fn info(&self) -> TargetInfo {
        TargetInfo {
            name: "incomplete target".into(),
            packages: Default::default(),
        }
    }

    fn boot(&mut self, variant: TargetVariant) -> Result<Box<dyn TargetSession + '_>, String> {
        Ok(Box::new(PartialSession {
            shell: variant.shell,
            rejected: 0,
        }))
    }
}

impl TargetSession for PartialSession {
    fn advertised(&self) -> Advertisement {
        Advertisement {
            domains: [
                "storage", "theme", "inc", "keys", "relay", "upload", "serial", "gamepad",
            ]
            .map(str::to_owned)
            .to_vec(),
            services: Vec::new(),
        }
    }

    fn load_probe(&mut self, spec: &ProbeSpec) -> Result<ProbeEndpoint, String> {
        if self.shell == ShellMode::ShellAbsent {
            match spec.label.as_str() {
                "required" => return Err("unavailable preflight".into()),
                "secondary" => return Ok(ProbeEndpoint::Rejected("no secondary publisher".into())),
                _ => {}
            }
        }
        if spec.label == "domain-serial" {
            return Ok(ProbeEndpoint::Rejected("device unavailable".into()));
        }
        Ok(ProbeEndpoint::Bound(FrameEvidence {
            artifact: "<body></body>".into(),
            verified_hash: String::new(),
            srcdoc: String::new(),
            environment: self.advertised(),
            endpoint_id: (self.shell == ShellMode::ShellPresent).then(|| spec.label.clone()),
        }))
    }

    fn control(&mut self, name: &str, payload: &Value) -> Option<Value> {
        match name {
            "firewall.rejections" | "backend.calls" => Some(json!(self.rejected)),
            "acl.capability" if payload["domain"] == "keys" => Some(Value::Null),
            "acl.capability" => Some(json!("state:read")),
            "acl.revoke" | "acl.grant" | "firewall.block" => Some(json!(true)),
            "policy.snapshot" => Some(
                json!({"aclRejected":self.rejected,"firewallRejected":self.rejected,"aclAllowed":0,"backendSent":0}),
            ),
            _ => None,
        }
    }

    fn trigger(&mut self, name: &str, payload: &Value) -> Option<Vec<ProbeMessage>> {
        match name {
            // The first observation and the one after close both receive this
            // malformed event, exposing both shape and teardown failures.
            "relay.inject" => Some(vec![ProbeMessage {
                endpoint: payload["endpoint"].as_str()?.into(),
                envelope: json!({"type":"relay.event","subId":"conformance-relay-sub"}),
            }]),
            "host.theme" => Some(vec![]),
            _ => None,
        }
    }

    fn send(&mut self, endpoint: &str, request: &Value, _: &RunOptions) -> Vec<ProbeMessage> {
        self.rejected += 1;
        let reply = |envelope: Value| ProbeMessage {
            endpoint: endpoint.into(),
            envelope,
        };
        let id = &request["id"];
        match request["type"].as_str().unwrap_or_default() {
            "theme.get" => vec![reply(json!({"type":"theme.get.result","id":id})); 2],
            "storage.set" => vec![reply(json!({"type":"storage.get.result","id":id}))],
            "storage.get" => vec![reply(
                json!({"type":"storage.get.result","id":id,"error":"denied"}),
            )],
            "keys.forward" => vec![reply(json!({"type":"keys.forward.result"}))],
            "gamepad.subscribe" => vec![reply(json!({"type":"gamepad.state","id":"unexpected"}))],
            "upload.info" => vec![reply(json!({"type":"upload.info.result","id":id}))],
            "upload.status" => vec![reply(json!({"type":"upload.status.result","id":id}))],
            _ => vec![],
        }
    }

    fn destroy_endpoint(&mut self, _: &str) -> Vec<ProbeMessage> {
        Vec::new()
    }
    fn release_endpoints(&mut self) {}

    fn open_legacy_firewall(&mut self) -> Option<Box<dyn TargetSession + '_>> {
        Some(Box::new(PartialSession {
            shell: self.shell,
            rejected: 0,
        }))
    }
}

#[test]
fn incomplete_targets_keep_each_failure_and_its_wire_evidence() {
    let mut target = IncompleteTarget;
    let unsupported = target
        .boot(TargetVariant {
            shell: ShellMode::ShellPresent,
            profile: ConformanceProfile::Minimal,
        })
        .unwrap();
    assert!(unsupported.revocations().is_empty());
    drop(unsupported);
    let run = run_conformance(&mut target, RunOptions::default()).unwrap();
    assert!(!run.ok);
    let diagnostics = |id: &str| {
        let rows: Vec<_> = run
            .checks
            .iter()
            .filter(|row| row.definition.id == id)
            .collect();
        assert_eq!(rows.len(), 2, "{id}");
        assert!(
            rows.iter()
                .all(|row| row.outcome.status == CheckStatus::Fail),
            "{rows:?}"
        );
        rows[0]
            .outcome
            .diagnostics
            .clone()
            .unwrap_or_default()
            .to_string()
    };
    assert!(diagnostics("theme/correlation").contains("Duplicate reply"));
    assert!(diagnostics("storage/correlation").contains("Unexpected error"));
    assert!(diagnostics("storage/correlation").contains("Expected storage.set.result"));
    assert!(diagnostics("keys/correlation").contains("One-way operation"));
    assert!(diagnostics("theme/push").contains("Host control unavailable"));
    assert!(diagnostics("relay/push").contains("after unsubscribe"));
    assert!(diagnostics("catalog/package-field-drift").contains("requires info"));
    for id in [
        "catalog/broadcast-to-loaded",
        "catalog/endpoint-isolation",
        "catalog/acl-denial",
        "catalog/firewall-denial",
        "nip5d/artifact-provenance",
        "serial/correlation",
        "inc/channel-lifecycle",
    ] {
        diagnostics(id);
    }
    assert!(
        run.checks
            .iter()
            .filter(
                |row| row.definition.id == "nip5d/port-binding" && row.variant.ends_with("present")
            )
            .all(|row| row.outcome.status == CheckStatus::Skip)
    );
    assert!(
        run.transcript
            .iter()
            .any(|entry| entry.envelope["type"] == "keys.forward.result")
    );
}

#[test]
fn operation_inventory_and_host_generated_fields_follow_the_reference_cases() {
    assert_eq!(outbound_operations("storage").len(), 4);
    assert!(outbound_operations("missing").is_empty());
    let bound = CASES.iter().find(|row| !row.fill.is_empty()).unwrap();
    let empty = std::collections::BTreeMap::new();
    assert_eq!(bound.request(&empty), bound.envelope);
    assert_eq!(CASES.len(), 202);
    assert_eq!(PUSHES.len(), 29);
}
