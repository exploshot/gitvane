use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use git2::Repository;
use shared_errors::Error;

use super::perform_fetch;

const OPERATION: &str = "subtree_fetch_test";
const BUDGET: Duration = Duration::from_millis(700);
const ACCEPT_BUDGET: Duration = Duration::from_secs(4);
const HTTP_REQUEST_LIMIT: usize = 16_384;
const SECRET_HEADER: &str = "Authorization: Bearer subtree-secret";

fn server(
    response: Option<&'static [u8]>,
) -> (String, mpsc::Receiver<bool>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + ACCEPT_BUDGET;
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        tx.send(false).unwrap();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        };
        socket.set_read_timeout(Some(ACCEPT_BUDGET)).unwrap();
        let mut request = Vec::new();
        let mut byte = [0; 1];
        while !request.ends_with(b"\r\n\r\n") {
            assert_eq!(socket.read(&mut byte).unwrap(), 1);
            request.extend_from_slice(&byte);
            assert!(request.len() < HTTP_REQUEST_LIMIT);
        }
        assert!(request.starts_with(b"GET "));
        if let Some(response) = response {
            socket.write_all(response).unwrap();
        }
        let closed = match socket.read(&mut byte) {
            Ok(0) => true,
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => true,
            _ => false,
        };
        tx.send(closed).unwrap();
    });
    (format!("http://{address}/repository.git"), rx, worker)
}

