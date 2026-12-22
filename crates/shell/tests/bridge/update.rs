//! A replacement needs its own verified artifact, launch and private port.

use super::support::artifact;
use kehto_shell::{
    PendingUpdate, PendingUpdateAction, Runtime, SessionToken, ShellAdapter, create_shell_bridge,
};
use std::sync::mpsc::channel;

#[test]
fn a_host_update_answer_never_transfers_authority_to_the_replacement() {
    let (changed, notifications) = channel();
    let runtime = Runtime::new(ShellAdapter {
        on_pending_update: Some(Box::new(move |window| {
            changed.send(window.to_owned()).unwrap()
        })),
        ..Default::default()
    });
    let mut host = create_shell_bridge(runtime);
    let original = artifact("theme");
    let candidate = artifact("theme-update");
    assert_eq!(original.catalog_id(), candidate.catalog_id());
    assert_ne!(original.artifact_hash(), candidate.artifact_hash());
    let old = host
        .prepare_napplet("view", &original, ["theme"])
        .unwrap()
        .frame_id;
    assert!(host.accept_hello(old));
    let sessions = host.runtime().session_registry();
    let token: SessionToken = sessions.token("view").unwrap();
    let entry = sessions.get_entry_by_window_id("view").unwrap().clone();
    let (answer, answers) = channel();
    let proposal = || {
        let answer = answer.clone();
        PendingUpdate::new(&entry, candidate.artifact_hash())
            .with_resolver(move |action| answer.send(action).unwrap())
    };
    let first = proposal();
    assert!(!first.resolve(PendingUpdateAction::Accept));
    assert!(host.runtime_mut().set_pending_update(&token, first.clone()));
    assert_eq!(notifications.try_recv().unwrap(), "view");
    let current = proposal();
    assert!(
        host.runtime_mut()
            .set_pending_update(&token, current.clone())
    );
    assert!(!first.resolve(PendingUpdateAction::Accept));
    assert!(current.resolve(PendingUpdateAction::Accept));
    assert!(!current.resolve(PendingUpdateAction::Block));
    assert_eq!(answers.try_recv().unwrap(), PendingUpdateAction::Accept);
    assert!(host.runtime_mut().clear_pending_update(&token));
    assert!(host.is_bound(old));
    assert_eq!(
        host.origin_registry()
            .get_identity(old)
            .unwrap()
            .aggregate_hash,
        original.artifact_hash()
    );
    let stale = proposal();
    assert!(host.runtime_mut().set_pending_update(&token, stale.clone()));
    assert!(host.close_frame(old));
    let new = host
        .prepare_napplet("view", &candidate, ["theme"])
        .unwrap()
        .frame_id;
    assert!(!host.is_bound(new));
    assert!(host.accept_hello(new));
    assert!(!stale.resolve(PendingUpdateAction::Block));
    assert!(!host.runtime_mut().set_pending_update(&token, proposal()));
    assert!(
        host.runtime()
            .session_registry()
            .get_pending_update("view")
            .is_none()
    );
    assert!(answers.try_recv().is_err());
}
