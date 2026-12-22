//! Replay references and the immutable object store independently of service routing.

use kehto_mocks::{
    DEFAULT_GIT_IDENTITY, FIXTURES, GIT_OPERATIONS, GitObjectKind, GitObjectStore, GitTreeEntryRaw,
    GitTreeMode, parse_hashtree_ref, seed_distro_notes_repo,
};
use serde_json::{Value, json};

fn vectors() -> Value {
    serde_json::from_str(include_str!("web/objects.json")).unwrap()
}

#[test]
fn web_reference_examples_parse_without_io() {
    for pair in vectors()["references"].as_array().unwrap() {
        let reference = pair[0].as_str().unwrap();
        assert_eq!(json!(parse_hashtree_ref(reference)), pair[1], "{reference}");
    }
}

#[test]
fn reject_traversal_after_decoding_each_component() {
    for path in [
        "..", "%2e.", "a%2fb", "a%5Cb", "a%00b", "a//b", "%ff", "./a",
    ] {
        assert!(parse_hashtree_ref(&format!("htree://alice/photos/{path}")).is_none());
    }
    let valid = &vectors()["references"][8][1];
    let author = valid["identifier"].as_str().unwrap();
    assert!(parse_hashtree_ref(&format!("{author}/assets/../file")).is_none());
}

#[test]
fn rebuild_each_web_object_and_both_reference_histories() {
    let source: Value = serde_json::from_str(include_str!("../src/fixtures/git.json")).unwrap();
    let repo = seed_distro_notes_repo(None);
    assert_eq!(DEFAULT_GIT_IDENTITY, FIXTURES["DEFAULT_GIT_IDENTITY"]);
    assert_eq!(json!(GIT_OPERATIONS), FIXTURES["GIT_OPERATIONS"]);
    assert_eq!(json!(repo.store), source["store"]);
    assert_eq!(json!(repo.refs), source["refs"]);
    assert_eq!(
        repo.store.size(),
        source["store"]["objects"].as_object().unwrap().len()
    );
    assert!(repo.store.is_ancestor(&repo.commits[0], &repo.commits[1]));
    assert!(!repo.store.is_ancestor(&repo.commits[1], &repo.commits[0]));
    let vectors = vectors();
    let custom = seed_distro_notes_repo(vectors["identity"].as_str());
    assert_eq!(json!(custom.commits), vectors["commits"]);
    assert_eq!(json!(custom.refs), vectors["refs"]);
}

#[test]
fn verify_stored_objects_and_preserve_name_bytes() {
    let mut store = GitObjectStore::new();
    let id = store.put(GitObjectKind::Blob, b"Hello\n");
    assert_eq!(id, "e965047ad7c57865823c7d992b1d046ea66edf78");
    assert_eq!(store.put(GitObjectKind::Blob, b"Hello\n"), id);
    assert_eq!(store.size(), 1);
    let mut object = json!(store);
    object["objects"][&id]["body"] = "SGkK".into();
    let changed: GitObjectStore = serde_json::from_value(object.clone()).unwrap();
    assert!(changed.get(&id).is_none());
    object["objects"][&id]["body"] = "bad%".into();
    assert!(serde_json::from_value::<GitObjectStore>(object).is_err());
    let mut tree = Vec::new();
    for mode in [GitTreeMode::Symlink, GitTreeMode::Gitlink] {
        let name = [b'x', 0xff];
        tree.extend(mode.raw());
        tree.push(b' ');
        tree.extend(name);
        tree.push(0);
        tree.extend(hex::decode(&id).unwrap());
        let entries = GitTreeEntryRaw::decode_tree(&tree).unwrap();
        let entry = entries.last().unwrap();
        assert_eq!(entry.mode, mode);
        assert_eq!(entry.name, name);
        assert_eq!(entry.oid, id);
    }
    for body in [b"100644 a/b\0".as_slice(), b"100644 a\0", b"1234 x\0"] {
        assert!(GitTreeEntryRaw::decode_tree(body).is_none());
    }
}