fn fetch(
    repo: &Repository,
    url: &str,
    configured: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<git2::Oid, Error> {
    perform_fetch(OPERATION, "vendor/source", repo, url, "main", configured, checkpoint)
}

fn assert_clean(repo: &Repository) {
    let references = repo.references().unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert!(references.len() >= 1);
    assert!(
        !references
            .iter()
            .any(|reference| reference.name().unwrap().starts_with("refs/gitvane/subtree-fetch/"))
    );
    assert!(!repo.path().join("FETCH_HEAD").exists());
}

fn repository(path: &std::path::Path) -> Repository {
    let repo = Repository::init_bare(path).unwrap();
    let tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.test").unwrap();
    repo.commit(Some("refs/heads/population"), &signature, &signature, "population", &tree, &[])
        .unwrap();
    drop(tree);
    repo
}

#[test]
fn stalled_http_checks_total_deadline_and_closes_socket() {
    let (url, closed, worker) = server(None);
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let started = Instant::now();
    let checkpoint = crate::scan_checkpoint::with_deadline(&|| Ok(()), BUDGET, OPERATION);
    let error = fetch(&repo, &url, false, &checkpoint).unwrap_err();
    assert!(matches!(error, Error::OperationTimedOut { operation: OPERATION, .. }));
    assert!(started.elapsed() < ACCEPT_BUDGET);
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
    assert_clean(&repo);
}

#[test]
fn stalled_http_observes_cancellation_without_transfer_progress() {
    let (url, closed, worker) = server(None);
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let started = Instant::now();
    let error = fetch(&repo, &url, false, &|| {
        if started.elapsed() >= BUDGET {
            Err(Error::Validation { reason: "cancelled".into() })
        } else {
            Ok(())
        }
    })
    .unwrap_err();
    assert!(matches!(error, Error::Validation { reason } if reason == "cancelled"));
    assert!(started.elapsed() < ACCEPT_BUDGET);
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
    assert_clean(&repo);
}

#[test]
fn anonymous_authentication_refusal_never_prompts_or_echoes_server_text() {
    let (url, closed, worker) = server(Some(b"HTTP/1.1 401 subtree-secret\r\nWWW-Authenticate: Basic realm=\"subtree-secret\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let error = fetch(&repo, &url, false, &|| Ok(())).unwrap_err();
    assert!(matches!(error, Error::Git { .. }));
    assert!(error.to_string().contains("authentication required"));
    assert!(!error.to_string().contains("subtree-secret"));
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
    assert_clean(&repo);
}

#[test]
fn protocol_userinfo_and_url_rewrites_are_refused_before_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let urls = [
        format!("http://user:subtree-secret@{address}/repo"),
        format!("ssh://{address}/repo"),
        format!("ext::git {address}"),
        format!("ftp://{address}/repo"),
    ];
    assert_eq!(urls.len(), 4);
    for url in urls {
        let error = fetch(&repo, &url, false, &|| Ok(())).unwrap_err();
        assert!(!error.to_string().contains("subtree-secret"));
    }
    let url = format!("http://{address}/original");
    repo.config()
        .unwrap()
        .set_str(&format!("url.http://{address}/rewritten.insteadOf"), &url)
        .unwrap();
    assert!(fetch(&repo, &url, false, &|| Ok(())).is_err());
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert_clean(&repo);
}

#[test]
fn configured_headers_stay_in_memory_and_do_not_follow_cross_host_redirects() {
    const TRACE_CHILD: &str = "GITVANE_SUBTREE_TRACE_CHILD";
    if std::env::var_os(TRACE_CHILD).is_none() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_link = temporary.path().join("linked-tmp");
        let temporary_target = temporary.path().join("real-tmp");
        std::fs::create_dir(&temporary_target).unwrap();
        std::os::unix::fs::symlink(&temporary_target, &temporary_link).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "subtrees::mutation::fetch_tests::configured_headers_stay_in_memory_and_do_not_follow_cross_host_redirects", "--nocapture"])
            .env(TRACE_CHILD, "1")
            .env("TMPDIR", &temporary_link)
            .env("http_proxy", "http://127.0.0.1:1")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env("all_proxy", "http://127.0.0.1:1")
            .env("no_proxy", "")
            .env("NO_PROXY", "")
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed;"));
        return;
    }
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    static LEAKED: AtomicBool = AtomicBool::new(false);
    static TRACES: AtomicUsize = AtomicUsize::new(0);
    git2::trace_set(git2::TraceLevel::Trace, |_, message| {
        TRACES.fetch_add(1, Ordering::SeqCst);
        if message.windows(b"subtree-secret".len()).any(|window| window == b"subtree-secret") {
            LEAKED.store(true, Ordering::SeqCst);
        }
    })
    .unwrap();
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/safe.git", listener.local_addr().unwrap());
    let destination =
        format!("http://localhost:{}/subtree-secret", target.local_addr().unwrap().port());
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    repo.config().unwrap().set_str(&format!("http.{url}.extraHeader"), SECRET_HEADER).unwrap();
    let config = std::fs::canonicalize(repo.path().join("config")).unwrap();
    let config_before = std::fs::read(&config).unwrap();
    let worker = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let started = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && started.elapsed() < ACCEPT_BUDGET =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                other => panic!("missing request: {other:?}"),
            }
        };
        socket.set_read_timeout(Some(ACCEPT_BUDGET)).unwrap();
        let mut request = Vec::new();
        let mut byte = [0; 1];
        while !request.ends_with(b"\r\n\r\n") {
            assert_eq!(socket.read(&mut byte).unwrap(), 1);
            request.extend_from_slice(&byte);
            assert!(request.len() < HTTP_REQUEST_LIMIT);
        }
        fn files(path: &std::path::Path, config: &std::path::Path, inspected: &mut usize) {
            for entry in std::fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    files(&entry.path(), config, inspected);
                } else if entry.path() != config {
                    *inspected += 1;
                    assert!(
                        !std::fs::read(entry.path())
                            .unwrap()
                            .windows(b"subtree-secret".len())
                            .any(|window| window == b"subtree-secret")
                    );
                }
            }
        }
        let mut inspected = 0;
        let temporary = std::env::var_os("TMPDIR").unwrap();
        let temporary = std::fs::canonicalize(temporary).unwrap();
        assert!(config.starts_with(&temporary));
        files(&temporary, &config, &mut inspected);
        assert!(inspected >= 3);
        socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {destination}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        String::from_utf8(request).unwrap()
    });
    let error = fetch(&repo, &url, false, &|| Ok(())).unwrap_err();
    let request = worker.join().unwrap();
    assert!(request.contains(SECRET_HEADER));
    assert!(!error.to_string().contains("subtree-secret"));
    assert!(
        matches!(target.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert_eq!(std::fs::read(repo.path().join("config")).unwrap(), config_before);
    assert!(TRACES.load(Ordering::SeqCst) > 0);
    assert!(!LEAKED.load(Ordering::SeqCst));
    assert_clean(&repo);
}

#[test]
fn git_protocol_fetch_imports_exact_tree_and_removes_scratch_ref() {
    use std::os::fd::OwnedFd;
    use std::process::{Command, Stdio};
    let source = tempfile::tempdir().unwrap();
    let upstream = Repository::init_bare(source.path()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.test").unwrap();
    let blob = upstream.blob(b"network content\n").unwrap();
    let mut builder = upstream.treebuilder(None).unwrap();
    builder.insert("from-network.txt", blob, 0o100644).unwrap();
    let oid = builder.write().unwrap();
    let tree = upstream.find_tree(oid).unwrap();
    upstream
        .commit(Some("refs/heads/main"), &signature, &signature, "network root", &tree, &[])
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let source_path = source.path().to_path_buf();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + ACCEPT_BUDGET;
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                other => panic!("no fetch request: {other:?}"),
            }
        };
        socket.set_read_timeout(Some(ACCEPT_BUDGET)).unwrap();
        let mut header = [0u8; 4];
        socket.read_exact(&mut header).unwrap();
        let length = usize::from_str_radix(std::str::from_utf8(&header).unwrap(), 16).unwrap();
        assert!((4..4096).contains(&length));
        let mut request = vec![0; length - 4];
        socket.read_exact(&mut request).unwrap();
        assert!(request.starts_with(b"git-upload-pack "));
        let input: OwnedFd = socket.try_clone().unwrap().into();
        let output: OwnedFd = socket.into();
        let mut child = Command::new("git")
            .args(["upload-pack", "--strict"])
            .arg(source_path)
            .stdin(Stdio::from(input))
            .stdout(Stdio::from(output))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
    });
    let destination = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(destination.path()).unwrap();
    let oid = fetch(&repo, &format!("git://{address}/repo"), false, &|| Ok(())).unwrap();
    worker.join().unwrap();
    let commit = repo.find_commit(oid).unwrap();
    let tree = commit.tree().unwrap();
    let entry = tree.get_name("from-network.txt").unwrap();
    assert_eq!(repo.find_blob(entry.id()).unwrap().content(), b"network content\n");
    assert_eq!(tree.len(), 1);
    assert_eq!(repo.references().unwrap().count(), 0);
    assert!(!repo.path().join("FETCH_HEAD").exists());
}

