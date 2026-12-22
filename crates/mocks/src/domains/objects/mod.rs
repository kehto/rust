//! In-memory object stores for NAP-GIT and NAP-HASHTREE.

mod git;
mod hashtree;
pub(crate) use hashtree::advance_clock;
mod refs;
use crate::{MockOptions, MockRouteContext};
pub use git::*;
pub use refs::*;
use serde_json::Value;

pub(crate) fn initial(domain: &str, state: &mut Value, options: &MockOptions) {
    if domain == "git" {
        git::initial(state, options);
    } else {
        hashtree::initial(state);
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route.starts_with("git.") {
        git::handle(c, state);
    } else {
        hashtree::handle(c, state);
    }
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str) {
    if domain == "git" {
        state["handles"]
            .as_object_mut()
            .expect("Git handle registry")
            .retain(|_, owner| owner["windowId"] != window);
    } else {
        hashtree::destroy(state, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MockRoute, MockServiceDefinition, define_mock_service, domains, linux_distros};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn registry_changes_alone_do_not_enable_object_access_or_publication() {
        for domain in ["git", "hashtree"] {
            let unknown = format!("{domain}.unknown");
            let options = MockOptions::default();
            let routes = &crate::find_mock_domain(domain).unwrap().routes;
            let handlers = routes
                .iter()
                .chain([&unknown])
                .map(|name| (name.clone(), handle as MockRoute))
                .collect();
            let service = define_mock_service(
                MockServiceDefinition {
                    domain: domain.into(),
                    version: "1.0.0".into(),
                    initial_state: domains::initial(domain, &options),
                    routes: handlers,
                    capabilities: BTreeMap::new(),
                    pushes: BTreeMap::new(),
                    ..Default::default()
                },
                options,
            );
            // Every registered operation has a correlated response shape.
            // A missing ID cannot authorize even a syntactically valid open.
            for route in routes {
                assert!(
                    service
                        .dispatch("client", &json!({"type":route}))
                        .is_empty()
                );
                let replies = service.dispatch("client", &json!({"type":route,"id":"check"}));
                assert_eq!(replies.len(), 1, "{route}");
                assert_eq!(replies[0]["id"], "check");
                assert_eq!(replies[0]["type"], format!("{route}.result"));
                assert_ne!(replies[0]["result"]["error"], "unsupported");
                assert_ne!(replies[0]["error"]["code"], "unsupported");
                if domain == "git" {
                    for extra in [
                        json!({"unexpected":true}),
                        json!({"request":{"unexpected":true}}),
                        json!({"request":{}}),
                    ] {
                        let mut message = extra;
                        message["type"] = route.clone().into();
                        message["id"] = "check".into();
                        let result = service.dispatch("client", &message);
                        assert_eq!(result[0]["error"]["code"], "invalid-request");
                    }
                }
            }
            let request = if domain == "git" {
                let open = service.dispatch("client", &json!({"type":"git.open","id":"open"}));
                let [base, head] = seed_distro_notes_repo(None).commits;
                json!({"type":unknown, "id":"p","repository":open[0]["result"]["repository"],"request":{
                    "remote":"remote-1","target":"refs/heads/main","base":base,"head":head,
                    "title":"Review","description":""}})
            } else {
                json!({"type":unknown,"id":"r","ref":linux_distros()[0]["sha256"]})
            };
            let before = service.mock.state();
            let replies = service.dispatch("client", &request);
            let error = if domain == "git" {
                &replies[0]["error"]["code"]
            } else {
                &replies[0]["result"]["error"]
            };
            assert_eq!(error, "unsupported");
            assert!(replies[0]["result"].get("blob").is_none());
            assert_eq!(service.mock.state(), before);
        }
    }
}
