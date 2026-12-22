//! Web replay-window boundaries and NIP-5D silent-drop diagnostics.

use kehto_runtime::{
    KEHTO_UNRECOGNIZED_MESSAGE_TYPE, UNRECOGNIZED_TYPE_WARNING_LIMIT, create_replay_detector,
    create_unrecognized_type_diagnostic,
};
use serde_json::json;

#[test]
fn reservations_survive_the_commit_window_and_failures_can_retry() {
    let mut detector = create_replay_detector();
    let event = |time| json!({"id":"post","created_at":time});
    let duplicate = Err("duplicate: already processed");
    assert_eq!(detector.reserve(&event(70), 100), Ok(()));
    assert_eq!(detector.check(&event(132), 132), duplicate);
    detector.release("post");
    assert_eq!(detector.reserve(&event(142), 132), Ok(()));
    detector.commit("post", 150);
    detector.commit("post", 158);
    detector.release("post");
    assert_eq!(detector.check(&event(180), 180), duplicate);
    assert_eq!(detector.check(&event(181), 181), Ok(()));
    detector.set_window_seconds(1);
    assert_eq!(detector.check(&event(183), 183), Ok(()));
    detector.clear();
    assert_eq!(detector.check(&event(183), 183), Ok(()));
}

#[test]
fn timestamps_take_precedence_over_duplicate_checks() {
    let mut detector = create_replay_detector();
    let event = |time| json!({"id":"post","created_at":time});
    detector.check(&event(100), 100).unwrap();
    assert_eq!(
        detector.check(&event(69), 100),
        Err("invalid: event created_at too old")
    );
    assert_eq!(
        detector.check(&event(111), 100),
        Err("invalid: event created_at in the future")
    );
    assert_eq!(
        detector.check(&json!({}), 100),
        Err("invalid: missing created_at")
    );
    assert_eq!(
        detector.check(&json!({"created_at":100,"id":""}), 100),
        Err("invalid: missing id")
    );
}

#[test]
fn diagnostic_never_echoes_a_payload_or_floods_the_host() {
    let mut ignored = create_unrecognized_type_diagnostic();
    let bad = "storage.clear\nprivate";
    let notice = ignored.report("storage", bad).unwrap();
    assert!(notice.contains(KEHTO_UNRECOGNIZED_MESSAGE_TYPE));
    assert!(!notice.contains("private"));
    assert!(notice.contains("<unprintable>"));
    for label in [
        "",
        "Storage.one",
        "storage",
        "storage.x.",
        "storage.a.b.c.d.e",
        &"x".repeat(65),
    ] {
        assert_eq!(ignored.report("storage", label), None);
    }
    for i in 1..UNRECOGNIZED_TYPE_WARNING_LIMIT {
        let label = format!("storage.v{i}");
        assert!(ignored.report("storage", &label).unwrap().contains(&label));
        assert_eq!(ignored.report("storage", &label), None);
    }
    assert!(
        ignored
            .report("storage", "storage.other")
            .unwrap()
            .contains("Reached 16")
    );
    assert_eq!(ignored.report("storage", "storage.stillMore"), None);
}
