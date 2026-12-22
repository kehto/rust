use super::approval::scoped_runtime;
use super::media_browser::{Audio, resources};
use kehto_runtime::{Runtime, SessionEntry};
use kehto_services::*;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn reader(
    resource: ResourceService,
    open: impl FnMut(MediaOutput) -> MediaOpenResult + Send + 'static,
) -> (Runtime, MediaHandle, mpsc::Receiver<ResourceTask>) {
    let (schedule, tasks) = mpsc::channel();
    let mut options = BrowserMediaPlaybackOptions::new(resource, open);
    options.stream = true;
    options.executor = Some(Box::new(move |task| schedule.send(task).unwrap()));
    let service = create_media_service(MediaServiceOptions {
        max_sessions_per_window: 1,
        playback: Some(Box::new(create_browser_media_playback(options))),
        ..Default::default()
    });
    let handle = service.handle();
    let mut runtime = scoped_runtime(&["media", "resource"], true);
    runtime.register_service("media", service);
    (runtime, handle, tasks)
}

fn request(id: &str, live: bool) -> Value {
    let path = if live { "stream" } else { "video" };
    json!({
        "type":"media.session.create",
        "owner":"shell","id":id,"live":live,
        "source":{"url":format!("https://radio.example/{path}")}
    })
}

#[test]
fn workers_resolve_streams_and_the_host_loop_owns_the_decoder() {
    let ui = thread::current().id();
    let (mut runtime, handle, tasks) = reader(resources(), move |mut input| {
        assert_eq!(thread::current().id(), ui);
        assert!(input.live);
        let mut bytes = vec![];
        input.source.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, [0xff, 0xfb, 0x90, 0x64, 0]);
        Ok(Some(Box::new(Audio(input.signal))))
    });
    assert!(
        runtime
            .handle_message("editor", &request("dropped", false))
            .is_empty()
    );
    drop(tasks.try_recv().unwrap());
    let failure = runtime.poll();
    assert_eq!(failure.len(), 1);
    assert_eq!(failure[0].message["id"], "dropped");
    assert!(failure[0].message.get("error").is_some());
    assert!(handle.get_sessions().is_empty());
    assert!(
        runtime
            .handle_message("editor", &request("radio", true))
            .is_empty()
    );
    thread::spawn(tasks.try_recv().unwrap()).join().unwrap();
    assert!(handle.get_sessions().is_empty());
    let responses = runtime.poll();
    assert_eq!(responses[0].message["id"], "radio");
    assert_eq!(responses[0].message["owner"], "shell");
    assert_eq!(responses[3].message["status"], "paused");
    assert_eq!(handle.get_sessions().len(), 1);
    runtime.destroy_window("editor");
    assert!(handle.get_sessions().is_empty());
}

#[test]
fn worker_then_async_decoder_handles_both_a_cancelled_open_and_a_successful_retry() {
    let (send, opened) = mpsc::channel();
    let (mut runtime, handle, tasks) = reader(resources(), move |input| {
        send.send(input).unwrap();
        Ok(None)
    });
    for id in ["exited", "retry"] {
        assert!(
            runtime
                .handle_message("editor", &request(id, false))
                .is_empty()
        );
        thread::spawn(tasks.try_recv().unwrap()).join().unwrap();
        assert!(runtime.poll().is_empty());
        let output = opened.try_recv().unwrap();
        assert_eq!(output.source.mime, "video/mp4");
        if id == "exited" {
            assert!(output.events.exited(None));
            let failure = runtime.poll();
            assert_eq!(failure.len(), 1);
            assert_eq!(failure[0].message["id"], id);
            assert!(failure[0].message.get("error").is_some());
            assert!(output.signal.aborted());
            assert!(!output.events.opened(Ok(Box::new(Audio(output.signal)))));
        } else {
            assert!(output.events.opened(Ok(Box::new(Audio(output.signal)))));
            let accepted = runtime.poll();
            assert_eq!(accepted[0].message["id"], id);
            assert!(output.events.opened(Err("late duplicate".into())));
            assert!(runtime.poll().is_empty());
            assert_eq!(handle.get_sessions().len(), 1);
        }
    }
}

#[test]
fn destroyed_window_cannot_start_a_queued_loader_or_receive_its_result() {
    let resource = create_resource_service(ResourceServiceOptions::new(|_, _| {
        panic!("expired source reached the resolver")
    }));
    let (mut runtime, handle, tasks) = reader(resource, |_| panic!("retired player"));
    runtime.handle_message("editor", &request("before-reload", false));
    let task = tasks.try_recv().unwrap();
    runtime.register_session(SessionEntry::new("editor", "editor", "c".repeat(64)));
    thread::spawn(task).join().unwrap();
    assert!(runtime.poll().is_empty());
    assert!(handle.get_sessions().is_empty());
}

#[test]
fn revocation_during_resolution_does_not_block_teardown_or_invoke_the_player() {
    let (loading, started) = mpsc::channel();
    let resource = create_resource_service(ResourceServiceOptions::new(move |_, init| {
        assert!(!init.cancelled());
        let (resume, released) = mpsc::channel();
        loading.send(resume).unwrap();
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(init.cancelled());
        Ok(ResourceResponse::classified(b"cancelled", "audio/mpeg"))
    }));
    let (mut runtime, handle, tasks) = reader(resource, |_| panic!("revoked player"));
    runtime.handle_message("editor", &request("revoked", false));
    let worker = thread::spawn(tasks.try_recv().unwrap());
    let resume = started.recv_timeout(Duration::from_secs(10)).unwrap();
    let id = SessionEntry::new("editor", "editor", "a".repeat(64)).identity();
    assert!(runtime.revoke(&id, "media:control"));
    resume.send(()).unwrap();
    worker.join().unwrap();
    assert!(runtime.poll().is_empty());
    assert!(handle.get_sessions().is_empty());
}

#[test]
fn a_resolved_source_never_opens_after_service_removal() {
    let (mut runtime, handle, tasks) = reader(resources(), |_| panic!("removed decoder"));
    runtime.handle_message("editor", &request("stale", false));
    thread::spawn(tasks.try_recv().unwrap()).join().unwrap();
    runtime.unregister_service("media");
    assert!(handle.get_sessions().is_empty());
    assert!(
        runtime
            .poll()
            .iter()
            .all(|delivery| delivery.message.get("sessionId").is_none())
    );
}