#[test]
fn proxy_authentication_and_url_scoped_proxy_are_used_without_server_credentials() {
    for scoped in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("http://user:subtree-secret@{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let repo = repository(directory.path());
        let oid = repo.refname_to_id("refs/heads/population").unwrap();
        let url = "http://gitvane.invalid/repository.git";
        if scoped {
            repo.config().unwrap().set_str("http.proxy", "http://127.0.0.1:1").unwrap();
            repo.config().unwrap().set_str(&format!("http.{url}.proxy"), &proxy).unwrap();
        } else {
            repo.config().unwrap().set_str("http.proxy", &proxy).unwrap();
        }
        let worker = std::thread::spawn(move || {
            let mut requests = Vec::new();
            let started = Instant::now();
            while requests.len() < 2 {
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && started.elapsed() < ACCEPT_BUDGET =>
                        {
                            std::thread::sleep(Duration::from_millis(10))
                        }
                        other => panic!("missing proxy request: {other:?}"),
                    }
                };
                socket.set_read_timeout(Some(ACCEPT_BUDGET)).unwrap();
                let mut request = Vec::new();
                let mut byte = [0; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    assert_eq!(socket.read(&mut byte).unwrap(), 1);
                    request.extend_from_slice(&byte);
                    assert!(request.len() < HTTP_REQUEST_LIMIT);
                }
                if requests.is_empty() {
                    socket.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"proxy\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    let mut body = b"001e# service=git-upload-pack\n0000".to_vec();
                    let reference = format!("{oid} refs/heads/main\0ofs-delta\n");
                    body.extend(format!("{:04x}", reference.len() + 4).as_bytes());
                    body.extend(reference.as_bytes());
                    body.extend(b"0000");
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).unwrap();
                    socket.write_all(&body).unwrap();
                }
                requests.push(String::from_utf8(request).unwrap());
            }
            requests
        });
        let result = fetch(&repo, url, false, &|| Ok(()));
        let requests = worker.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].contains("Proxy-Authorization: Basic dXNlcjpzdWJ0cmVlLXNlY3JldA=="));
        assert!(!requests.iter().any(|request| {
            request.to_ascii_lowercase().lines().any(|line| line.starts_with("authorization:"))
        }));
        assert_eq!(result.unwrap(), oid);
        assert_clean(&repo);
    }
}

