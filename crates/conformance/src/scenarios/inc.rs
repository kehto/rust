//! NAP-INC routing across live, independent signed endpoints.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::assess;
use crate::{CollectContext, ProbeManifest, ProbeMessage, ProbeSpec, ScenarioEvidence, skip};

const TOPIC: &str = "napplet:conformance/routing";
const CHECKS: [&str; 4] = [
    "inc/endpoint-identity",
    "inc/sender-exclusion",
    "inc/topic-routing",
    "inc/channel-lifecycle",
];

fn bind(
    ctx: &mut CollectContext<'_>,
    label: &str,
    manifest: ProbeManifest,
) -> Result<String, String> {
    let endpoint = ctx.bind(&ProbeSpec::new(label, ["inc"]).with_manifest(manifest))?;
    endpoint
        .endpoint_id
        .ok_or_else(|| format!("{label} has no INC endpoint identifier"))
}

fn event<'a>(messages: &'a [ProbeMessage], label: &str, kind: &str) -> Option<&'a Value> {
    messages
        .iter()
        .find(|msg| msg.endpoint == label && msg.envelope["type"] == kind)
        .map(|msg| &msg.envelope)
}

fn subscribe(ctx: &mut CollectContext<'_>, name: &str, topic: &str) -> bool {
    let replies = ctx.send(
        name,
        &json!({"type":"inc.subscribe","id":name,"topic":topic}),
    );
    event(&replies, name, "inc.subscribe.result")
        .is_some_and(|v| v["id"] == name && v.get("error").is_none())
}

fn topics(ctx: &mut CollectContext<'_>, source: &str) -> (bool, bool, bool) {
    let mut routed = subscribe(ctx, "sender", TOPIC);
    routed &= subscribe(ctx, "peer", TOPIC);
    routed &= subscribe(ctx, "neighbor", &format!("{TOPIC}/other"));
    let payload = json!({"counter":1, "nested":["value",null,false]});
    let publish = json!({"type":"inc.emit","topic":TOPIC,"sender":"forged","payload":payload});
    let messages = ctx.send("sender", &publish);
    let no_echo = event(&messages, "sender", "inc.event").is_none();
    let source_bound = event(&messages, "peer", "inc.event").is_some_and(|v| v["sender"] == source);
    routed &= messages.len() == 1
        && event(&messages, "peer", "inc.event")
            .is_some_and(|v| v["topic"] == TOPIC && v["payload"] == payload);
    ctx.send("peer", &json!({"type":"inc.unsubscribe","topic":TOPIC}));
    routed &= ctx.send("sender", &publish).is_empty();
    routed &= subscribe(ctx, "temporary", TOPIC);
    ctx.destroy_endpoint("temporary");
    routed &= ctx.send("sender", &publish).is_empty();
    (routed, no_echo, source_bound)
}

fn open(ctx: &mut CollectContext<'_>, peer: &str, source: &str) -> Option<(String, bool)> {
    let request = json!({"type":"inc.channel.open","id":"open","target":peer});
    let messages = ctx.send("sender", &request);
    let accepted = event(&messages, "sender", "inc.channel.open.result")?;
    let notification = event(&messages, "peer", "inc.channel.opened")?;
    let channel = accepted["channelId"].as_str()?;
    (messages.len() == 2
        && !channel.is_empty()
        && accepted["id"] == "open"
        && notification["channelId"] == channel)
        .then(|| {
            (
                channel.to_owned(),
                accepted["peer"] == peer && notification["peer"] == source,
            )
        })
}

