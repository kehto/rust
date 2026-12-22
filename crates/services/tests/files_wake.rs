//! Native hosts receive a wake hint only after provider work is ready to drain.
use kehto_runtime::{Runtime, RuntimeAdapter, SessionEntry};
use kehto_services::*;
use serde_json::json;
use std::sync::{Arc, mpsc};
use std::thread::{self, ThreadId};

fn host(domain: &str) -> (Runtime, mpsc::Receiver<ThreadId>) {
    let (wake, events) = mpsc::channel();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || wake.send(thread::current().id()).unwrap())),
        ..Default::default()
    });
    runtime.register_session(
        SessionEntry::new("tab", "editor", "a".repeat(64)).with_domains([domain]),
    );
    (runtime, events)
}

fn worker(events: &mpsc::Receiver<ThreadId>, job: impl FnOnce() + Send + 'static) {
    assert!(events.try_recv().is_err());
    let thread = thread::spawn(job);
    let id = thread.thread().id();
    thread.join().unwrap();
    assert_eq!(events.try_recv().unwrap(), id);
}

#[test]
fn resource_workers_notify_success_and_abandonment_but_skip_cancelled_results() {
    let (mut runtime, events) = host("resource");
    let (schedule, tasks) = mpsc::channel::<ResourceTask>();
    let mut options = ResourceServiceOptions::new(|_, _| {
        Ok(ResourceResponse::classified(b"ready", "text/plain"))
    });
    options.executor = Some(Box::new(move |task| schedule.send(task).unwrap()));
    runtime.register_service("resource", create_resource_service(options));
    let bytes =
        |id: &str| json!({"type":"resource.bytes","id":id,"url":"https://example.com/image.png"});
    assert!(runtime.handle_message("tab", &bytes("ok")).is_empty());
    worker(&events, tasks.try_recv().unwrap());
    assert_eq!(runtime.drain_deliveries()[0].message["blob"], "cmVhZHk=");
    // Endpoint reply delivery may also notify the event loop.
    events.try_iter().for_each(drop);
    assert!(
        runtime
            .handle_message("tab", &bytes("abandoned"))
            .is_empty()
    );
    let task = tasks.try_recv().unwrap();
    worker(&events, move || drop(task));
    assert_eq!(
        runtime.drain_deliveries()[0].message["error"],
        "network-error"
    );
    events.try_iter().for_each(drop);
    assert!(
        runtime
            .handle_message("tab", &bytes("cancelled"))
            .is_empty()
    );
    runtime.handle_message("tab", &json!({"type":"resource.cancel","id":"cancelled"}));
    tasks.try_recv().unwrap()();
    assert!(events.try_recv().is_err());
    assert!(runtime.drain_deliveries().is_empty());
}

struct Watch(mpsc::Sender<FsChangeSink>);
impl FsBackend for Watch {
    fn info(&mut self, _: &str) -> FsResult<FsInfo> {
        Ok(FsInfo::default())
    }
    fn watch(
        &mut self,
        _: &str,
        _: &str,
        _: FsWatchOptions,
        sink: FsChangeSink,
    ) -> FsResult<Box<dyn FsBackendWatch>> {
        self.0.send(sink).unwrap();
        Ok(Box::new(|| {}))
    }
}

fn changed(path: &str) -> FsBackendChange {
    FsBackendChange {
        kind: FsChangeKind::Created,
        path: path.into(),
        from_path: None,
    }
}

#[test]
fn watch_wakes_only_for_visible_changes_of_a_live_subscription() {
    let (mut runtime, events) = host("fs");
    let (tx, rx) = mpsc::channel();
    runtime.register_service(
        "fs",
        create_fs_service(FsServiceOptions { backend: Watch(tx) }),
    );
    let message = json!({"type":"fs.watch","id":"watch","path":"/shared"});
    let setup = runtime.handle_message("tab", &message);
    let sink = Arc::new(rx.try_recv().unwrap());
    sink(changed("/hidden/private"));
    let live = sink.clone();
    worker(&events, move || live(changed("/shared/image")));
    let response = runtime.drain_deliveries();
    assert_eq!(
        response[0].message["change"]["watchId"],
        setup[0].message["watchId"]
    );
    runtime.destroy_window("tab");
    sink(changed("/shared/new"));
    assert!(events.try_recv().is_err());
}

struct Progress(mpsc::Sender<UploaderContext>);
impl Uploader for Progress {
    fn upload(
        &mut self,
        _: &UploadRequest,
        context: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        self.0.send(context.clone()).unwrap();
        Ok(UploadResult::new("local", UploadState::Uploading))
    }
}

#[test]
fn an_upload_wakes_once_per_ready_batch_after_releasing_the_progress_lock() {
    let (mut runtime, events) = host("upload");
    let (tx, rx) = mpsc::channel();
    runtime.register_service(
        "upload",
        create_upload_service(UploadServiceOptions::new(Progress(tx))),
    );
    runtime.handle_message(
        "tab",
        &json!({"type":"upload.upload","id":"send","request":{"data":[1,2]}}),
    );
    let ctx = rx.try_recv().unwrap();
    let transfer = ctx.clone();
    worker(&events, move || {
        for sent in 1..=2 {
            let mut status = UploadStatus::new(UploadResult::new("local", UploadState::Uploading));
            status.bytes_sent = Some(sent);
            transfer.on_status(status);
        }
    });
    assert!(events.try_recv().is_err());
    assert_eq!(runtime.drain_deliveries().len(), 2);
    worker(&events, move || {
        ctx.on_status(UploadStatus::new(UploadResult::complete(
            "local",
            "https://example.com/file",
            &[1, 2],
        )))
    });
    let responses = runtime.drain_deliveries();
    assert_eq!(responses[0].message["status"]["status"], "complete");
}