#[test]
fn headers_obey_scope_admission_path_boundary_and_empty_reset() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let mut config = repo.config().unwrap();
    config.set_str("http.extraHeader", SECRET_HEADER).unwrap();
    config.set_str("http.http://safe.invalid/repo.extraHeader", "X-Scoped: yes").unwrap();
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "http://safe.invalid/repo/sub", false).unwrap(),
        vec!["X-Scoped: yes"]
    );
    assert!(
        super::fetch_headers(OPERATION, &repo, "http://safe.invalid/repository", false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "http://hostile.invalid/repo", true).unwrap(),
        vec![SECRET_HEADER]
    );
    config.set_str("http.http://safe.invalid/repo.extraHeader", "").unwrap();
    assert!(
        super::fetch_headers(OPERATION, &repo, "http://safe.invalid/repo/sub", true)
            .unwrap()
            .is_empty()
    );
    config.set_str("http.http://safe.invalid/repo.extraHeader", "X-Invalid: a\r\nb").unwrap();
    assert!(super::fetch_headers(OPERATION, &repo, "http://safe.invalid/repo/sub", true).is_err());
}

#[test]
fn trickled_http_headers_do_not_restart_the_total_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/repo.git", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let worker = std::thread::spawn(move || {
        let started = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && started.elapsed() < ACCEPT_BUDGET =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                other => panic!("missing trickle connection: {other:?}"),
            }
        };
        socket.set_read_timeout(Some(ACCEPT_BUDGET)).unwrap();
        socket.set_write_timeout(Some(ACCEPT_BUDGET)).unwrap();
        let mut request = Vec::new();
        let mut byte = [0; 1];
        while !request.ends_with(b"\r\n\r\n") {
            assert_eq!(socket.read(&mut byte).unwrap(), 1);
            request.extend_from_slice(&byte);
            assert!(request.len() < HTTP_REQUEST_LIMIT);
        }
        let mut sent = 0;
        for byte in
            b"HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\n"
        {
            if socket.write_all(&[*byte]).is_err() {
                break;
            }
            sent += 1;
            std::thread::sleep(Duration::from_millis(40));
            assert!(started.elapsed() < ACCEPT_BUDGET);
        }
        sent
    });
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let started = Instant::now();
    let checkpoint = crate::scan_checkpoint::with_deadline(&|| Ok(()), BUDGET, OPERATION);
    let error = fetch(&repo, &url, false, &checkpoint).unwrap_err();
    assert!(matches!(error, Error::OperationTimedOut { operation: OPERATION, .. }));
    assert!(started.elapsed() < ACCEPT_BUDGET);
    assert!(worker.join().unwrap() > 1);
    assert_clean(&repo);
}

#[test]
fn a_specific_reset_blocks_a_later_weaker_token() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    std::fs::write(repo.path().join("config"), "[http \"https://h/pub/\"]\nextraHeader =\n[http \"https://h/\"]\nextraHeader = Authorization: subtree-secret\n").unwrap();
    assert!(super::fetch_headers(OPERATION, &repo, "https://h/pub/x", false).unwrap().is_empty());
}

#[test]
fn a_local_reset_matches_a_global_token_with_an_implied_trailing_slash() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let global = directory.path().join("global-config");
    std::fs::write(
        &global,
        "[http \"https://h/pub/\"]\nextraHeader = Authorization: subtree-secret\n",
    )
    .unwrap();
    let mut config = git2::Config::new().unwrap();
    config.add_file(&global, git2::ConfigLevel::Global, false).unwrap();
    repo.set_config(&config).unwrap();
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "https://h/pub/x", false).unwrap(),
        ["Authorization: subtree-secret"]
    );
    let local = repo.path().join("config");
    std::fs::write(&local, "[http \"https://h/pub\"]\nextraHeader =\n").unwrap();
    config.add_file(&local, git2::ConfigLevel::Local, false).unwrap();
    repo.set_config(&config).unwrap();
    assert!(super::fetch_headers(OPERATION, &repo, "https://h/pub/x", false).unwrap().is_empty());
}

