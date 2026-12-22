//! NIP-5D PR 2303 private-port and source binding checks.

use super::assess;
use crate::{
    AnchorDomain, CollectContext, ProbeManifest, ProbeMessage, ProbeSpec, ScenarioEvidence, skip,
};
use serde_json::{Value, json};

fn one<'a>(messages: &'a [ProbeMessage], endpoint: &str, kind: &str) -> Option<&'a Value> {
    match messages {
        [one] if one.endpoint == endpoint && one.envelope["type"] == kind => Some(&one.envelope),
        _ => None,
    }
}

fn storage_value(ctx: &mut CollectContext<'_>, endpoint: &str, id: &str, expected: Value) -> bool {
    let replies = ctx.send(
        endpoint,
        &json!({"type":"storage.get", "id":id, "key":"origin"}),
    );
    one(&replies, endpoint, "storage.get.result")
        .is_some_and(|reply| reply["id"] == id && reply.get("value") == Some(&expected))
}

fn port_binding(
    ctx: &mut CollectContext<'_>,
    anchor: AnchorDomain,
    observations: Option<&Value>,
) -> Result<crate::CheckOutcome, String> {
    let mut closed = true;
    let mut revocations = Vec::new();
    for name in [
        "frame.duplicateHello",
        "frame.windowMessage",
        "frame.secondLoad",
    ] {
        ctx.bind(&ProbeSpec::new(name, [anchor.domain()]))?;
        let live = answered(ctx, anchor, name, "before-close");
        let Some(retired) = ctx.control(name, &json!({"endpoint":name})) else {
            return Ok(skip(
                "This target cannot simulate all three document replacement signals",
            ));
        };
        let revoked = ctx
            .revocations()
            .into_iter()
            .find(|event| event.endpoint == name);
        let request = anchor.request("after-close");
        closed &=
            live && retired == true && revoked.is_some() && ctx.send(name, &request).is_empty();
        revocations.push(revoked);
    }
    let projected = observations.map(|data| &data["replacements"]);
    if let Some(trials) = projected {
        closed &= retired(
            trials,
            ["second-hello", "after-window-message", "navigation"],
            true,
        );
    }
    Ok(assess(
        closed,
        "A second hello, window message and replacement each retired a live port",
        "An old port retained authority after a replacement",
    )
    .with_diagnostics(json!({"revocations":revocations,"browser":projected})))
}

fn retired(trials: &Value, names: [&str; 3], bound: bool) -> bool {
    trials.as_array().is_some_and(|rows| {
        rows.len() == names.len()
            && rows.iter().zip(names).all(|(trial, name)| {
                trial["name"] == name
                    && trial["answered"] == false
                    && trial["liveBefore"] == bound
                    && trial["wasBound"] == bound
                    && trial["attempts"] == usize::from(bound)
                    && trial["stillBound"] == false
                    && trial["revocation"]["endpoint"] == format!("browser-{name}")
                    && trial["revocation"]["frameRemoved"] == true
            })
    })
}

fn hello_fault(observations: Option<&Value>) -> crate::CheckOutcome {
    let Some(observations) = observations else {
        return skip("Requires a browser observation. Use kehto conformance --browser.");
    };
    let trials = &observations["bootstrapFaults"];
    assess(
        retired(
            trials,
            [
                "hello-without-port",
                "hello-with-two-ports",
                "window-message",
            ],
            false,
        ),
        "Zero ports, two ports and a window message each retired the frame before binding",
        "A bootstrap fault was unobserved or allowed a later handoff",
    )
    .with_diagnostics(trials.clone())
}

pub(super) fn rogue_ignored(observations: Option<&Value>) -> bool {
    observations.is_none_or(|record| {
        let evidence = &record["unregistered"];
        evidence["completed"] == true
            && evidence["stillLive"] == true
            && evidence["received"] == json!([])
            && evidence["dispatched"] == json!([])
            && evidence["unrouted"]
                == json!([{"type":"napplet.hello","origin":"null","reason":"unregistered-window"}])
    })
}

pub(super) fn answered(
    ctx: &mut CollectContext<'_>,
    anchor: AnchorDomain,
    endpoint: &str,
    id: &str,
) -> bool {
    let replies = ctx.send(endpoint, &anchor.request(id));
    one(&replies, endpoint, anchor.result_type()).is_some_and(|reply| reply["id"] == id)
}

