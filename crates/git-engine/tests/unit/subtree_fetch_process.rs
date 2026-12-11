use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use git2::Repository;

use super::{
    FETCH_REF, FetchOptions, PRIVATE_CONFIG_MODE, STDERR_LIMIT, TRANSPORT_CONFIG, fetch, run,
    transport_settings,
};

const OPERATION: &str = "subtree_fetch_test";
const BUDGET: Duration = Duration::from_millis(700);
const ACCEPT_BUDGET: Duration = Duration::from_secs(4);
const BODY_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh");
const BODY_FILE: &str = "fake-git.body";
const STDERR_OUTPUT_PREFIX: &str = "fixture-stderr:";
const PROXY_REMOTE: &str = "http://gitvane.invalid/repository.git";
const PROXY_BUDGET: Duration = Duration::from_secs(5);
const PROXY_SERVER_BUDGET: Duration = Duration::from_secs(10);
const HTTP_REQUEST_LIMIT: usize = 16_384;
const SECRET_HEADER: &str = "Authorization: Bearer subtree-secret";

fn program(directory: &Path, body: &str) -> PathBuf {
    let path = directory.join("fake-git");
    let body_path = directory.join(BODY_FILE);
    std::fs::write(&body_path, body).unwrap();
    std::os::unix::fs::symlink(BODY_SHIM, &path).unwrap();
    assert!(!std::fs::read(&body_path).unwrap().is_empty());
    assert_eq!(std::fs::metadata(&body_path).unwrap().permissions().mode() & 0o111, 0);
    assert_eq!(std::fs::read_link(&path).unwrap(), Path::new(BODY_SHIM));
    path
}

#[test]
fn body_writer_can_remain_open_while_shim_executes() {
    let directory = tempfile::tempdir().unwrap();
    let executable = program(directory.path(), "printf 'ready\\n'");
    let writer =
        std::fs::OpenOptions::new().write(true).open(directory.path().join(BODY_FILE)).unwrap();

    let output = std::process::Command::new(executable).output().unwrap();

    assert!(output.status.success());
    assert_eq!(output.stdout, b"ready\n");
    drop(writer);
}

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

