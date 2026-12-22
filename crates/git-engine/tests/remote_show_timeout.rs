use git2::Repository;
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn stalled_native_connection(cancel_after: Option<Duration>, expected_milliseconds: u64) {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("git://{}/repository.git", listener.local_addr().unwrap());
    repository.remote("origin", &url).unwrap();
    let (connected, connection) = mpsc::channel();
    let server = std::thread::spawn(move || connected.send(listener.accept().unwrap().0).unwrap());
    let path = directory.path().to_str().unwrap().to_owned();
    let (completed, outcome) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let started = Instant::now();
        completed
            .send(git_engine::show_remote(
                &path,
                "origin",
                &git_engine::MissingCredentialSource,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &|| {
                    if cancel_after.is_some_and(|budget| started.elapsed() >= budget) {
                        return Err(shared_errors::Error::GitSubprocessTimeout {
                            operation: "remote_show",
                            timeout_milliseconds: expected_milliseconds,
                        });
                    }
                    Ok(())
                },
            ))
            .unwrap();
    });
    let socket = connection.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        outcome.recv_timeout(Duration::from_secs(35)).unwrap(),
        Err(shared_errors::Error::GitSubprocessTimeout {
            operation: "remote_show",
            timeout_milliseconds
        }) if timeout_milliseconds == expected_milliseconds
    ));
    drop(socket);
    reader.join().unwrap();
    server.join().unwrap();
}

#[test]
fn remote_show_cancels_a_stalled_native_connection() {
    stalled_native_connection(Some(Duration::from_millis(100)), 100);
}

#[test]
fn remote_show_times_out_a_stalled_native_connection() {
    stalled_native_connection(None, 30_000);
}
