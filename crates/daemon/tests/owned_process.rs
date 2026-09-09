#![cfg(unix)]
use daemon_binding::{RepositoryOperation, RepositoryResult};
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, RpcResponse, REMOTE_PROTOCOL_VERSION,
};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TOKEN: [u8; 32] = [71; 32];
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const OUTPUT_LIMIT: u64 = 4097;
type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.0.kill();
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(POLL);
        }
    }
}
struct Fixture {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    runtime: PathBuf,
    sha: String,
    config: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = root.join("runtime");
        fs::create_dir(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.join("repository");
        let repo = git2::Repository::init(&path).unwrap();
        fs::write(path.join("tracked.txt"), b"owned daemon fixture\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("tracked.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        assert_eq!(tree.len(), 1);
        let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let sha = repo
            .commit(Some("HEAD"), &signature, &signature, "Populated owner fixture", &tree, &[])
            .unwrap()
            .to_string();
        let config = serde_json::to_vec(&serde_json::json!({"version":1,"repositories":[{"label":"Owned repository","path":path}]})).unwrap();
        fs::write(runtime.join("config.json"), &config).unwrap();
        fs::write(runtime.join("token"), TOKEN).unwrap();
        for name in ["config.json", "token"] {
            fs::set_permissions(runtime.join(name), fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(fs::read_dir(&runtime).unwrap().count(), 2);
        fs::write(root.join("unrelated-artifact"), b"immutable sibling artifact").unwrap();
        Self { _temporary: temporary, root, runtime, sha, config }
    }
    fn spawn(&self, owned: bool) -> Running {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"));
        if owned {
            command.arg("--serve-owned");
        }
        Running(
            command
                .arg(&self.runtime)
                .env_clear()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }
    async fn ready(&self, child: &mut Running) -> Client {
        let stream = tokio::time::timeout(DEADLINE, async {
            loop {
                match UnixStream::connect(self.runtime.join("gitvane.sock")).await {
                    Ok(stream) => break stream,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        ) => {}
                    Err(error) => panic!("unexpected socket error: {error}"),
                }
                assert!(
                    child.0.try_wait().unwrap().is_none(),
                    "daemon exited before authenticated readiness"
                );
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
        let client = tokio::time::timeout(
            DEADLINE,
            Client::connect_private_stream(
                stream,
                &AuthSecret::from_bytes(TOKEN),
                ClientHello {
                    protocol_version: REMOTE_PROTOCOL_VERSION,
                    client_nonce: HandshakeNonce::try_from(
                        "owned-process-nonce-1234567".to_owned(),
                    )
                    .unwrap(),
                    client_version: ProtocolText::try_from("owner-test".to_owned()).unwrap(),
                },
                TransportLimits::default(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(client.repository_grants().repositories.len(), 1);
        assert_eq!(client.repository_grants().repositories[0].label.as_str(), "Owned repository");
        self.read(&client).await;
        let mut modes = Vec::new();
        for (path, mode) in [
            (&self.runtime, 0o700),
            (&self.runtime.join("config.json"), 0o600),
            (&self.runtime.join("token"), 0o600),
            (&self.runtime.join("gitvane.sock"), 0o600),
        ] {
            let metadata = fs::symlink_metadata(path).unwrap();
            assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
            modes.push((metadata.mode() & 0o7777, mode));
        }
        assert_eq!(modes.len(), 4);
        for (actual, expected) in modes {
            assert_eq!(actual, expected);
        }
        client
    }
    async fn read(&self, client: &Client) {
        let response = tokio::time::timeout(
            DEADLINE,
            client.request(
                client.repository_grants().repositories[0].grant_id.clone(),
                ReadOperation::CommitGraph { seed_filter: None }.into(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        match response {
            RpcResponse::Success(success) => match success.result {
                RepositoryResult::Read(ReadResult::CommitGraph(nodes)) => {
                    assert_eq!(nodes.len(), 1);
                    assert_eq!(nodes[0].sha, self.sha);
                }
                other => panic!("unexpected graph result: {other:?}"),
            },
            other => panic!("unexpected graph response: {other:?}"),
        }
    }
    fn preserved_artifact(&self) {
        assert_eq!(
            fs::read(self.root.join("unrelated-artifact")).unwrap(),
            b"immutable sibling artifact"
        );
    }
}
fn signal(child: &Running, signal: rustix::process::Signal) {
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(i32::try_from(child.0.id()).unwrap()).unwrap(),
        signal,
    )
    .unwrap();
}
async fn finish(mut child: Running) -> Output {
    let status = tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child.0.stdout.take().unwrap().take(OUTPUT_LIMIT).read_to_end(&mut stdout).unwrap();
    child.0.stderr.take().unwrap().take(OUTPUT_LIMIT).read_to_end(&mut stderr).unwrap();
    assert!(stdout.len() < OUTPUT_LIMIT as usize);
    assert!(stderr.len() < OUTPUT_LIMIT as usize);
    Output { status, stdout, stderr }
}

#[tokio::test]
async fn owned_daemon_authenticates_reads_then_owner_eof_removes_only_runtime() {
    let fixture = Fixture::new();
    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    assert!(daemon.0.try_wait().unwrap().is_none());
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.is_empty());
    assert!(!fixture.runtime.exists());
    fixture.preserved_artifact();
    drop(client);
}

#[tokio::test]
async fn owner_eof_during_startup_cleans_the_claimed_runtime() {
    let fixture = Fixture::new();
    let mut daemon = fixture.spawn(true);
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.is_empty());
    assert!(!fixture.runtime.exists());
    fixture.preserved_artifact();
}

#[tokio::test]
async fn owned_signals_and_invalid_owner_input_converge_on_cleanup() {
    let mut outcomes = Vec::new();
    for stop in [
        Some(rustix::process::Signal::TERM),
        Some(rustix::process::Signal::INT),
        Some(rustix::process::Signal::HUP),
        None,
    ] {
        let fixture = Fixture::new();
        let mut daemon = fixture.spawn(true);
        let client = fixture.ready(&mut daemon).await;
        if let Some(stop) = stop {
            signal(&daemon, stop);
        } else {
            daemon.0.stdin.as_mut().unwrap().write_all(b"x").unwrap();
        }
        let output = finish(daemon).await;
        assert_eq!(output.status.success(), stop.is_some());
        if stop.is_none() {
            assert!(String::from_utf8_lossy(&output.stderr).contains("owner_unexpected_input"));
        }
        assert!(!fixture.runtime.exists());
        fixture.preserved_artifact();
        outcomes.push(output);
        drop(client);
    }
    assert_eq!(outcomes.len(), 4);
    for output in outcomes {
        assert!(output.stdout.is_empty());
    }
}

#[tokio::test]
async fn exclusive_token_claim_covers_owned_and_standalone_launches() {
    let mut outcomes = Vec::new();
    for (first_owned, second_owned) in [(true, true), (true, false), (false, true), (false, false)]
    {
        let fixture = Fixture::new();
        let mut first = fixture.spawn(first_owned);
        let client = fixture.ready(&mut first).await;
        let second = finish(fixture.spawn(second_owned)).await;
        assert!(!second.status.success());
        assert!(String::from_utf8_lossy(&second.stderr).contains("conflicting state"));
        assert_eq!(fs::read(fixture.runtime.join("token")).unwrap(), TOKEN);
        assert_eq!(fs::read(fixture.runtime.join("config.json")).unwrap(), fixture.config);
        fixture.read(&client).await;
        if first_owned {
            drop(first.0.stdin.take().unwrap());
        } else {
            signal(&first, rustix::process::Signal::TERM);
        }
        let output = finish(first).await;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(!fixture.runtime.join("gitvane.sock").exists());
        if first_owned {
            assert!(!fixture.runtime.exists());
        } else {
            assert_eq!(fs::read_dir(&fixture.runtime).unwrap().count(), 2);
            assert_eq!(fs::read(fixture.runtime.join("token")).unwrap(), TOKEN);
            assert_eq!(fs::read(fixture.runtime.join("config.json")).unwrap(), fixture.config);
        }
        outcomes.push(second.status);
    }
    assert_eq!(outcomes.len(), 4);
}

#[tokio::test]
async fn owned_cleanup_refuses_replaced_files_socket_and_unknown_child() {
    let mut outcomes = Vec::new();
    for kind in ["token", "config.json", "socket", "unknown"] {
        let fixture = Fixture::new();
        let mut daemon = fixture.spawn(true);
        let client = fixture.ready(&mut daemon).await;
        let mut replacement_socket = None;
        let replacement = match kind {
            "token" | "config.json" => {
                let path = fixture.runtime.join(kind);
                fs::rename(&path, fixture.root.join("retained-original")).unwrap();
                fs::write(&path, b"replacement must survive").unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
                path
            }
            "socket" => {
                let path = fixture.runtime.join("gitvane.sock");
                fs::remove_file(&path).unwrap();
                replacement_socket = Some(std::os::unix::net::UnixListener::bind(&path).unwrap());
                path
            }
            "unknown" => {
                let path = fixture.runtime.join("unrelated");
                fs::write(&path, b"unrelated child").unwrap();
                path
            }
            _ => unreachable!(),
        };
        let inode = fs::symlink_metadata(&replacement).unwrap().ino();
        drop(daemon.0.stdin.take().unwrap());
        let output = finish(daemon).await;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unsafe"));
        assert_eq!(fs::symlink_metadata(&replacement).unwrap().ino(), inode);
        assert!(fixture.runtime.join("config.json").exists());
        assert!(fixture.runtime.join("token").exists());
        fixture.preserved_artifact();
        outcomes.push(output.status);
        drop(replacement_socket);
        drop(client);
    }
    assert_eq!(outcomes.len(), 4);
}

#[tokio::test]
async fn owned_startup_failure_after_claim_removes_its_runtime_only() {
    let fixture = Fixture::new();
    let sibling = fixture.root.join("other-runtime");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("token"), b"other session survives").unwrap();
    let config = serde_json::json!({"version":1,"repositories":[{"label":"Invalid repository","path":sibling}]});
    fs::write(fixture.runtime.join("config.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    let output = finish(fixture.spawn(true)).await;
    assert!(!output.status.success());
    assert!(!fixture.runtime.exists());
    assert_eq!(fs::read_dir(&sibling).unwrap().count(), 1);
    assert_eq!(fs::read(sibling.join("token")).unwrap(), b"other session survives");
    fixture.preserved_artifact();
}

#[tokio::test]
async fn owned_unsafe_modes_and_links_refuse_without_claiming_runtime() {
    let mut outcomes = Vec::new();
    for kind in
        ["config-mode", "token-mode", "runtime-mode", "parent-mode", "token-link", "token-hardlink"]
    {
        let fixture = Fixture::new();
        match kind {
            "config-mode" => fs::set_permissions(
                fixture.runtime.join("config.json"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap(),
            "token-mode" => fs::set_permissions(
                fixture.runtime.join("token"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap(),
            "runtime-mode" => {
                fs::set_permissions(&fixture.runtime, fs::Permissions::from_mode(0o755)).unwrap()
            }
            "parent-mode" => {
                fs::set_permissions(&fixture.root, fs::Permissions::from_mode(0o755)).unwrap()
            }
            "token-link" => {
                fs::rename(fixture.runtime.join("token"), fixture.root.join("retained-token"))
                    .unwrap();
                std::os::unix::fs::symlink(
                    fixture.root.join("retained-token"),
                    fixture.runtime.join("token"),
                )
                .unwrap();
            }
            "token-hardlink" => {
                fs::hard_link(fixture.runtime.join("token"), fixture.root.join("retained-token"))
                    .unwrap()
            }
            _ => unreachable!(),
        }
        let output = finish(fixture.spawn(true)).await;
        assert!(!output.status.success());
        assert_eq!(fs::read_dir(&fixture.runtime).unwrap().count(), 2);
        assert_eq!(fs::read(fixture.runtime.join("token")).unwrap(), TOKEN);
        outcomes.push(output.status);
    }
    assert_eq!(outcomes.len(), 6);
}

#[tokio::test]
async fn owned_mode_requires_exact_path_argument_and_rejects_mixed_flags() {
    let mut outcomes = Vec::new();
    for arguments in [
        vec!["--serve-owned"],
        vec!["--serve-owned", "--probe"],
        vec!["--serve-owned", "--version"],
        vec!["--serve-owned", "/missing", "--probe"],
        vec!["--probe", "--serve-owned"],
        vec!["--prepare-bootstrap", "--serve-owned"],
    ] {
        let daemon = Running(
            Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"))
                .args(arguments)
                .env_clear()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        outcomes.push(finish(daemon).await);
    }
    assert_eq!(outcomes.len(), 6);
    for output in outcomes {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

#[tokio::test]
async fn owned_stdin_must_be_a_live_pipe_or_socket_before_runtime_claim() {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let mut outcomes = Vec::new();
    for kind in ["regular-file", "device", "closed"] {
        let fixture = Fixture::new();
        let input = fixture.root.join("owner-input");
        fs::write(&input, b"invalid owner channel").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"));
        command
            .arg("--serve-owned")
            .arg(&fixture.runtime)
            .env_clear()
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if kind == "regular-file" {
            command.stdin(Stdio::from(fs::File::open(&input).unwrap()));
        } else {
            command.stdin(Stdio::null());
        }
        if kind == "closed" {
            unsafe {
                command.pre_exec(|| {
                    drop(OwnedFd::from_raw_fd(0));
                    Ok(())
                });
            }
        }
        let output = finish(Running(command.spawn().unwrap())).await;
        assert!(!output.status.success(), "{kind}");
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(
            diagnostic.contains("owner_type") || diagnostic.contains("retain_owner"),
            "{kind}: {diagnostic}"
        );
        assert_eq!(fs::read_dir(&fixture.runtime).unwrap().count(), 2);
        assert_eq!(fs::read(fixture.runtime.join("config.json")).unwrap(), fixture.config);
        assert_eq!(fs::read(fixture.runtime.join("token")).unwrap(), TOKEN);
        fixture.preserved_artifact();
        outcomes.push(output.status);
    }
    assert_eq!(outcomes.len(), 3);
}
