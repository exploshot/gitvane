use crate::ai_consent::{ADDRESS, MODEL, save_account_service};
use crate::common;

use common::{GITVANE_DATA_DIR, gv_command, isolated_data_dir};
use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::fd::FromRawFd;
use std::process::Stdio;
use std::time::Duration;

const ANSWER_TITLE: &str = "feat: add gadget";
const MODEL_NAME: &str = "stand-in-model";
const STAGED_FILE: &str = "gadget.txt";

fn stand_in_service() -> (String, std::thread::JoinHandle<()>) {
    stand_in_answering(format!("TITLE: {ANSWER_TITLE}"))
}

pub(crate) fn stand_in_answering(content: String) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = format!("http://{}/v1", listener.local_addr().expect("address"));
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
        let answer = serde_json::json!({
            "choices": [{"message": {"content": content}, "finish_reason": "stop"}],
            "model": MODEL_NAME,
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        );
        socket.write_all(response.as_bytes()).expect("response");
    });
    (address, server)
}

pub(crate) fn configure_local_service(repository: &std::path::Path, address: &str) {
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

fn stage_a_change(fixture: &common::Fixture) {
    test_support::write_and_stage(&fixture.repo, STAGED_FILE, "new gadget\n");
}

fn suggest_command(repository: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut arguments = vec!["commit", "--suggest"];
    arguments.extend_from_slice(extra);
    gv_command(repository, arguments)
        .env(GITVANE_DATA_DIR, isolated_data_dir(repository))
        .stdin(Stdio::null())
        .output()
        .expect("gv commit --suggest")
}

#[test]
fn without_a_terminal_only_the_text_is_printed() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    stage_a_change(&fixture);
    let (address, server) = stand_in_service();
    configure_local_service(&fixture.path, &address);

    let output = suggest_command(&fixture.path, &[]);
    server.join().expect("server");

    assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(ANSWER_TITLE), "{stderr}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}

fn publish_head(fixture: &common::Fixture) {
    fixture.repo.remote("origin", "https://example.test/repo").unwrap();
    fixture.repo.reference("refs/remotes/origin/main", fixture.head, true, "fixture").unwrap();
}

#[test]
fn yes_confirms_the_rewrite_but_never_the_suggested_message() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    stage_a_change(&fixture);
    publish_head(&fixture);
    let (address, server) = stand_in_service();
    configure_local_service(&fixture.path, &address);

    let output = suggest_command(&fixture.path, &["--amend", "--yes"]);
    server.join().expect("server");

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success(), "{stderr}");
    for shown in ["already on", "size: ", ANSWER_TITLE, "a person must confirm"] {
        assert!(stderr.contains(shown), "{shown} missing: {stderr}");
    }
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}

#[test]
fn an_unconfirmed_rewrite_or_an_empty_index_is_refused_before_anything_is_sent() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = format!("http://{}/v1", listener.local_addr().expect("address"));
    let published = common::repository();
    stage_a_change(&published);
    publish_head(&published);
    let clean = common::repository();
    for (fixture, extra, reason) in
        [(&published, &["--amend"][..], "already on"), (&clean, &[][..], "index has no changes")]
    {
        common::configure_identity(&fixture.repo);
        configure_local_service(&fixture.path, &address);
        let output = suggest_command(&fixture.path, extra);
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(reason), "{stderr}");
        assert!(!stderr.contains("size: "), "{stderr}");
        assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
    }
    let silent = listener.accept().expect_err("no request was sent");
    assert_eq!(silent.kind(), std::io::ErrorKind::WouldBlock);
}

fn terminal() -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
}

#[test]
fn a_person_in_a_terminal_commits_the_suggested_message() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    stage_a_change(&fixture);
    let (address, server) = stand_in_service();
    configure_local_service(&fixture.path, &address);

    let (mut person, terminal) = terminal();
    person.write_all(b"y\n").expect("answer");
    let status = gv_command(&fixture.path, ["commit", "--suggest"])
        .env(GITVANE_DATA_DIR, isolated_data_dir(&fixture.path))
        .stdin(Stdio::from(terminal.try_clone().expect("terminal")))
        .stdout(Stdio::null())
        .stderr(Stdio::from(terminal))
        .status()
        .expect("gv commit --suggest");
    server.join().expect("server");

    assert!(status.success());
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_ne!(head.id(), fixture.head);
    assert_eq!(head.summary(), Ok(Some(ANSWER_TITLE)));
}

#[test]
fn yes_does_not_approve_the_size_of_a_first_paid_request() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    stage_a_change(&fixture);
    let data = isolated_data_dir(&fixture.path);
    std::fs::create_dir_all(&data).expect("data directory");
    let store = store::open_app_sql_store(&data).expect("store");
    save_account_service(&store);
    drop(store);
    let root = fixture.path.to_str().expect("root");
    let consent = ["ai", "consent", root, "--allow", ADDRESS, "--model", MODEL];
    let (exit, reply) = common::json_command(&data, &consent);
    assert_eq!(exit, 0, "{reply}");

    let output = suggest_command(&fixture.path, &["--yes"]);

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("size: ") && stderr.contains(ADDRESS), "{stderr}");
    assert!(stderr.contains("nothing was sent"), "{stderr}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}

#[test]
fn a_merge_in_progress_is_refused_before_any_network_call() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    stage_a_change(&fixture);
    std::fs::write(fixture.repo.path().join("MERGE_HEAD"), format!("{}\n", fixture.head)).unwrap();
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Merge);

    let output = suggest_command(&fixture.path, &["--yes"]);

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("merge is in progress"), "{stderr}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}

#[test]
fn split_suggest_prints_a_plan_and_commits_nothing() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    stage_a_change(&fixture);
    let (address, server) = stand_in_answering(
        r#"{"commits":[{"subject":"add gadget","blocks":[1]}],"rest":[]}"#.to_owned(),
    );
    configure_local_service(&fixture.path, &address);

    let output = gv_command(&fixture.path, ["split", "--suggest"])
        .env(GITVANE_DATA_DIR, isolated_data_dir(&fixture.path))
        .stdin(Stdio::null())
        .output()
        .expect("gv split --suggest");
    server.join().expect("server");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("\"fingerprint\"") && stdout.contains("add gadget"), "{stdout}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}
