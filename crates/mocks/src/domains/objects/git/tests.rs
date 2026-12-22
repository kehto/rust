//! Simulate damaged host storage. A caller cannot inject these records on the wire.

use super::*;
use crate::{MockService, create_mock_git_service};

fn open() -> MockService {
    let service = create_mock_git_service(MockOptions::default());
    service.dispatch("client", &json!({"type":"git.open","id":"open"}));
    service
}

fn expect_integrity(service: &MockService, mut query: Value) {
    query["repository"] = "repo-1".into();
    query["id"] = "check".into();
    let result = service.dispatch("client", &query);
    assert_eq!(result[0]["error"], json!({"code":"integrity"}));
    assert!(result[0].get("result").is_none());
}

#[test]
fn damaged_records_are_never_returned_as_git_bytes() {
    let service = open();
    let oid = service.mock.state()["refs"]["refs/heads/main"]
        .as_str()
        .unwrap()
        .to_owned();
    for body in ["%%%", "SGkK"] {
        service.mock.lock().data["store"]["objects"][&oid]["body"] = body.into();
        expect_integrity(
            &service,
            json!({"type":"git.read","oid":oid,"offset":0,"length":2}),
        );
    }
}

#[test]
fn reject_invalid_tree_bodies_missing_descendants_and_malformed_tags() {
    let service = open();
    let mut store = seed_distro_notes_repo(None).store;
    let tag = store.put(GitObjectKind::Tag, b"malformed");
    let tree = store.put(GitObjectKind::Tree, b"missing mode");
    let missing = store.tree(vec![GitTreeEntryRaw {
        name: b"notes".to_vec(),
        mode: GitTreeMode::Tree,
        oid: "a".repeat(40),
    }]);
    let parents =
        [&tree, &missing].map(|root| store.commit(root, None, DEFAULT_GIT_IDENTITY, "corrupt"));
    service.mock.lock().data["store"] = json!(store);
    for oid in [tag, tree] {
        expect_integrity(&service, json!({"type":"git.get","oid":oid}));
    }
    for parent in parents {
        expect_integrity(
            &service,
            json!({"type":"git.createCommit","request":{
                "parent":parent,"message":"Edit","changes":[{"action":"delete","path":"YQ=="}]
            }}),
        );
    }
}
