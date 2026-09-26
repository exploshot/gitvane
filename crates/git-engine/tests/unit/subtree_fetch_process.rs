use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use git2::Repository;

use super::{fetch, run, FETCH_REF, STDERR_LIMIT};

const OPERATION: &str = "subtree_fetch_test";
const BUDGET: Duration = Duration::from_millis(700);
const ACCEPT_BUDGET: Duration = Duration::from_secs(4);
const BODY_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh");
const BODY_FILE: &str = "fake-git.body";
const STDERR_OUTPUT_PREFIX: &str = "fixture-stderr:";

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
            assert!(request.len() < 16384);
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
    let started = Instant::now();
    let error = fetch(OPERATION, "vendor/source", &url, "main", BUDGET).unwrap_err();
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
    let error = fetch(OPERATION, "vendor/source", &url, "main", BUDGET).unwrap_err();
    assert!(matches!(&error, shared_errors::Error::Git { detail, .. } if detail.contains("302")));
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
}

#[test]
fn authentication_refusal_never_prompts() {
    let (url, closed, worker) = server(Some(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    let started = Instant::now();
    let error = fetch(OPERATION, "vendor/source", &url, "main", BUDGET).unwrap_err();
    assert!(matches!(error, shared_errors::Error::Git { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(closed.recv_timeout(ACCEPT_BUDGET).unwrap());
    worker.join().unwrap();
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
        "http://127.0.0.1/repo",
        "main",
        BUDGET,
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
    let script = program(directory.path(), &format!(
        "printf '{STDERR_OUTPUT_PREFIX}' >&2\ni=0; while [ $i -lt 20000 ]; do printf x >&2; i=$((i+1)); done\nexit 1\n"
    ));
    let repo = Repository::init_bare(directory.path().join("repository")).unwrap();
    let error = run(
        OPERATION,
        "vendor/source",
        &script,
        repo.path(),
        "http://127.0.0.1/repo",
        "main",
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(matches!(&error, shared_errors::Error::Git { detail, .. }
            if detail.len() <= STDERR_LIMIT + 100 && detail.contains(STDERR_OUTPUT_PREFIX)));
    assert!(repo.find_reference(FETCH_REF).is_err());
}

#[test]
fn network_fetch_imports_exact_tree_and_cleans_private_refs() {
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
    let repo = Repository::init(destination.path()).unwrap();
    repo.config().unwrap().set_str("user.name", "Test").unwrap();
    repo.config().unwrap().set_str("user.email", "test@example.test").unwrap();
    let root = repo.treebuilder(None).unwrap().write().unwrap();
    let root_tree = repo.find_tree(root).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "root", &root_tree, &[]).unwrap();
    let result = crate::add_subtree(
        destination.path().to_str().unwrap(),
        "vendor/source",
        &format!("git://{address}/repo"),
        "main",
        true,
    );
    worker.join().unwrap();
    result.unwrap();
    assert_eq!(
        std::fs::read(destination.path().join("vendor/source/from-network.txt")).unwrap(),
        b"network content\n"
    );
    let all_refs = repo
        .references()
        .unwrap()
        .map(|entry| entry.unwrap().name().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(!all_refs.is_empty());
    assert!(all_refs.iter().all(|name| !name.starts_with("refs/gitvane/subtree-fetch/")));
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
    use rustix::process::{waitid, WaitId, WaitIdOptions};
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