#[test]
fn wildcard_resets_respect_host_labels_path_user_and_port() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let mut config = repo.config().unwrap();
    config.set_str("http.extraHeader", SECRET_HEADER).unwrap();
    config.set_str("http.https://alice@*.example.test:443/pub/.extraHeader", "").unwrap();
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "https://alice@a.example.test/pub/x", true).unwrap(),
        Vec::<String>::new()
    );
    for destination in [
        "https://alice@a.b.example.test/pub/x",
        "https://alice@example.test/pub/x",
        "https://alice@a.example.test/other",
        "https://bob@a.example.test/pub/x",
        "https://alice@a.example.test:444/pub/x",
    ] {
        assert_eq!(
            super::fetch_headers(OPERATION, &repo, destination, true).unwrap(),
            [SECRET_HEADER]
        );
    }
    config.set_str("http.https://alice@alpha.example.test/.extraHeader", SECRET_HEADER).unwrap();
    config.set_str("http.https://alice@*.example.test:443/pub/.extraHeader", "").unwrap();
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "https://alice@alpha.example.test/pub/x", true)
            .unwrap(),
        [SECRET_HEADER]
    );
}

#[test]
fn a_specific_token_blocks_a_later_weaker_token() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let mut config = repo.config().unwrap();
    config.set_str("http.https://h/pub/.extraHeader", "Authorization: specific").unwrap();
    config.set_str("http.https://h/.extraHeader", SECRET_HEADER).unwrap();
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "https://h/pub/x", false).unwrap(),
        ["Authorization: specific"]
    );
}

#[test]
fn matching_user_beats_equal_path_without_user() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    let mut config = repo.config().unwrap();
    config.set_str("http.https://alice@h/pub/.extraHeader", "X-User: alice").unwrap();
    config.set_str("http.https://h/pub/.extraHeader", SECRET_HEADER).unwrap();
    assert_eq!(
        super::fetch_headers(OPERATION, &repo, "https://alice@h/pub/x", false).unwrap(),
        ["X-User: alice"]
    );
}

#[test]
fn malformed_and_forbidden_headers_never_echo_secrets() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    for header in [
        "subtree-secret",
        ": subtree-secret",
        "X: subtree-secret\r\nInjected: yes",
        "User-Agent: subtree-secret",
        "Host: subtree-secret",
        "Accept: subtree-secret",
        "Content-Type: subtree-secret",
        "Transfer-Encoding: subtree-secret",
        "Content-Length: subtree-secret",
        "H: subtree-secret",
    ] {
        repo.config().unwrap().set_str("http.extraHeader", header).unwrap();
        let error = fetch(&repo, "http://127.0.0.1:1/repo", true, &|| Ok(())).unwrap_err();
        assert!(matches!(&error, Error::Git { detail, .. } if detail == super::FETCH_FAILED));
        assert!(!error.to_string().contains("subtree-secret"));
    }
    let error = super::fetch_error(
        OPERATION,
        git2::Error::from_str(
            "certificate failure Authorization: Bearer subtree-secret; token subtree-secret; http://username:password@host/repo",
        ),
        &[SECRET_HEADER],
    );
    let message = error.to_string();
    assert!(message.contains("certificate failure"));
    for secret in [SECRET_HEADER, "Bearer subtree-secret", "subtree-secret", "username", "password"]
    {
        assert!(!message.contains(secret));
    }
}