fn source_binding(
    ctx: &mut CollectContext<'_>,
    anchor: AnchorDomain,
    hash: &str,
) -> Result<bool, String> {
    ctx.bind(
        &ProbeSpec::new("secondary", [anchor.domain()])
            .with_manifest(ProbeManifest::SecondPublisher),
    )?;
    let payload = json!({"endpoint":"primary"});
    let before = ctx.control("frame.identity", &payload);
    let claims = json!({
        "windowId":"secondary", "dTag":"forged", "aggregateHash":"forged",
        "manifestKey":"forged", "instanceId":"secondary", "source":"secondary"
    });
    let mut forged = anchor.request("claimed");
    forged
        .as_object_mut()
        .expect("anchor envelope")
        .extend(claims.as_object().expect("identity claims").clone());
    let replies = ctx.send("primary", &forged);
    let mut ready = claims;
    ready["type"] = json!("shell.ready");
    ctx.send("primary", &ready);
    let after = ctx.control("frame.identity", &payload);
    let bound = match &before {
        Some(identity) => {
            before == after
                && identity["artifactHash"] == hash
                && identity["dTag"]
                    .as_str()
                    .is_some_and(|tag| !tag.is_empty() && tag != "forged")
        }
        None => anchor == AnchorDomain::Storage,
    };
    let mut isolated = true;
    if anchor == AnchorDomain::Storage {
        forged["type"] = json!("storage.set");
        forged["id"] = json!("bind");
        forged["key"] = json!("origin");
        forged["value"] = json!("primary");
        let writes = ctx.send("primary", &forged);
        isolated = one(&writes, "primary", "storage.set.result")
            .is_some_and(|reply| reply["id"] == "bind" && reply.get("error").is_none())
            && storage_value(ctx, "primary", "own", json!("primary"))
            && storage_value(ctx, "secondary", "other", Value::Null);
    }
    Ok(isolated
        && bound
        && one(&replies, "primary", anchor.result_type())
            .is_some_and(|reply| reply["id"] == "claimed")
        && ctx.send("unregistered", &forged).is_empty())
}

fn quiet(
    ctx: &mut CollectContext<'_>,
    anchor: AnchorDomain,
    endpoint: &str,
    messages: &[Value],
) -> bool {
    let before = answered(ctx, anchor, endpoint, "pre");
    let silent = messages
        .iter()
        .all(|item| ctx.send(endpoint, item).is_empty());
    let after = answered(ctx, anchor, endpoint, "post");
    before
        && silent
        && after
        && !ctx
            .revocations()
            .iter()
            .any(|item| item.endpoint == endpoint)
}

pub(super) fn collect(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    let Some(anchor) = ctx.anchor() else {
        for definition in super::nip5d_wire_scenario().checks {
            evidence.record(
                definition.id,
                skip("No independent anchor domain is available"),
            );
        }
        return Ok(evidence);
    };
    let primary = ctx.bind(&ProbeSpec::new("primary", [anchor.domain(), "shell"]))?;
    let observations = ctx.control("browser.observations", &Value::Null);
    evidence.record(
        "nip5d/port-binding",
        port_binding(ctx, anchor, observations.as_ref())?,
    );
    evidence.record("nip5d/hello-fault", hello_fault(observations.as_ref()));

    let domains = ctx
        .advertised
        .domains
        .iter()
        .filter(|d| *d != "shell")
        .collect::<Vec<_>>();
    ctx.bind(&ProbeSpec::new("wire", domains))?;
    let mut unknown = vec![
        json!({"type":"unassigned.probe","id":"unassigned"}),
        json!({"type":"unqualified","id":"unqualified"}),
        json!({"type":anchor.result_type(),"id":"wrong-direction"}),
        json!({"type":"shell.init"}),
    ];
    for domain in &ctx.advertised.domains {
        unknown.push(json!({"type":format!("{domain}.conformanceNoSuchAction"),"id":domain}));
    }
    evidence.record(
        "nip5d/unknown-envelope",
        assess(
            quiet(ctx, anchor, "wire", &unknown),
            "Unknown and wrong-direction message types were ignored on a live port",
            "An unknown or host-only message generated traffic or closed the port",
        ),
    );
    let malformed = [
        Value::Null,
        json!(42),
        json!("shell.ready"),
        json!([]),
        json!(["REQ", "legacy-sub", {"kinds":[1]}]),
        json!(["EVENT", {"kind":1,"content":"legacy","tags":[],"created_at":0}]),
        json!(["CLOSE", "legacy-sub"]),
        json!([anchor.request("wrapped")]),
        json!({"type":7}),
        json!({"data":{"type":"shell.ready"}}),
    ];
    evidence.record(
        "nip5d/plain-object-wire",
        assess(
            quiet(ctx, anchor, "wire", &malformed),
            "Legacy arrays, scalars and malformed objects were ignored on a live port",
            "A malformed message reached an active route or closed the port",
        ),
    );
    let before = answered(ctx, anchor, "primary", "before");
    ctx.send("primary", &json!({"type":"shell.ready"}));
    evidence.record(
        "nip5d/source-binding",
        assess(
            source_binding(ctx, anchor, &primary.verified_hash)?
                && rogue_ignored(observations.as_ref()),
            "Payload claims could not redirect identity or replies to another publisher",
            "A forged source affected identity or reply routing",
        )
        .with_diagnostics(
            json!({"unregistered":observations.as_ref().map(|e| &e["unregistered"])}),
        ),
    );
    let after = answered(ctx, anchor, "primary", "after");
    let projected = observations
        .as_ref()
        .is_none_or(|o| o["shellProjected"] == true);
    evidence.record(
        "nip5d/readiness-independent",
        assess(
            before && after && projected && answered(ctx, anchor, "secondary", "without"),
            "The granted domain worked before and after ready and without the shell domain",
            "An independent domain depended on the shell lifecycle",
        )
        .with_diagnostics(json!({"anchor":anchor.domain()})),
    );
    Ok(evidence)
}
