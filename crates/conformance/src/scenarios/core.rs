//! NIP-5D PR 2303 and NAP-SHELL checks shared by both target variants.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{assess, browser};
use crate::{
    CollectContext, FrameEvidence, ProbeEndpoint, ProbeManifest, ProbeMessage, ProbeSpec,
    ScenarioEvidence, ShellMode, skip,
};

const FRAME_CHECKS: [(&str, &str, &str, &str); 7] = [
    (
        "nip5d/frame-policy",
        "framePolicy",
        "Parent frame policy was active before mount",
        "Parent policy was missing or late",
    ),
    (
        "nip5d/webrtc-isolation",
        "rtcLocked",
        "Native RTC globals were disabled before author code",
        "A native RTC global was accessible or mutable",
    ),
    (
        "nip5d/sandbox",
        "sandbox",
        "Opaque sandbox permits scripts only",
        "The frame inherited extra permissions or origin access",
    ),
    (
        "nip5d/injection-order",
        "injectionOrder",
        "Classic and module code saw the grants immediately",
        "The namespace was missing from an authored script",
    ),
    (
        "nip5d/injection-scope",
        "injectionScope",
        "Injected names matched the assigned domains",
        "Injected names differed from the host grants",
    ),
    (
        "nip5d/no-window-nostr",
        "noNostr",
        "No signer was visible in the frame",
        "The frame exposed window.nostr",
    ),
    (
        "nip5d/port-private",
        "portPrivate",
        "Author code could not obtain the retained port",
        "The applet observed the private channel",
    ),
];

fn pristine(frame: &FrameEvidence) -> bool {
    let hash = format!("{:x}", Sha256::digest(frame.artifact.as_bytes()));
    let Some((before, after)) = frame.artifact.split_once("<head>") else {
        return false;
    };
    hash == frame.verified_hash
        && frame
            .srcdoc
            .strip_prefix(&format!("{before}<head>"))
            .and_then(|middle| middle.strip_suffix(after))
            .is_some_and(|injection| {
                injection.contains("<script data-kehto-nip5d-injection>")
                    && injection.contains("Content-Security-Policy")
                    && !frame.artifact.contains("data-kehto-nip5d-injection")
            })
}

pub(super) fn load(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    let observation = ctx.control("browser.observations", &Value::Null);
    for (id, field, success, failure) in FRAME_CHECKS {
        evidence.record(id, browser(&observation, field, success, failure));
    }
    let narrow = ctx.bind(&ProbeSpec::new("optional", ["storage"]))?;
    let required = ctx.load_probe(
        &ProbeSpec::new("required", ["storage"]).with_manifest(ProbeManifest::RequiresTheme),
    )?;
    let granted = ctx
        .bind(&ProbeSpec::new("granted", ["theme"]).with_manifest(ProbeManifest::RequiresTheme))?;
    evidence.record("nip5d/artifact-provenance", assess(
        pristine(&narrow) && pristine(&granted),
        "The signed HTML hashes matched and only a CSP and bootstrap insertion preceded author code",
        "The document changed outside the head insertion or the verified digest differed",
    ));
    evidence.record(
        "nip5d/manifest-capabilities",
        assess(
            narrow.environment.domains == ["storage"]
                && granted.environment.domains == ["theme"]
                && ctx
                    .send("optional", &json!({"type":"theme.get","id":"undeclared"}))
                    .is_empty(),
            "An optional declaration alone granted no access and a granted requirement loaded",
            "The injected environment or authorized traffic escaped the assigned grants",
        ),
    );
    evidence.record(
        "kehto/requires-preflight",
        assess(
            matches!(required, ProbeEndpoint::Rejected(_)),
            "An unavailable required domain prevented admission",
            "A required domain was missing when the frame loaded",
        ),
    );
    Ok(evidence)
}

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

