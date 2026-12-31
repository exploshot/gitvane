use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::microvm::backend::{GuestLayerDisk, VmStream};
use agents::microvm::preview_services::{
    PreviewServiceBoard, PreviewServiceLine, PreviewServicesLaunch, PreviewServicesProgress,
    start_preview_services,
};

fn shown(board: &mut PreviewServiceBoard, frame: serde_json::Value) -> String {
    let lines = board.apply(frame.to_string().as_bytes()).expect("frame");
    lines
        .into_iter()
        .map(|line| match line {
            PreviewServiceLine::Status(line) => line,
            PreviewServiceLine::Output(bytes) => String::from_utf8(bytes).expect("text"),
        })
        .collect()
}

#[test]
fn services_are_ready_only_when_every_one_is_and_a_failed_one_is_named() {
    let names = ["db", "seed"].map(str::to_owned);
    let mut board = PreviewServiceBoard::new(&names);
    assert_eq!(
        shown(&mut board, serde_json::json!({"service": "db", "log": "one\ntw"})),
        "[db] one\n[db] tw"
    );
    assert_eq!(
        shown(&mut board, serde_json::json!({"service": "seed", "log": "x\n"})),
        "\n[seed] x\n"
    );
    shown(&mut board, serde_json::json!({"service": "seed", "state": "completed"}));
    assert_eq!(board.progress(), PreviewServicesProgress::Waiting);
    assert_eq!(
        shown(&mut board, serde_json::json!({"service": "db", "state": "ready", "seconds": 2.0})),
        "gitvane: service db is ready after 2.0 s\n"
    );
    assert_eq!(board.progress(), PreviewServicesProgress::Ready);
    assert_eq!(
        shown(
            &mut board,
            serde_json::json!({"service": "db", "state": "failed", "code": 137, "memory": true})
        ),
        "gitvane: service db failed with exit code 137, it ran out of memory\n"
    );
    assert_eq!(board.progress(), PreviewServicesProgress::Failed("db".to_owned()));
    assert!(board.apply(br#"{"service":"other","state":"ready"}"#).is_err());
    assert!(board.apply(b"not json").is_err());
}

fn read_message(stream: &mut UnixStream) -> Vec<u8> {
    let mut length = [0_u8; 4];
    stream.read_exact(&mut length).expect("length");
    let mut message = vec![0_u8; u32::from_be_bytes(length) as usize];
    stream.read_exact(&mut message).expect("message");
    message
}

fn send_message(stream: &mut UnixStream, message: &[u8]) {
    let length = u32::try_from(message.len()).expect("size").to_be_bytes();
    stream.write_all(&[&length[..], message].concat()).expect("send");
}

#[test]
fn the_disk_is_held_still_only_while_the_state_is_kept() {
    let (host, mut guest) = UnixStream::pair().expect("pair");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::clone(&seen);
    let supervisor = std::thread::spawn(move || {
        read_message(&mut guest);
        send_message(&mut guest, br#"{"service":"db","state":"ready","seconds":1.0}"#);
        for state in ["running", "ready"].repeat(64) {
            let change = serde_json::json!({"service": "db", "state": state, "seconds": 1.0});
            send_message(&mut guest, change.to_string().as_bytes());
        }
        let freeze = read_message(&mut guest);
        asked.lock().expect("asked").push(freeze);
        send_message(&mut guest, br#"{"state":"frozen"}"#);
        let thaw = read_message(&mut guest);
        asked.lock().expect("asked").push(thaw);
    });
    let services = PreviewServicesLaunch {
        disk: GuestLayerDisk::new("user".to_owned(), PathBuf::from("/unused"), [0; 32], 1),
        plan: b"{}".to_vec(),
        names: vec!["db".to_owned()],
        directory: ".".to_owned(),
        ports: Vec::new(),
        state: None,
        script: None,
    };
    let host = Mutex::new(Some(host));
    let connect = || -> shared_errors::Result<Box<dyn VmStream>> {
        let stream = host.lock().expect("host").take().expect("one connection");
        Ok(Box::new(stream))
    };
    let watch = start_preview_services(&connect, &services, Arc::new(|_| {}), &|| false, &|| {})
        .expect("services");
    watch
        .while_frozen(&|| false, || {
            assert_eq!(seen.lock().expect("asked").len(), 1);
            Ok(())
        })
        .expect("kept");
    supervisor.join().expect("supervisor");
    let seen = seen.lock().expect("asked");
    assert_eq!(seen[0], br#"{"action":"freeze"}"#);
    assert_eq!(seen[1], br#"{"action":"thaw"}"#);
}

#[test]
fn with_a_start_script_only_the_services_it_asked_for_are_awaited() {
    let (host, mut guest) = UnixStream::pair().expect("pair");
    let (ask, asked) = std::sync::mpsc::channel();
    let supervisor = std::thread::spawn(move || {
        read_message(&mut guest);
        send_message(&mut guest, br#"{"state":"listening"}"#);
        asked.recv().expect("script");
        send_message(&mut guest, br#"{"service":"db","state":"running"}"#);
        send_message(&mut guest, br#"{"service":"db","state":"failed","code":1}"#);
        guest
    });
    let services = PreviewServicesLaunch {
        disk: GuestLayerDisk::new("user".to_owned(), PathBuf::from("/unused"), [0; 32], 1),
        plan: b"{}".to_vec(),
        names: ["db", "unused"].map(str::to_owned).to_vec(),
        directory: ".".to_owned(),
        ports: Vec::new(),
        state: None,
        script: Some("start.sh".to_owned()),
    };
    let host = Mutex::new(Some(host));
    let connect = || -> shared_errors::Result<Box<dyn VmStream>> {
        let stream = host.lock().expect("host").take().expect("one connection");
        Ok(Box::new(stream))
    };
    let (failed, shown) = std::sync::mpsc::channel();
    let lines = move |line: PreviewServiceLine| {
        if let PreviewServiceLine::Status(line) = line
            && line.contains("failed")
        {
            failed.send(()).ok();
        }
    };
    let watch = start_preview_services(&connect, &services, Arc::new(lines), &|| false, &|| {})
        .expect("listening");
    ask.send(()).expect("run the script");
    let connection = supervisor.join().expect("supervisor");
    shown.recv_timeout(Duration::from_secs(10)).expect("failure line");
    let settled = loop {
        let settled = watch.settle(&services.names, &|| false, &|| {});
        if settled.is_err() {
            break settled;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(matches!(
        settled,
        Err(shared_errors::Error::PreviewServiceFailed { service }) if service == "db"
    ));
    drop(connection);
}
