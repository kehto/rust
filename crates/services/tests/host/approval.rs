//! Expected strings from web approval-failure.test.ts, cce65053.

use kehto_runtime::ApprovalFailure::*;
use kehto_services::{LegacyWarning, approval_failure, is_approval_denial, permissions_enabled};
use std::sync::{Arc, Mutex};

#[test]
fn separates_denials_from_host_capacity_and_availability() {
    for (status, wire, denied) in [
        (Denied, "policy denied", true),
        (Cancelled, "policy denied", true),
        (Capacity, "approval capacity reached", false),
        (Busy, "approval busy", false),
        (Unavailable, "approval unavailable", false),
    ] {
        assert_eq!(approval_failure(status, "policy denied"), wire);
        assert_eq!(is_approval_denial(status), denied);
    }
    assert!(!permissions_enabled(None));
}

#[test]
fn diagnostics_are_scoped_to_the_owner_and_silent_until_use() {
    const MESSAGE: &str = "[FW-NOTIFY-LEGACY-001] Attach RuntimeAdapter.permissions for approved notification effects. Warning once per service instance.";
    let calls = Arc::new(Mutex::new(Vec::new()));
    for index in 0..2 {
        let sink = calls.clone();
        let mut warning = LegacyWarning::new().with_sink(move |line| {
            sink.lock().unwrap().push(line.to_owned());
        });
        assert_eq!(calls.lock().unwrap().len(), index);
        warning.warn_once(MESSAGE);
        warning.warn_once(MESSAGE);
    }
    assert_eq!(*calls.lock().unwrap(), [MESSAGE, MESSAGE]);
    LegacyWarning::default().warn_once(MESSAGE);
}
