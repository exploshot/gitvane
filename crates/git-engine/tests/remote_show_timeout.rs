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

struct NoCredentials;
impl git_engine::CredentialSource for NoCredentials {
    fn credential(
        &self,
        _: &git_engine::CredentialRequest,
    ) -> shared_errors::Result<git_engine::GitCredential> {
        panic!("plaintext transport requested credentials")
    }
}

fn serve_advertisement(
    scheme: &str,
    names: &[&str],
    challenge: bool,
) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("{scheme}://{}/repository.git", listener.local_addr().unwrap());
    let http = scheme == "http";
    let mut body = if http { b"001e# service=git-upload-pack\n0000".to_vec() } else { Vec::new() };
    let mut packet = |line: String| {
        body.extend_from_slice(format!("{:04x}", line.len() + 4).as_bytes());
        body.extend_from_slice(line.as_bytes());
    };
    for (index, name) in names.iter().enumerate() {
        packet(format!(
            "0123456789012345678901234567890123456789 {name}{}\n",
            if index == 0 { "\0symref=HEAD:refs/heads/main" } else { "" }
        ));
    }
    body.extend_from_slice(b"0000");
    let worker = std::thread::spawn(move || {
        let started = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(started.elapsed() < Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        };
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        if http {
            while !request.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
                assert!(request.len() < 8192);
            }
        } else {
            let mut header = [0; 4];
            socket.read_exact(&mut header).unwrap();
            let length = usize::from_str_radix(std::str::from_utf8(&header).unwrap(), 16).unwrap();
            request.resize(length - 4, 0);
            socket.read_exact(&mut request).unwrap();
        }
        assert!(!String::from_utf8_lossy(&request).contains("Authorization:"));
        if challenge {
            socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"fixture\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            return;
        }
        if http {
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        }
        if let Err(error) = socket.write_all(&body) {
            assert!(matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ));
        }
    });
    (url, worker)
}

#[test]
fn remote_show_plaintext_transports_ignore_funny_advertised_names_without_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let mut cases = 0;
    for scheme in ["http", "git"] {
        let (url, worker) = serve_advertisement(
            scheme,
            &["HEAD", "refs/heads/main", "refs/heads/evil\x1b[31m"],
            false,
        );
        repository.remote("origin", &url).unwrap();
        let result = git_engine::show_remote(
            directory.path().to_str().unwrap(),
            "origin",
            &NoCredentials,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            &|| Ok(()),
        )
        .unwrap();
        worker.join().unwrap();
        assert_eq!(result.exit_code, 0, "{result:?}");
        assert!(result.stdout.contains("main"));
        assert!(!result.stdout.contains("evil"));
        assert!(!result.stdout.contains('\x1b'));
        repository.remote_delete("origin").unwrap();
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[test]
fn remote_show_bounds_advertisement_before_formatting() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let names: Vec<_> = (0..100_001).map(|index| format!("refs/heads/b{index}")).collect();
    assert_eq!(names.len(), 100_001);
    let borrowed: Vec<_> = names.iter().map(String::as_str).collect();
    let (url, worker) = serve_advertisement("http", &borrowed, false);
    repository.remote("origin", &url).unwrap();
    let result = git_engine::show_remote(
        directory.path().to_str().unwrap(),
        "origin",
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(result.exit_code, 128);
    assert!(!result.stderr.is_empty());
    worker.join().unwrap();
}

#[test]
fn remote_show_http_authentication_challenge_never_requests_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let (url, worker) = serve_advertisement("http", &[], true);
    repository.remote("origin", &url).unwrap();
    let result = git_engine::show_remote(
        directory.path().to_str().unwrap(),
        "origin",
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    worker.join().unwrap();
    assert_eq!(result.exit_code, 128);
    assert!(!result.stderr.is_empty());
}
