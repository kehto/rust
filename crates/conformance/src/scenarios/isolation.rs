//! Pre-request push delivery, endpoint retirement and denial paths.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::{
    CheckOutcome, CollectContext, OperationCase, ProbeMessage, ProbeSpec, ScenarioEvidence,
    domain_cases, fail, pass, skip,
};

fn exact(messages: &[ProbeMessage], labels: &[&str], kind: &str, data: &Value) -> bool {
    let endpoints: BTreeSet<_> = messages
        .iter()
        .map(|message| message.endpoint.as_str())
        .collect();
    let field = if kind == "identity.changed" {
        "pubkey"
    } else {
        "theme"
    };
    messages.len() == labels.len()
        && endpoints == labels.iter().copied().collect()
        && messages.iter().all(|message| {
            message.envelope["type"] == kind
                && message.envelope[field] == *data
                && message.envelope.get("id").is_none()
        })
}

fn broadcast(ctx: &mut CollectContext<'_>, domain: &str) -> Result<Option<(bool, bool)>, String> {
    let (control, kind, payload) = if domain == "theme" {
        (
            "host.theme",
            "theme.changed",
            json!({"colors":{"background":"#171920","text":"#efefed","primary":"#5eeea2"}}),
        )
    } else {
        ("host.identity", "identity.changed", json!(""))
    };
    for label in ["first", "survivor"] {
        ctx.bind(&ProbeSpec::new(label, [domain]))?;
    }
    ctx.bind(&ProbeSpec::new("other", ["storage"]))?;
    let initial = ctx.trigger(control, &payload);
    ctx.destroy_endpoint("first");
    let later = ctx.trigger(control, &payload);
    ctx.destroy_endpoint("survivor");
    ctx.destroy_endpoint("other");
    Ok(initial.zip(later).map(|(before, after)| {
        (
            exact(&before, &["first", "survivor"], kind, &payload),
            exact(&after, &["survivor"], kind, &payload),
        )
    }))
}

