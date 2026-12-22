use kehto_acl::Identity;
use kehto_mocks::{MockOptions, MockService, create_mock_nap_environment};
use kehto_runtime::{Delivery, Runtime, SessionEntry, SessionToken};
use kehto_services::{
    ConfigServiceOptions, IdentityServiceOptions, NotifyServiceOptions, Theme,
    create_config_service, create_identity_service, create_notify_service, create_theme_service,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{trace, verified};

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Step {
    Register {
        register: String,
        artifact: String,
        domains: Vec<String>,
    },
    Unregister {
        unregister: String,
    },
    Policy {
        operation: String,
        capability: String,
    },
    Receive {
        receive: String,
        content: String,
        sent: Vec<Value>,
    },
    Dispatch {
        #[serde(rename = "windowId")]
        window_id: String,
        message: Value,
        sent: Vec<Value>,
    },
}

fn host() -> Runtime {
    let mut runtime = Runtime::default();
    runtime.register_service("theme", create_theme_service(Theme::default()));
    runtime.register_service(
        "identity",
        create_identity_service(IdentityServiceOptions::default()),
    );
    runtime.register_service(
        "config",
        create_config_service(ConfigServiceOptions::default()),
    );
    runtime.register_service(
        "notify",
        create_notify_service(NotifyServiceOptions::default()),
    );
    runtime
}

fn envelopes(
    runtime: &Runtime,
    tokens: &BTreeMap<String, SessionToken>,
    deliveries: Vec<Delivery>,
) -> Vec<Value> {
    deliveries
        .into_iter()
        .map(|delivery| {
            assert!(runtime.is_current(&delivery.token));
            assert_eq!(tokens.get(&delivery.window_id), Some(&delivery.token));
            json!({"windowId":delivery.window_id,"message":delivery.message})
        })
        .collect()
}

fn replay(runtime: &mut Runtime, key: &str, inbox: Option<&MockService>) -> Vec<SessionToken> {
    let steps: Vec<Step> = trace(key);
    let mut tokens = BTreeMap::<String, SessionToken>::new();
    let mut retired = Vec::new();
    let named = verified("named");
    let principal = Identity::new(named.d_tag(), named.artifact_hash());

    for (index, step) in steps.into_iter().enumerate() {
        match step {
            Step::Register {
                register,
                artifact,
                domains,
            } => {
                let app = verified(&artifact);
                let entry = SessionEntry::new(&register, app.d_tag(), app.artifact_hash())
                    .with_instance_id(format!("guid-{register}"))
                    .with_domains(domains)
                    .with_manifest_key(app.catalog_id());
                let token = runtime.register_session(entry);
                assert!(runtime.is_current(&token));
                assert!(tokens.insert(register, token).is_none());
            }
            Step::Unregister { unregister } => {
                runtime.unregister_session(&unregister);
                let token = tokens.remove(&unregister).unwrap();
                assert!(!runtime.is_current(&token));
                retired.push(token);
            }
            Step::Policy {
                operation,
                capability,
            } => match operation.as_str() {
                "grant" => assert!(runtime.grant(&principal, &capability)),
                "revoke" => assert!(runtime.revoke(&principal, &capability)),
                _ => panic!("unexpected policy transition {operation}"),
            },
            Step::Receive {
                receive,
                content,
                sent,
            } => {
                let dm = inbox.expect("the social trace requires a DM receiver");
                dm.receive_dm(&receive, &content, None)
                    .expect("known sender");
                let deliveries = runtime.drain_deliveries();
                let actual = envelopes(runtime, &tokens, deliveries);
                assert_eq!(actual, sent, "{key} step {index} on receipt from {receive}");
            }
            Step::Dispatch {
                window_id,
                message,
                sent,
            } => {
                let deliveries = match tokens.get(&window_id) {
                    Some(token) => runtime.handle_bound_message(token, &message),
                    None => runtime.handle_message(&window_id, &message),
                };
                let actual = envelopes(runtime, &tokens, deliveries);
                assert_eq!(
                    actual, sent,
                    "{key} step {index} from {window_id} with {message}"
                );
            }
        }
    }
    retired
}

#[test]
fn signed_windows_dispatch_through_the_runtime_and_reference_services() {
    let mut runtime = host();
    let retired = replay(&mut runtime, "host", None);

    // Web binds this at the frame boundary. Rust transports retain a token
    // and can prove that a stale sender cannot address its replacement.
    assert_eq!(retired.len(), 1);
    let stale = &retired[0];
    assert!(
        runtime
            .session_registry()
            .token(stale.window_id())
            .is_some()
    );
    let request = json!({"type":"theme.get","id":"stale"});
    assert!(runtime.handle_bound_message(stale, &request).is_empty());
    assert_eq!(runtime.handle_message(stale.window_id(), &request).len(), 1);
}

#[test]
fn public_mutations_cross_services_and_private_subscriptions_expire_on_revocation() {
    let options = MockOptions::default()
        .with_domains(["common", "count", "dm", "identity", "lists", "relay"]);
    let environment = create_mock_nap_environment(options);
    let mut runtime = Runtime::default();
    environment.register(&mut runtime);
    let inbox = environment.get("dm").unwrap();
    let retired = replay(&mut runtime, "social", Some(inbox));
    assert_eq!(retired.len(), 1);
    let state = inbox.mock.state();
    let active = state["subscriptions"].as_object().unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.values().all(|sub| sub["windowId"] == "writer"));
    runtime.destroy();
    assert_eq!(inbox.mock.state()["subscriptions"], json!({}));
}
