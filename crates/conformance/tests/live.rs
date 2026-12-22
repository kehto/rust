//! Exercise the report server through its public embedding API.

use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Write},
    net::TcpStream,
    path::Path,
    process::Command,
    sync::mpsc,
    time::{Duration, SystemTime},
};

use kehto_conformance::cli::*;

const WAIT: Duration = Duration::from_secs(10);

fn connect(url: &str) -> BufReader<TcpStream> {
    let address = url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let mut connection = TcpStream::connect(address).unwrap();
    connection.set_read_timeout(Some(WAIT)).unwrap();
    write!(
        connection,
        "GET /events HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reader = BufReader::new(connection);
    until(&mut reader, ": connected");
    reader
}

fn until(reader: &mut BufReader<TcpStream>, expected: &str) {
    let mut line = String::new();
    loop {
        assert!(
            reader.read_line(&mut line).unwrap() > 0,
            "expected {expected}"
        );
        if line.contains(expected) {
            return;
        }
        line.clear();
    }
}

#[test]
fn host_callbacks_address_one_stream_and_count_a_rebuild_once() {
    let path = std::env::temp_dir().join(format!("kehto-ui-observe-{}", std::process::id()));
    let watched = fs::File::create(&path).unwrap();
    let (notify, logs) = mpsc::channel();
    let (connected, clients) = mpsc::channel();
    let (closed, cleanups) = mpsc::channel();
    let settings = LiveUiOptions {
        debounce_ms: Some(25),
        log: Some(Box::new(move |line| notify.send(line.to_owned()).unwrap())),
        events: Some(Box::new(move |client| {
            connected.send(client).unwrap();
            let tx = closed.clone();
            Some(Box::new(move || tx.send(()).unwrap()))
        })),
    };
    let options = ConformanceCliOptions {
        open: false,
        ..Default::default()
    };
    let mut ui = start_live_ui_with(&path, &options, settings).unwrap();
    assert!(logs.recv_timeout(WAIT).unwrap().ends_with(&ui.url));
    assert_eq!(ui.reruns(), 0);
    let mut first = connect(&ui.url);
    let one = clients.recv_timeout(WAIT).unwrap();
    let mut second = connect(&ui.url);
    let two = clients.recv_timeout(WAIT).unwrap();
    one.write("event: first\ndata: 1\n\n").unwrap();
    until(&mut first, "event: first");
    one.end().unwrap();
    cleanups.recv_timeout(WAIT).unwrap();
    watched
        .set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        logs.recv_timeout(WAIT).unwrap(),
        "Executable changed. Rerun 1"
    );
    until(&mut second, "event: rerun");
    assert_eq!(ui.reruns(), 1);
    assert!(ui.close().unwrap().success());
    cleanups.recv_timeout(WAIT).unwrap();
    assert!(cleanups.try_recv().is_err());
    assert_eq!(two.end().unwrap_err().kind(), ErrorKind::BrokenPipe);
    drop(watched);
    fs::remove_file(path).unwrap();
}

#[test]
fn observer_termination_runs_disconnect_cleanup_even_without_a_close_notice() {
    let mut command = Command::new("node");
    command.args([
        "--eval",
        r#"
        require('node:readline').createInterface({input:process.stdin}).once('line',()=>{
          console.log('ready loopback')
          console.log('diagnostic text')
          console.log(JSON.stringify({event:'connected', client:3}))
        })
    "#,
    ]);
    let (sender, completed) = mpsc::channel();
    let config = LiveUiOptions {
        events: Some(Box::new(move |_| {
            let sender = sender.clone();
            Some(Box::new(move || sender.send(()).unwrap()))
        })),
        ..Default::default()
    };
    let mut service = start_harness_server_with(
        &mut command,
        Path::new("kehto"),
        &Default::default(),
        config,
    )
    .unwrap();
    assert!(service.close().unwrap().success());
    completed.recv_timeout(WAIT).unwrap();
}

#[test]
fn observer_panics_are_reported_on_shutdown_after_the_process_exits() {
    let options = ConformanceCliOptions {
        open: false,
        ..Default::default()
    };
    let settings = LiveUiOptions {
        log: Some(Box::new(|_| panic!("observer failed"))),
        ..Default::default()
    };
    let mut ui = start_live_ui_with(Path::new("kehto"), &options, settings).unwrap();
    assert_eq!(ui.close().unwrap_err().to_string(), "UI observer panicked");
    assert!(ui.try_wait().unwrap().is_some());
}