fn channels(ctx: &mut CollectContext<'_>, source: &str, peer: &str) -> (bool, bool) {
    let Some((channel, identified)) = open(ctx, peer, source) else {
        return (false, false);
    };
    let list = json!({"type":"inc.channel.list","id":"list"});
    let listed = ctx.send("sender", &list);
    let mut valid = identified
        && event(&listed, "sender", "inc.channel.list.result").is_some_and(|v| {
            v["id"] == "list" && v["channels"] == json!([{"id":channel,"peer":peer}])
        });
    let payload = json!(["hello", 3, {"a":false}]);
    let emit = json!({"type":"inc.channel.emit","channelId":channel,"payload":payload});
    let sent = ctx.send("sender", &emit);
    valid &= sent.len() == 1
        && event(&sent, "peer", "inc.channel.event").is_some_and(|v| {
            v["sender"] == source && v["channelId"] == channel && v["payload"] == payload
        });
    let broadcast = ctx.send(
        "peer",
        &json!({"type":"inc.channel.broadcast","payload":payload}),
    );
    let no_echo = event(&broadcast, "peer", "inc.channel.event").is_none();
    valid &= broadcast.len() == 1
        && event(&broadcast, "sender", "inc.channel.event").is_some_and(|v| {
            v["sender"] == peer && v["channelId"] == channel && v["payload"] == payload
        });
    let close = json!({"type":"inc.channel.close","channelId":channel});
    let notices = ctx.send("peer", &close);
    valid &= notices.len() == 2
        && ["peer", "sender"].iter().all(|name| {
            event(&notices, name, "inc.channel.closed").is_some_and(|v| v["channelId"] == channel)
        });
    valid &= ctx.send("sender", &close).is_empty() && ctx.send("sender", &emit).is_empty();
    let next = open(ctx, peer, source);
    let teardown = ctx.destroy_endpoint("peer");
    valid &= next.as_ref().is_some_and(|(id, correct)| {
        *correct
            && id != &channel
            && teardown.len() == 1
            && event(&teardown, "sender", "inc.channel.closed")
                .is_some_and(|v| v["channelId"] == *id)
    });
    let after = ctx.send("sender", &list);
    valid &= event(&after, "sender", "inc.channel.list.result")
        .is_some_and(|v| v["channels"] == json!([]));
    (valid, no_echo)
}

pub(super) fn collect(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    if !ctx.selected("inc") {
        for id in CHECKS {
            evidence.record(id, skip("INC is unavailable or outside the domain filter"));
        }
        return Ok(evidence);
    }
    let source = bind(ctx, "sender", ProbeManifest::Named)?;
    let peer = bind(ctx, "peer", ProbeManifest::Named)?;
    let neighbor = bind(ctx, "neighbor", ProbeManifest::Root)?;
    let temporary = bind(ctx, "temporary", ProbeManifest::Snapshot)?;
    let (topics_ok, no_echo, source_bound) = topics(ctx, &source);
    let (lifecycle, no_broadcast_echo) = channels(ctx, &source, &peer);
    let replacement = bind(ctx, "peer", ProbeManifest::Named)?;
    let ids = [&source, &peer, &neighbor, &temporary, &replacement];
    let opaque = ids.iter().all(|value| {
        !value.is_empty()
            && ![
                "kehto-conformance",
                "sender",
                "peer",
                "neighbor",
                "temporary",
            ]
            .contains(&value.as_str())
    });
    evidence.record(
        CHECKS[0],
        assess(
            source_bound && opaque && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
            "Named, root, snapshot and replacement endpoints had fresh opaque identifiers",
            "An INC sender was incorrect or an endpoint identifier was empty, predictable or reused",
        ),
    );
    evidence.record(
        CHECKS[1],
        assess(
            no_echo && no_broadcast_echo,
            "Neither emit nor broadcast echoed to its sender",
            "An emitter received its own event or no channel could be opened",
        ),
    );
    evidence.record(
        CHECKS[2],
        assess(
            topics_ok,
            "Exact topics, payload, unsubscribe and destruction behaved correctly",
            "A subscription, recipient or payload differed from the expected route",
        ),
    );
    evidence.record(
        CHECKS[3],
        assess(
            lifecycle,
            "Channel peers, delivery, broadcast, close and teardown matched active endpoints",
            "A channel route, peer, notification or terminal state differed",
        ),
    );
    Ok(evidence)
}