fn source_binding(ctx: &mut CollectContext<'_>) -> Result<bool, String> {
    ctx.bind(
        &ProbeSpec::new("secondary", ["storage"]).with_manifest(ProbeManifest::SecondPublisher),
    )?;
    let forged = json!({
        "type":"storage.set", "id":"bind", "key":"origin", "value":"primary",
        "windowId":"secondary", "dTag":"forged", "aggregateHash":"forged",
        "manifestKey":"forged", "instanceId":"secondary", "source":"secondary"
    });
    let writes = ctx.send("primary", &forged);
    Ok(one(&writes, "primary", "storage.set.result")
        .is_some_and(|reply| reply["id"] == "bind" && reply.get("error").is_none())
        && storage_value(ctx, "primary", "own", json!("primary"))
        && storage_value(ctx, "secondary", "other", Value::Null)
        && ctx.send("unregistered", &forged).is_empty())
}

fn port_binding(ctx: &mut CollectContext<'_>) -> Result<crate::CheckOutcome, String> {
    let mut closed = true;
    let mut revocations = Vec::new();
    for name in [
        "frame.duplicateHello",
        "frame.windowMessage",
        "frame.secondLoad",
    ] {
        ctx.bind(&ProbeSpec::new(name, ["storage"]))?;
        let live = storage_value(ctx, name, "before-close", Value::Null);
        let Some(retired) = ctx.control(name, &json!({"endpoint":name})) else {
            return Ok(skip(
                "This target cannot simulate all three document replacement signals",
            ));
        };
        let revoked = ctx
            .revocations()
            .into_iter()
            .find(|event| event.endpoint == name);
        let request = json!({"type":"storage.get","id":"after-close","key":"origin"});
        closed &=
            live && retired == true && revoked.is_some() && ctx.send(name, &request).is_empty();
        revocations.push(revoked);
    }
    Ok(assess(
        closed,
        "A second hello, window message and replacement each retired a live port",
        "An old port retained authority after a replacement",
    )
    .with_diagnostics(json!(revocations)))
}

pub(super) fn wire(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    ctx.bind(&ProbeSpec::new("primary", ["storage", "shell"]))?;
    evidence.record("nip5d/port-binding", port_binding(ctx)?);
    let observations = ctx.control("browser.observations", &Value::Null);
    evidence.record(
        "nip5d/hello-fault",
        browser(
            &observations,
            "helloFault",
            "A malformed bootstrap handoff retired the frame",
            "A malformed handoff left a live frame",
        ),
    );
    let unknown = [
        "unassigned.probe",
        "storage.unknown",
        "storage.get.result",
        "shell.init",
    ];
    evidence.record(
        "nip5d/unknown-envelope",
        assess(
            unknown.into_iter().all(|kind| {
                ctx.send("primary", &json!({"type":kind,"id":"x"}))
                    .is_empty()
            }),
            "Unknown and wrong-direction message types were ignored",
            "An unknown or host-only message generated traffic",
        ),
    );
    let malformed = [
        Value::Null,
        json!(true),
        json!("shell.ready"),
        json!([]),
        json!(["storage.get", "id"]),
        json!({"type":7}),
        json!({"data":{"type":"shell.ready"}}),
    ];
    evidence.record(
        "nip5d/plain-object-wire",
        assess(
            malformed
                .iter()
                .all(|value| ctx.send("primary", value).is_empty()),
            "Legacy arrays, scalars and malformed objects received no reply",
            "A malformed envelope reached an active route",
        ),
    );
    let before = storage_value(ctx, "primary", "before", Value::Null);
    ctx.send("primary", &json!({"type":"shell.ready"}));
    evidence.record(
        "nip5d/source-binding",
        assess(
            source_binding(ctx)?,
            "Payload claims could not redirect storage or replies to another publisher",
            "A forged source affected storage isolation or reply routing",
        ),
    );
    let after = storage_value(ctx, "primary", "after", json!("primary"));
    let projected = observations
        .as_ref()
        .is_none_or(|o| o["shellProjected"] == true);
    evidence.record(
        "nip5d/readiness-independent",
        assess(
            before && after && projected && storage_value(ctx, "secondary", "without", Value::Null),
            "Storage worked before and after ready and without the shell domain",
            "A storage request depended on the shell lifecycle",
        ),
    );
    Ok(evidence)
}

