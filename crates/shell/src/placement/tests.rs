use super::failure::Observers;
use kehto_runtime::Runtime;
use std::sync::{Arc, mpsc};

#[test]
fn an_already_captured_failure_reporter_cannot_retain_a_disconnected_host() {
    let (report, failures) = mpsc::channel();
    let mut runtime = Runtime::default();
    let first = Observers::new(&mut runtime, None, None);
    first.service_failed("theme", "startup failed");
    first.close();

    let owner = Observers::new(
        &mut runtime,
        None,
        Some(Arc::new(move |failure| report.send(failure).unwrap())),
    );
    // A replacement host can use the same service name. An old failure
    // belongs to neither its callback nor the previous warning path.
    first.service_failed("theme", "detached worker stopped");
    assert_eq!(failures.try_recv(), Err(mpsc::TryRecvError::Empty));
    owner.service_failed("theme", "startup failed");
    assert_eq!(failures.try_recv().unwrap().name, "theme");

    // Shutdown may race a reporter already removed from the monitor's lock.
    // Pin that exact order without depending on the scheduler.
    let pending = owner.clone();
    owner.close();
    pending.service_failed("relay", "late");
    assert_eq!(failures.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}