#[test]
fn https_proxy_connect_omits_origin_extra_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let worker = std::thread::spawn(move || {
        let started = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && started.elapsed() < ACCEPT_BUDGET =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                other => panic!("missing CONNECT: {other:?}"),
            }
        };
        socket.set_read_timeout(Some(ACCEPT_BUDGET)).unwrap();
        let mut request = Vec::new();
        let mut byte = [0; 1];
        while !request.ends_with(b"\r\n\r\n") {
            assert_eq!(socket.read(&mut byte).unwrap(), 1);
            request.extend_from_slice(&byte);
            assert!(request.len() < HTTP_REQUEST_LIMIT);
        }
        socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        String::from_utf8(request).unwrap()
    });
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    repo.config().unwrap().set_str("http.proxy", &proxy).unwrap();
    repo.config()
        .unwrap()
        .set_str("http.https://gitvane.invalid/.extraHeader", SECRET_HEADER)
        .unwrap();
    let error = fetch(&repo, "https://gitvane.invalid/repo", false, &|| Ok(())).unwrap_err();
    let request = worker.join().unwrap();
    assert!(request.starts_with("CONNECT gitvane.invalid:443 "));
    assert!(request.lines().count() >= 2);
    assert!(!request.contains(SECRET_HEADER));
    assert!(!request.contains("subtree-secret"));
    assert!(!error.to_string().contains("subtree-secret"));
    assert_clean(&repo);
}

#[cfg(unix)]
mod dns {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const HOST: &[u8] = b"gitvane-cancel-dns.invalid";
    static ENTERED: AtomicBool = AtomicBool::new(false);
    static RELEASED: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicBool = AtomicBool::new(false);

    #[unsafe(export_name = "getaddrinfo")]
    unsafe extern "C" fn controlled_getaddrinfo(
        node: *const libc::c_char,
        service: *const libc::c_char,
        hints: *const libc::addrinfo,
        result: *mut *mut libc::addrinfo,
    ) -> libc::c_int {
        if !node.is_null() && unsafe { std::ffi::CStr::from_ptr(node) }.to_bytes() == HOST {
            ENTERED.store(true, Ordering::SeqCst);
            let started = Instant::now();
            while !RELEASED.load(Ordering::SeqCst) && started.elapsed() < ACCEPT_BUDGET * 2 {
                std::thread::sleep(Duration::from_millis(10));
            }
            DONE.store(true, Ordering::SeqCst);
            return libc::EAI_NONAME;
        }
        let address = unsafe { libc::dlsym(libc::RTLD_NEXT, c"getaddrinfo".as_ptr()) };
        assert!(!address.is_null());
        let resolve: unsafe extern "C" fn(
            *const libc::c_char,
            *const libc::c_char,
            *const libc::addrinfo,
            *mut *mut libc::addrinfo,
        ) -> libc::c_int = unsafe { std::mem::transmute(address) };
        unsafe { resolve(node, service, hints, result) }
    }

    #[test]
    fn cancellation_interrupts_an_active_dns_lookup() {
        let directory = tempfile::tempdir().unwrap();
        let repo = repository(directory.path());
        let started = Instant::now();
        let error = fetch(&repo, "http://gitvane-cancel-dns.invalid/repo", false, &|| {
            if ENTERED.load(Ordering::SeqCst) {
                Err(Error::Validation { reason: "DNS cancelled".into() })
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        let elapsed = started.elapsed();
        let pending = !DONE.load(Ordering::SeqCst);
        RELEASED.store(true, Ordering::SeqCst);
        assert!(ENTERED.load(Ordering::SeqCst));
        assert!(pending);
        assert!(elapsed < ACCEPT_BUDGET);
        assert!(matches!(error, Error::Validation { reason } if reason == "DNS cancelled"));
        let cleanup = Instant::now();
        while !DONE.load(Ordering::SeqCst) && cleanup.elapsed() < ACCEPT_BUDGET {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(DONE.load(Ordering::SeqCst));
        assert_clean(&repo);
    }
}

#[test]
fn equal_scope_header_resets_obey_configuration_order() {
    let directory = tempfile::tempdir().unwrap();
    let repo = repository(directory.path());
    for (entries, expected) in [
        ("extraHeader = X-Order: first\nextraHeader =\n", vec![]),
        ("extraHeader =\nextraHeader = X-Order: first\n", vec!["X-Order: first"]),
        (
            "extraHeader = X-Order: first\nextraHeader = X-Order: second\n",
            vec!["X-Order: first", "X-Order: second"],
        ),
    ] {
        std::fs::write(repo.path().join("config"), format!("[http \"https://h/pub/\"]\n{entries}"))
            .unwrap();
        assert_eq!(
            super::fetch_headers(OPERATION, &repo, "https://h/pub/x", true).unwrap(),
            expected
        );
    }
}
