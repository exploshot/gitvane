use crate::commit_suggest::{configure_local_service, stand_in_answering};
use crate::common;

use common::{GITVANE_DATA_DIR, gv_command, isolated_data_dir};
use std::{net::TcpListener, process::Stdio};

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
    let (address, server) =
        stand_in_answering("this change adds a tracked file for the user".to_owned());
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

    let (address, server) = stand_in_answering("first process explanation".to_owned());
    configure_local_service(&fixture.path, &address);
    let first = explain_command(&fixture.path, &sha, &[]);
    server.join().expect("server");
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));

    let (address, server) = stand_in_answering("second process explanation".to_owned());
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
