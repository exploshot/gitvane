use crate::common;

use common::{GITVANE_DATA_DIR, gv_command, isolated_data_dir};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Stdio;
use std::time::Duration;

const MODEL_NAME: &str = "stand-in-model";

fn stand_in_service(answer_text: &str) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = format!("http://{}/v1", listener.local_addr().expect("address"));
    let answer_text = answer_text.to_owned();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("connection");
        socket.set_read_timeout(Some(Duration::from_secs(10))).expect("timeout");
        let mut received = Vec::new();
        loop {
            let mut chunk = [0_u8; 4096];
            let read = socket.read(&mut chunk).expect("request");
            assert!(read > 0, "request ended early");
            received.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8(received.clone()).expect("UTF-8");
            if let Some((_, body)) = text.split_once("\r\n\r\n")
                && serde_json::from_str::<serde_json::Value>(body).is_ok()
            {
                break;
            }
        }
        let escaped = answer_text.replace('"', "\\\"");
        let answer = format!(
            r#"{{"choices":[{{"message":{{"content":"{escaped}"}},"finish_reason":"stop"}}],"model":"{MODEL_NAME}"}}"#
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        );
        socket.write_all(response.as_bytes()).expect("response");
    });
    (address, server)
}

fn configure_local_service(repository: &std::path::Path, address: &str) {
    let output = gv_command(
        repository,
        ["ai", "set", "--service", "local", "--address", address, "--model", MODEL_NAME],
    )
    .env(GITVANE_DATA_DIR, isolated_data_dir(repository))
    .stdin(Stdio::null())
    .output()
    .expect("gv ai set");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn explain_command(
    repository: &std::path::Path,
    revision: &str,
    extra: &[&str],
) -> std::process::Output {
    let mut arguments = vec!["explain", revision];
    arguments.extend_from_slice(extra);
    gv_command(repository, arguments)
        .env(GITVANE_DATA_DIR, isolated_data_dir(repository))
        .stdin(Stdio::null())
        .output()
        .expect("gv explain")
}

#[test]
fn an_answer_is_served_with_a_written_by_note() {
    let fixture = common::repository();
    let sha = fixture.head.to_string();
    let (address, server) = stand_in_service("this change adds a tracked file for the user");
    configure_local_service(&fixture.path, &address);

    let first = explain_command(&fixture.path, &sha, &[]);
    server.join().expect("server");
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    let stdout = String::from_utf8(first.stdout).expect("utf8");
    assert!(stdout.contains("adds a tracked file"), "{stdout}");
    assert!(stdout.contains("written by"), "{stdout}");
}

#[test]
fn gv_never_creates_the_app_cache_file_and_asks_again_next_process() {
    let fixture = common::repository();
    let sha = fixture.head.to_string();
    let data_dir = isolated_data_dir(&fixture.path);

    let (address, server) = stand_in_service("first process explanation");
    configure_local_service(&fixture.path, &address);
    let first = explain_command(&fixture.path, &sha, &[]);
    server.join().expect("server");
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));

    let (address, server) = stand_in_service("second process explanation");
    configure_local_service(&fixture.path, &address);
    let second = explain_command(&fixture.path, &sha, &[]);
    server.join().expect("server");
    assert!(second.status.success(), "{}", String::from_utf8_lossy(&second.stderr));
    let stdout = String::from_utf8(second.stdout).expect("utf8");
    assert!(stdout.contains("second process explanation"), "{stdout}");

    assert!(
        !data_dir.join(store::CACHE_ENGINE_FILE_NAME).is_file(),
        "gv explain must never create the app's cache file"
    );
}

#[test]
fn again_bypasses_the_cache_and_asks_a_second_time() {
    let fixture = common::repository();
    let sha = fixture.head.to_string();
    let (address, server) = stand_in_service("first explanation of the change");
    configure_local_service(&fixture.path, &address);

    let first = explain_command(&fixture.path, &sha, &[]);
    server.join().expect("server");
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));

    let (_address, server) = stand_in_service("second explanation of the change");
    let again = explain_command(&fixture.path, &sha, &["--again"]);
    server.join().expect("server");
    assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stderr));
    let stdout = String::from_utf8(again.stdout).expect("utf8");
    assert!(stdout.contains("second explanation"), "{stdout}");
}

#[test]
fn nothing_to_explain_is_refused_before_any_network_call() {
    let fixture = common::repository();
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = format!("http://{}/v1", listener.local_addr().expect("address"));
    configure_local_service(&fixture.path, &address);

    let same_range = format!("{0}..{0}", fixture.head);
    let output = explain_command(&fixture.path, &same_range, &[]);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("utf8");
    assert!(stderr.contains("nothing to explain"), "{stderr}");

    let silent = listener.accept().expect_err("no request was sent");
    assert_eq!(silent.kind(), std::io::ErrorKind::WouldBlock);
}