fn correct_snapshot(messages: &[ProbeMessage], endpoint: &str, frame: &FrameEvidence) -> bool {
    // Count duplicate deliveries in once-per-lifecycle. Here each delivery
    // must independently carry the right source and environment.
    !messages.is_empty()
        && messages.iter().all(|message| {
            let init = &message.envelope;
            message.endpoint == endpoint
                && init["type"] == "shell.init"
                && init["capabilities"]["domains"] == json!(frame.environment.domains)
                && init["services"] == json!(frame.environment.services)
                && init.get("id").is_none()
        })
}

pub(super) fn shell(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    let ready = json!({"type":"shell.ready"});
    let independent = ctx.bind(&ProbeSpec::new("independent", ["theme"]))?;
    let query = ctx.send(
        "independent",
        &json!({"type":"theme.get","id":"independent"}),
    );
    evidence.record(
        "shell/optional",
        assess(
            independent.environment.domains == ["theme"]
                && ctx.send("independent", &ready).is_empty()
                && one(&query, "independent", "theme.get.result")
                    .is_some_and(|v| super::valid_theme(&v["theme"])),
            "A theme-only endpoint operated without a shell environment",
            "An endpoint without shell received an environment or could not query theme",
        ),
    );
    let absent = ctx.variant.shell == ShellMode::ShellAbsent;
    let observations = ctx.control("browser.observations", &Value::Null);
    for (id, field, ok, error) in [
        (
            "shell/receiver-order",
            "receiverOrder",
            "A receiver preceded one bare ready",
            "A missing receiver or malformed ready was observed",
        ),
        (
            "shell/retained-environment",
            "retainedEnvironment",
            "The initial environment persisted",
            "The first environment was lost or replaced",
        ),
        (
            "shell/local-supports",
            "localSupports",
            "Support queries matched injected names locally",
            "Support queries sent traffic or returned an incorrect answer",
        ),
    ] {
        evidence.record(
            id,
            if absent {
                skip("The shell domain is absent in this variant")
            } else {
                browser(&observations, field, ok, error)
            },
        );
    }
    let first = ctx.bind(&ProbeSpec::new("first", ["shell", "storage"]))?;
    let second = ctx.bind(&ProbeSpec::new("second", ["shell", "theme"]))?;
    let trusted = ctx.send("unregistered", &ready).is_empty()
        && ctx
            .send("first", &json!({"type":"shell.init","services":["forged"]}))
            .is_empty();
    let initial = ctx.send("first", &ready);
    let repeated = ctx.send("first", &ready);
    let other = ctx.send("second", &ready);
    let scoped = if absent {
        initial.is_empty()
            && other.is_empty()
            && first.environment.domains == ["storage"]
            && second.environment.domains == ["theme"]
    } else {
        observations
            .as_ref()
            .is_none_or(|o| o["shellProjected"] == true)
            && correct_snapshot(&initial, "first", &first)
            && correct_snapshot(&other, "second", &second)
            && first.environment.domains == ["shell", "storage"]
            && second.environment.domains == ["shell", "theme"]
    };
    evidence.record(
        "shell/once-per-lifecycle",
        assess(
            repeated.is_empty()
                && initial.len() == usize::from(!absent)
                && other.len() == initial.len(),
            "Ready delivered the expected number of environments",
            "Ready delivered an extra or missing initialization",
        ),
    );
    evidence.record(
        "shell/source-trust",
        assess(
            trusted && scoped,
            "Unregistered and applet-originated init attempts had no effect",
            "An untrusted source affected shell initialization",
        ),
    );
    evidence.record(
        "shell/environment-scope",
        assess(
            scoped,
            "Each endpoint received only its own immutable environment",
            "An endpoint received another document's domains, services or environment",
        ),
    );
    Ok(evidence)
}