fn pushes(ctx: &mut CollectContext<'_>, evidence: &mut ScenarioEvidence) -> Result<(), String> {
    let mut before = Vec::new();
    let mut after = Vec::new();
    for domain in ["theme", "identity"] {
        if ctx.selected(domain)
            && let Some((loaded, retired)) = broadcast(ctx, domain)?
        {
            before.push((domain, loaded));
            after.push((domain, retired));
        }
    }
    for (id, observations, detail) in [
        (
            "catalog/broadcast-to-loaded",
            before,
            "Every eligible frame received a broadcast before sending any request",
        ),
        (
            "catalog/endpoint-isolation",
            after,
            "Only the surviving eligible endpoint received the next broadcast",
        ),
    ] {
        let outcome = if observations.is_empty() {
            skip("No selected domain exposes a broadcast control")
        } else if observations.iter().all(|(_, observed)| *observed) {
            pass(detail).with_diagnostics(json!(observations))
        } else {
            fail("A broadcast missed an eligible endpoint or leaked to another endpoint")
                .with_diagnostics(json!(observations))
        };
        evidence.record(id, outcome);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Acl,
    Firewall,
}

fn canonical(item: &OperationCase, message: &Value) -> bool {
    let kind = message["type"].as_str().unwrap_or_default();
    if item.message_type() == "gamepad.subscribe" {
        return kind == "gamepad.state" && message.get("id").is_none();
    }
    // A policy fallback still has to satisfy the NAP-THEME wire schema.
    if item.message_type() == "theme.get" && !super::valid_theme(&message["theme"]) {
        return false;
    }
    let resource_error = item.message_type().starts_with("resource.")
        && kind == format!("{}.error", item.message_type());
    message["id"] == item.envelope["id"] && (item.reply.as_deref() == Some(kind) || resource_error)
}

fn deny(
    ctx: &mut CollectContext<'_>,
    gate: Gate,
    endpoint: &str,
    domain: &str,
    item: &OperationCase,
) -> Option<Value> {
    let mut control = json!({"endpoint":endpoint,"domain":domain,"type":item.message_type()});
    let key = if gate == Gate::Acl {
        let capability = ctx.control("acl.capability", &control)?;
        if capability.is_null() {
            return None;
        }
        control["capability"] = capability;
        "acl.revoke"
    } else {
        "firewall.block"
    };
    let armed = ctx.control(key, &control)?;
    let before = snapshot(ctx, gate, domain, &control)?;
    let mut request = ctx.prepare_request(item, &BTreeMap::new());
    if domain == "storage" {
        request["key"] = json!(endpoint);
    }
    let replies = ctx.send(endpoint, &request);
    let after = snapshot(ctx, gate, domain, &control)?;
    let rejected = if gate == Gate::Acl {
        "aclRejected"
    } else {
        "firewallRejected"
    };
    let untouched = match gate {
        Gate::Acl => {
            before["aclAllowed"] == after["aclAllowed"]
                && before["backendSent"] == after["backendSent"]
        }
        Gate::Firewall => before["backendCalls"] == after["backendCalls"],
    };
    let mut valid = armed == true
        && after[rejected].as_u64()? > before[rejected].as_u64()?
        && untouched
        && replies
            .iter()
            .all(|m| m.endpoint == endpoint && canonical(item, &m.envelope));
    if gate == Gate::Acl {
        valid &= ctx.control("acl.grant", &control)? == true;
        if domain == "storage" {
            let read = ctx.send(
                endpoint,
                &json!({"type":"storage.get","id":"verify","key":endpoint}),
            );
            valid &= matches!(read.as_slice(), [value] if value.envelope.get("value").is_some_and(Value::is_null));
        }
    }
    Some(
        json!({"domain":domain,"request":item.message_type(),"valid":valid,
        "replies":replies.into_iter().map(|m| m.envelope).collect::<Vec<_>>(),
        "before":before,"after":after}),
    )
}

fn snapshot(
    ctx: &mut CollectContext<'_>,
    gate: Gate,
    domain: &str,
    control: &Value,
) -> Option<Value> {
    if gate == Gate::Acl {
        return ctx.control("policy.snapshot", control);
    }
    // On the legacy path the runtime evaluates ACL first. The authenticated
    // endpoint's Firewall rejections and actual backend invocations are the
    // relevant observations, including handlers that never emit a response.
    let rejected = ctx.control("firewall.rejections", control)?.as_u64()?;
    let calls = ctx.control("backend.calls", &json!(domain))?.as_u64()?;
    Some(json!({"firewallRejected":rejected,"backendCalls":calls}))
}

fn denials(ctx: &mut CollectContext<'_>, gate: Gate) -> Result<CheckOutcome, String> {
    let mut rows = Vec::new();
    let domains = ctx.advertised.domains.clone();
    for domain in domains.iter().filter(|name| *name != "shell") {
        if !ctx.selected(domain) {
            continue;
        }
        let Some(item) =
            domain_cases(domain).find(|item| item.reply.is_some() || domain == "gamepad")
        else {
            continue;
        };
        let prefix = if gate == Gate::Acl {
            "denied"
        } else {
            "firewall"
        };
        let endpoint = format!("{prefix}-{domain}");
        ctx.bind(&ProbeSpec::new(&endpoint, [domain]))?;
        if let Some(row) = deny(ctx, gate, &endpoint, domain, item) {
            rows.push(row);
        }
        ctx.destroy_endpoint(&endpoint);
    }
    Ok(if rows.is_empty() {
        skip("No selected request has the required policy controls and capability")
    } else if rows.iter().all(|row| row["valid"] == true) {
        pass(format!(
            "{} denied requests produced only silence or canonical replies with no service output",
            rows.len()
        ))
        .with_diagnostics(json!(rows))
    } else {
        fail("A policy denial was missing, reached a backend or produced a noncanonical reply")
            .with_diagnostics(json!(rows))
    })
}

pub(super) fn isolation(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    pushes(ctx, &mut evidence)?;
    evidence.record("catalog/acl-denial", denials(ctx, Gate::Acl)?);
    Ok(evidence)
}

pub(super) fn firewall(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    let outcome = match ctx.with_legacy_firewall(|scoped| denials(scoped, Gate::Firewall)) {
        Some(rows) => rows?,
        None => skip("The target has no scoped legacy Firewall gate"),
    };
    evidence.record("catalog/firewall-denial", outcome);
    Ok(evidence)
}
