//! Input from NIP-5A PR 2287, expected digest from @kehto/nip 0.8.1.

use kehto_nip::{
    aggregate_tag_value, compute_aggregate_hash, path_entries_from_tags, verify_aggregate,
};

#[test]
fn aggregate_is_order_independent_and_only_covers_path_pairs() {
    let digest = "c2ff582b672a4c689c5e1753528f03dd31b95ec1fdcc3d82d25e7d91e8769638";
    let mut tags = vec![
        vec![
            "path".into(),
            "/index.html".into(),
            "186ea5fd14e88fd1ac49351759e7ab906fa94892002b60bf7f5a428f28ca1c99".into(),
        ],
        vec![
            "path".into(),
            "/favicon.ico".into(),
            "fedcba0987654321fedcba0987654321fedcba0987654321fedcba0987654321".into(),
        ],
        vec!["title".into(), "NIP-5A example".into()],
        vec!["path".into(), "incomplete".into()],
        vec!["x".into(), digest.into()],
    ];
    let mut paths = path_entries_from_tags(&tags);
    assert_eq!(paths.len(), 2);
    assert_eq!(compute_aggregate_hash(&paths), digest);
    paths.reverse();
    assert_eq!(compute_aggregate_hash(&paths), digest);
    assert_eq!(aggregate_tag_value(&tags), None);
    assert!(!verify_aggregate(&tags));
    tags.push(vec!["x".into(), digest.into(), "aggregate".into()]);
    assert_eq!(aggregate_tag_value(&tags), Some(digest));
    assert!(verify_aggregate(&tags));
    tags[1][1].push('x');
    assert!(!verify_aggregate(&tags));
}
