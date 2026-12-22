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
    let anchor = ctx.anchor();
    let narrow_grants = anchor.map(|a| a.domain()).into_iter().collect::<Vec<_>>();
    let narrow = ctx.bind(&ProbeSpec::new("optional", narrow_grants.clone()))?;
    let required = ctx.load_probe(
        &ProbeSpec::new("required", Vec::<String>::new())
            .with_manifest(ProbeManifest::RequiresTheme),
    )?;
    let has_theme = ctx
        .advertised
        .domains
        .iter()
        .any(|domain| domain == "theme");
    let spec = if has_theme {
        ProbeSpec::new("granted", ["theme"]).with_manifest(ProbeManifest::RequiresTheme)
    } else {
        ProbeSpec::new("granted", &ctx.advertised.domains)
    };
    let granted = ctx.bind(&spec)?;
    evidence.record("nip5d/artifact-provenance", assess(
        pristine(&narrow) && pristine(&granted),
        "The signed HTML hashes matched and only a CSP and bootstrap insertion preceded author code",
        "The document changed outside the head insertion or the verified digest differed",
    ));
    evidence.record(
        "nip5d/manifest-capabilities",
        assess(
            narrow.environment.domains == narrow_grants
                && (!has_theme || granted.environment.domains == ["theme"])
                && ctx
                    .send(
                        "optional",
                        &if anchor == Some(crate::AnchorDomain::Theme) {
                            crate::AnchorDomain::Storage.request("undeclared")
                        } else {
                            crate::AnchorDomain::Theme.request("undeclared")
                        },
                    )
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
    let optional = if let Some(anchor) = ctx.anchor() {
        let independent = ctx.bind(&ProbeSpec::new("independent", [anchor.domain()]))?;
        assess(
            independent.environment.domains == [anchor.domain()]
                && ctx.send("independent", &ready).is_empty()
                && super::wire::answered(ctx, anchor, "independent", "independent"),
            "An independent domain answered without a shell environment",
            "An endpoint without shell received an environment or could not query its grant",
        )
    } else {
        skip("No independent anchor domain is available")
    };
    evidence.record("shell/optional", optional);
    let absent = ctx.variant.shell == ShellMode::ShellAbsent
        || !ctx.advertised.domains.iter().any(|d| d == "shell");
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
    let mut grants = (!absent).then_some("shell").into_iter().collect::<Vec<_>>();
    let mut other_grants = grants.clone();
    if let Some(anchor) = ctx.anchor() {
        grants.push(anchor.domain());
        if let Some(other) = ctx
            .advertised
            .domains
            .iter()
            .find(|domain| domain.as_str() != anchor.domain() && domain.as_str() != "shell")
        {
            other_grants.push(other);
        }
    }
    let first = ctx.bind(&ProbeSpec::new("first", grants.iter().copied()))?;
    let second = ctx.bind(&ProbeSpec::new("second", other_grants.iter().copied()))?;
    let trusted = super::wire::rogue_ignored(observations.as_ref())
        && observations
            .as_ref()
            .is_none_or(|e| e["windowTrafficIgnored"] == true)
        && ctx.send("unregistered", &ready).is_empty()
        && ctx
            .send("first", &json!({"type":"shell.init","services":["forged"]}))
            .is_empty();
    let initial = ctx.send("first", &ready);
    let repeated = ctx.send("first", &ready);
    let other = ctx.send("second", &ready);
    let scoped = if absent {
        initial.is_empty()
            && other.is_empty()
            && first.environment.domains == grants
            && second.environment.domains == other_grants
    } else {
        observations
            .as_ref()
            .is_none_or(|o| o["shellProjected"] == true)
            && correct_snapshot(&initial, "first", &first)
            && correct_snapshot(&other, "second", &second)
            && first.environment.domains == grants
            && second.environment.domains == other_grants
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