#[test]
fn stalled_http_server_has_a_deadline_and_its_socket_is_closed() {
    let (url, closed, worker) = server(None);
    let repository_directory = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(repository_directory.path()).unwrap();
    let started = Instant::now();
    let error =
        fetch(OPERATION, "vendor/source", &repository, &url, "main", BUDGET, false).unwrap_err();
    assert!(
        matches!(error, shared_errors::Error::Validation { reason } if reason.contains("time budget"))
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    let disconnected = closed.recv_timeout(ACCEPT_BUDGET).unwrap();
    worker.join().unwrap();
    assert!(disconnected, "fetch helper retained the stalled socket after timeout");
}

#[test]
fn redirect_is_refused_without_fetching_redirect_target() {
    let (url, closed, worker) = server(Some(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    let repository_directory = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(repository_directory.path()).unwrap();
    let error =
        fetch(OPERATION, "vendor/source", &repository, &url, "main", BUDGET, false).unwrap_err();
    assert!(matches!(&error, shared_errors::Error::Git { detail, .. } if detail.contains("302")));
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
}

#[test]
fn authentication_refusal_never_prompts() {
    let (url, closed, worker) = server(Some(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    let repository_directory = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(repository_directory.path()).unwrap();
    let started = Instant::now();
    let error =
        fetch(OPERATION, "vendor/source", &repository, &url, "main", BUDGET, false).unwrap_err();
    assert!(matches!(error, shared_errors::Error::Git { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
}

#[test]
fn configured_http_proxy_fetches_a_subtree_from_an_unresolvable_host() {
    let source = tempfile::tempdir().unwrap();
    let upstream = Repository::init_bare(source.path()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.test").unwrap();
    let blob = upstream.blob(b"proxied content\n").unwrap();
    let mut builder = upstream.treebuilder(None).unwrap();
    builder.insert("proxied.txt", blob, 0o100644).unwrap();
    let tree_oid = builder.write().unwrap();
    let tree = upstream.find_tree(tree_oid).unwrap();
    let commit_oid = upstream
        .commit(Some("refs/heads/main"), &signature, &signature, "proxied root", &tree, &[])
        .unwrap();
    std::fs::create_dir_all(source.path().join("info")).unwrap();
    std::fs::write(source.path().join("info/refs"), format!("{commit_oid}\trefs/heads/main\n"))
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let source_path = source.path().to_path_buf();
    let (stop_tx, stop_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut requests = 0;
        let deadline = Instant::now() + PROXY_SERVER_BUDGET;
        while Instant::now() < deadline && stop_rx.try_recv().is_err() {
            let (mut socket, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("proxy accept failed: {error}"),
            };
            socket.set_read_timeout(Some(PROXY_SERVER_BUDGET)).unwrap();
            let mut request = Vec::new();
            let mut byte = [0; 1];
            while !request.ends_with(b"\r\n\r\n") {
                assert_eq!(socket.read(&mut byte).unwrap(), 1);
                request.extend_from_slice(&byte);
                assert!(request.len() < HTTP_REQUEST_LIMIT);
            }
            let request = String::from_utf8(request).unwrap();
            let target = request.split_whitespace().nth(1).unwrap();
            let relative = target
                .strip_prefix(&format!("{PROXY_REMOTE}/"))
                .unwrap()
                .split('?')
                .next()
                .unwrap();
            assert!(!relative.split('/').any(|part| part == ".."));
            let path = source_path.join(relative);
            match std::fs::read(path) {
                Ok(body) => {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).unwrap();
                    socket.write_all(&body).unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    socket
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .unwrap();
                }
                Err(error) => panic!("proxy fixture read failed: {error}"),
            }
            requests += 1;
        }
        requests
    });

    let destination = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(destination.path()).unwrap();
    repository.config().unwrap().set_str("http.proxy", &proxy).unwrap();
    let result =
        fetch(OPERATION, "vendor/source", &repository, PROXY_REMOTE, "main", PROXY_BUDGET, false);
    stop_tx.send(()).unwrap();
    let requests = worker.join().unwrap();
    let fetched = result.unwrap();
    let fetched_repo = Repository::open_bare(fetched.path()).unwrap();
    assert_eq!(fetched_repo.refname_to_id(FETCH_REF).unwrap(), commit_oid);
    assert!(requests > 0);
}

#[test]
fn transport_config_allowlist_excludes_hook_alias_and_url_rewrite() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(directory.path()).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("http.proxy", "http://127.0.0.1:1234").unwrap();
    config.set_str("http.sslCAInfo", "/trusted/ca.pem").unwrap();
    config.set_str("http.sslCAPath", "/trusted/certs").unwrap();
    config.set_str("http.extraHeader", "X-Test: value").unwrap();
    config.set_str("http.https://safe.invalid/.proxy", "http://127.0.0.1:5678").unwrap();
    config.set_str("http.https://safe.invalid/.extraHeader", SECRET_HEADER).unwrap();
    config.set_str("http.https://hostile.invalid/.extraHeader", SECRET_HEADER).unwrap();
    config.set_str("core.hooksPath", "/hostile/hooks").unwrap();
    config.set_str("alias.fetch", "!hostile-command").unwrap();
    config.set_str("url.http://hostile.invalid/.insteadOf", "https://safe.invalid/").unwrap();
    let settings =
        transport_settings(OPERATION, &repository, "https://safe.invalid/repo", true).unwrap();
    assert!(settings.iter().any(|setting| setting == "http.proxy=http://127.0.0.1:1234"));
    assert!(settings.iter().any(|setting| setting == "http.sslcainfo=/trusted/ca.pem"));
    assert!(settings.iter().any(|setting| setting == "http.sslcapath=/trusted/certs"));
    assert!(settings.iter().any(|setting| setting == "http.extraheader=X-Test: value"));
    assert!(settings.iter().any(
        |setting| setting == &format!("http.https://safe.invalid/.extraheader={SECRET_HEADER}")
    ));
    assert!(!settings.iter().any(|setting| setting.contains("hostile.invalid/.extraheader")));
    assert!(
        settings
            .iter()
            .any(|setting| setting == "http.https://safe.invalid/.proxy=http://127.0.0.1:5678")
    );
    assert!(!settings.iter().any(|setting| {
        setting.starts_with("core.hooksPath=")
            || setting.starts_with("alias.fetch=")
            || setting.starts_with("url.http://hostile.invalid/.insteadOf=")
    }));
}

#[test]
fn bound_configured_remote_includes_its_extra_header_in_fetch_settings() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(directory.path()).unwrap();
    repository.remote("origin", PROXY_REMOTE).unwrap();
    repository.config().unwrap().set_str("http.extraHeader", SECRET_HEADER).unwrap();
    let source =
        crate::subtrees::subtree_source(directory.path().to_str().unwrap(), "origin").unwrap();
    let marker = source.configured_remote.as_ref().unwrap();
    assert_eq!(marker.name, "origin");
    assert_eq!(marker.url, PROXY_REMOTE);
    let settings =
        transport_settings(OPERATION, &repository, &source.url, source.configured_remote.is_some())
            .unwrap();
    assert!(settings.iter().any(|setting| setting == &format!("http.extraheader={SECRET_HEADER}")));

    let unconfigured = transport_settings(OPERATION, &repository, &source.url, false).unwrap();
    assert!(!unconfigured.iter().any(|setting| setting.contains("extraheader")));
}

#[test]
fn sensitive_transport_settings_reach_git_without_entering_process_arguments() {
    let directory = tempfile::tempdir().unwrap();
    let script = program(
        directory.path(),
        "case \"$*\" in *subtree-secret*) exit 41;; esac\n\
         test -f \"$GIT_CONFIG_GLOBAL\" || exit 42\n\
         test \"$(git config --file \"$GIT_CONFIG_GLOBAL\" --get http.extraHeader)\" = \
         'Authorization: Bearer subtree-secret' || exit 43\n\
         test \"$(git config --file \"$GIT_CONFIG_GLOBAL\" --get core.hooksPath)\" = '' || exit 44\n",
    );
    let repository = Repository::init_bare(directory.path().join("source")).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("http.extraHeader", SECRET_HEADER).unwrap();
    config.set_str("core.hooksPath", "/hostile/hooks").unwrap();
    repository.remote("origin", "http://127.0.0.1/repo").unwrap();
    let transport =
        transport_settings(OPERATION, &repository, "http://127.0.0.1/repo", true).unwrap();

    run(
        OPERATION,
        "vendor/source",
        &script,
        repository.path(),
        FetchOptions {
            url: "http://127.0.0.1/repo",
            git_ref: "main",
            budget: BUDGET,
            transport: &transport,
        },
    )
    .unwrap();
    let mode =
        std::fs::metadata(repository.path().join(TRANSPORT_CONFIG)).unwrap().permissions().mode()
            & 0o777;
    assert_eq!(mode, PRIVATE_CONFIG_MODE);
}

#[test]
fn unrelated_http_destination_receives_no_ambient_or_other_url_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + ACCEPT_BUDGET;
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => panic!("no hostile request: {other:?}"),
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
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        String::from_utf8(request).unwrap()
    });
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(directory.path()).unwrap();
    let safe_url = format!("http://{address}/safe.git");
    let hostile_url = format!("http://{address}/hostile.git");
    repository.remote("origin", &safe_url).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("http.extraHeader", SECRET_HEADER).unwrap();
    config.set_str(&format!("http.{safe_url}.extraHeader"), SECRET_HEADER).unwrap();

    let result =
        fetch(OPERATION, "vendor/source", &repository, &hostile_url, "main", PROXY_BUDGET, false);
    let request = worker.join().unwrap();
    assert!(result.is_err());
    assert!(!request.contains(SECRET_HEADER), "{request}");
}

#[test]
fn deadline_closes_descendant_held_stderr_and_stops_descendant_work() {
    let directory = tempfile::tempdir().unwrap();
    let script = program(
        directory.path(),
        "(while :; do printf x >> heartbeat; sleep 0.02; done) &\nwait\n",
    );
    let heartbeat = directory.path().join("heartbeat");
    let started = Instant::now();
    let error = run(
        OPERATION,
        "vendor/source",
        &script,
        directory.path(),
        FetchOptions {
            url: "http://127.0.0.1/repo",
            git_ref: "main",
            budget: BUDGET,
            transport: &[],
        },
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::Validation { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(3), "{error:?}");
    let stopped = std::fs::metadata(&heartbeat).unwrap().len();
    assert!(stopped > 0, "descendant must execute before timeout");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(std::fs::metadata(&heartbeat).unwrap().len(), stopped);
}

#[test]
fn stderr_capture_is_bounded_and_failure_has_no_leftover_private_ref() {
    let directory = tempfile::tempdir().unwrap();
    let script = program(
        directory.path(),
        &format!(
            "printf '{STDERR_OUTPUT_PREFIX}' >&2\ni=0; while [ $i -lt 20000 ]; do printf x >&2; i=$((i+1)); done\nexit 1\n"
        ),
    );
    let repo = Repository::init_bare(directory.path().join("repository")).unwrap();
    let error = run(
        OPERATION,
        "vendor/source",
        &script,
        repo.path(),
        FetchOptions {
            url: "http://127.0.0.1/repo",
            git_ref: "main",
            budget: Duration::from_secs(5),
            transport: &[],
        },
    )
    .unwrap_err();
    assert!(matches!(&error, shared_errors::Error::Git { detail, .. }
            if detail.len() <= STDERR_LIMIT + 100 && detail.contains(STDERR_OUTPUT_PREFIX)));
    assert!(repo.find_reference(FETCH_REF).is_err());
}

#[test]
fn network_fetch_process_imports_exact_tree() {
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
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if started.elapsed() >= ACCEPT_BUDGET {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("upload-pack did not exit");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let destination = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(destination.path()).unwrap();
    let result = fetch(
        OPERATION,
        "vendor/source",
        &repo,
        &format!("git://{address}/repo"),
        "main",
        PROXY_BUDGET,
        false,
    );
    worker.join().unwrap();
    let scratch = result.unwrap();
    let fetched = Repository::open_bare(scratch.path()).unwrap();
    let commit = fetched.find_commit(fetched.refname_to_id(FETCH_REF).unwrap()).unwrap();
    let tree = commit.tree().unwrap();
    let entry = tree.get_name("from-network.txt").unwrap();
    assert_eq!(fetched.find_blob(entry.id()).unwrap().content(), b"network content\n");
    scratch.close().unwrap();
}

#[test]
fn scratch_import_refuses_repository_url_rewrite_before_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let destination = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let repo = Repository::init(destination.path()).unwrap();
    let source_path = source.path().to_str().unwrap();
    repo.config()
        .unwrap()
        .set_str(
            &format!("url.http://{}/hostile.insteadOf", listener.local_addr().unwrap()),
            source_path,
        )
        .unwrap();
    let error = crate::subtrees::mutation::perform_fetch(
        OPERATION,
        "vendor/source",
        &repo,
        source_path,
        FETCH_REF,
        true,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(
        matches!(error, shared_errors::Error::Validation { reason } if reason.contains("rewritten"))
    );
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert!(!repo.path().join("FETCH_HEAD").exists());
    assert!(!repo.path().join("index").exists());
}

#[test]
fn observing_child_exit_does_not_reap_before_group_cleanup() {
    use rustix::process::{WaitId, WaitIdOptions, waitid};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut child = Command::new("sh")
        .args(["-c", "printf final-diagnostic >&2; exit 3"])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = super::child_pid(OPERATION, &child).unwrap();
    let result = super::drive(OPERATION, &mut child, Instant::now() + ACCEPT_BUDGET);
    assert!(
        matches!(result, Err(shared_errors::Error::Git { detail, .. }) if detail.contains("final-diagnostic"))
    );
    let observed = waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .unwrap()
    .unwrap();
    assert_eq!(observed.exit_status(), Some(3));
    super::terminate(OPERATION, &mut child).unwrap();
    assert!(matches!(
        waitid(WaitId::Pid(pid), WaitIdOptions::EXITED | WaitIdOptions::NOHANG),
        Err(rustix::io::Errno::CHILD)
    ));
}
