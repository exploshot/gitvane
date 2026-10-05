#![cfg(unix)]
use daemon_binding::{RepositoryOperation, RepositoryResult};
use providers_remote::{AuthSecret, ClientWorkerOutput, RemoteClient, TransportLimits};
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult, RemoteLeaseId};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, MAX_RESPONSE_BYTES, ProtocolText, REMOTE_PROTOCOL_VERSION,
    RemoteGrantId, RpcFailure, RpcFailureCode, RpcResponse,
};
use shared_types::remote_workers::{
    WorkerControlOperation, WorkerControlResult, WorkerOutcome, WorkerOutputFrame,
    WorkerOutputUpdate, WorkerProfile, WorkerProfileId, WorkerProfileLabel, WorkerStream,
    WorkerTaskId, WorkerTaskInput,
};
use shared_types::{AgentWorktreeLease, BranchCreateRequest};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TOKEN: [u8; 32] = [71; 32];
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const OUTPUT_LIMIT: u64 = 4097;
const MISSING_TAG: &str = "missing-tag";
const FLOODED_TAG: &str = "flooded-tag";
const FLOODED_HOOK_EXIT_CODE: u8 = 128;
const FLOODED_HOOK_EXTRA_BYTES: usize = 1;
const GIT_EXIT_TEST_CAP_BYTES: usize = 64 * 1024;
const UTF8_BOUNDARY_PREFIX_BYTES: usize = GIT_EXIT_TEST_CAP_BYTES - 1;
const NONCE: &str = "owned-process-nonce-1234567";
const FOREIGN_NONCE: &str = "owned-process-nonce-foreign";
const MAIN_LABEL: &str = "Owned repository";
const AGENT_LABEL: &str = "Agent worktree";
const AGENT_WORKTREE: &str = "agent";
const CATALOG_NAME: &str = "worker-profiles.json";
const MARKER_PROFILE: &str = "marker-helper";
const MARKER_LABEL: &str = "Marker helper";
const IDLE_PROFILE: &str = "idle-helper";
const IDLE_LABEL: &str = "Idle helper";
const IDLE_EXECUTABLE: &str = "/bin/cat";
const MARKER_VARIABLE: &str = "GITVANE_TEST_MARKERS";
const SEARCH_PATH: &str = "/usr/bin:/bin";
const GROUP_WRITABLE_CONFIG_MODE: u32 = 0o775;
const WORKER_READY: &str = "ready\n";
const HELPER_SCRIPT: &str = "#!/bin/sh\nname=$(cat)\n\
    { pwd -P; echo \"$$\"; } > \"$GITVANE_TEST_MARKERS/$name\"\necho ready\nexec sleep 30\n";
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
        self.spawn_with(owned, None)
    }
    fn spawn_with(&self, owned: bool, home: Option<&Path>) -> Running {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"));
        if owned {
            command.arg("--serve-owned");
        }
        command.arg(&self.runtime).env_clear().env("HOME", &self.root);
        if let Some(home) = home {
            command.env("HOME", home);
        }
        Running(
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }
    async fn connect(&self, child: &mut Running, nonce: &str) -> Client {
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
        tokio::time::timeout(
            DEADLINE,
            Client::connect_private_stream(
                stream,
                &AuthSecret::from_bytes(TOKEN),
                ClientHello {
                    protocol_version: REMOTE_PROTOCOL_VERSION,
                    client_nonce: HandshakeNonce::try_from(nonce.to_owned()).unwrap(),
                    client_version: ProtocolText::try_from("owner-test".to_owned()).unwrap(),
                },
                TransportLimits::default(),
            ),
        )
        .await
        .unwrap()
        .unwrap()
    }
    async fn ready(&self, child: &mut Running) -> Client {
        let client = self.connect(child, NONCE).await;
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
    fn standalone_artifacts(&self) {
        let mut names: Vec<String> = fs::read_dir(&self.runtime)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let cache_names: Vec<&String> = names
            .iter()
            .filter(|name| name.starts_with("cache-daemon-") && name.ends_with(".redb"))
            .collect();
        assert_eq!(cache_names.len(), 1);
        let cache_name = cache_names[0];
        assert_eq!(names, [cache_name.as_str(), "config.json", "token"]);
        let identifier =
            cache_name.strip_prefix("cache-daemon-").unwrap().strip_suffix(".redb").unwrap();
        assert_eq!(identifier.len(), 32);
        assert!(
            identifier.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        );
        let cache_path = self.runtime.join(cache_name);
        let metadata = fs::symlink_metadata(&cache_path).unwrap();
        assert!(metadata.file_type().is_file());
        assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
        assert_eq!(metadata.mode() & 0o7777, 0o600);
        let database = redb::Database::open(cache_path).unwrap();
        let read = database.begin_read().unwrap();
        let identity = read.open_table(store::CACHE_IDENTITY_TABLE).unwrap();
        let role = identity.get("role").unwrap().unwrap();
        let instance = identity.get("instance").unwrap().unwrap();
        assert_eq!(role.value(), "daemon");
        assert_eq!(instance.value(), identifier);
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
async fn symlink_repository_grant_publishes_requested_path_and_reads_canonical_target() {
    let fixture = Fixture::new();
    let canonical = fixture.root.join("repository with space");
    fs::rename(fixture.root.join("repository"), &canonical).unwrap();
    let requested = fixture.root.join("repository-link");
    symlink(&canonical, &requested).unwrap();
    assert!(shared_types::remote_path::is_valid_ssh_absolute_path(requested.to_str().unwrap()));
    assert!(!shared_types::remote_path::is_valid_ssh_absolute_path(canonical.to_str().unwrap()));
    let config = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "repositories": [{"label": MAIN_LABEL, "path": requested}],
    }))
    .unwrap();
    fs::write(fixture.runtime.join("config.json"), config).unwrap();

    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    assert_eq!(client.repository_grants().repositories.len(), 1);
    assert_eq!(
        client.repository_grants().repositories[0].repository_path,
        requested.to_str().unwrap()
    );
    assert_eq!(requested.canonicalize().unwrap(), canonical);
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[tokio::test]
async fn missing_tag_delete_preserves_git_exit_and_stderr_through_daemon() {
    let fixture = Fixture::new();
    let repository = fixture.root.join("repository");
    let stock = Command::new("git")
        .args(["tag", "-d", MISSING_TAG])
        .current_dir(&repository)
        .env_clear()
        .env("HOME", &fixture.root)
        .output()
        .unwrap();
    let stock_exit_code = stock.status.code().unwrap();
    assert_ne!(stock_exit_code, 0);
    assert!(!stock.stderr.is_empty());
    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    let grant = client.repository_grants().repositories.first().unwrap().grant_id.clone();
    let result = call(
        &client,
        &grant,
        RepositoryOperation::Mutation(MutationOperation::DeleteTag {
            name: MISSING_TAG.to_owned(),
        }),
    )
    .await;
    let error = failure(result);
    assert_eq!(error.code, RpcFailureCode::GitExit);
    let git_exit = error.git_exit.unwrap();
    assert_eq!(i32::from(git_exit.exit_code), stock_exit_code);
    assert_eq!(git_exit.stdout.as_bytes(), stock.stdout);
    assert_eq!(git_exit.stderr.as_bytes(), stock.stderr);
    assert!(!git_exit.stdout_truncated);
    assert!(!git_exit.stderr_truncated);
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[tokio::test]
async fn flooded_hook_stderr_preserves_git_exit_through_daemon() {
    let fixture = Fixture::new();
    let repository = git2::Repository::open(fixture.root.join("repository")).unwrap();
    let commit = repository.head().unwrap().peel_to_commit().unwrap();
    repository.tag_lightweight(FLOODED_TAG, commit.as_object(), false).unwrap();
    let hook = repository.path().join("hooks/reference-transaction");
    let flood_bytes = MAX_RESPONSE_BYTES + FLOODED_HOOK_EXTRA_BYTES;
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nif [ \"$1\" = prepared ]; then\n  head -c {UTF8_BOUNDARY_PREFIX_BYTES} /dev/zero | tr '\\000' x >&2\n  printf 'é' >&2\n  head -c {flood_bytes} /dev/zero | tr '\\000' x >&2\n  exit 1\nfi\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    let grant = client.repository_grants().repositories.first().unwrap().grant_id.clone();
    let error = failure(
        call(
            &client,
            &grant,
            RepositoryOperation::Mutation(MutationOperation::DeleteTag {
                name: FLOODED_TAG.to_owned(),
            }),
        )
        .await,
    );
    assert_eq!(error.code, RpcFailureCode::GitExit);
    let git_exit = error.git_exit.unwrap();
    assert_eq!(git_exit.exit_code, FLOODED_HOOK_EXIT_CODE);
    assert!(git_exit.stderr_truncated);
    assert!(!git_exit.stdout_truncated);
    assert_eq!(git_exit.stderr.len(), UTF8_BOUNDARY_PREFIX_BYTES);
    assert!(git_exit.stderr.bytes().all(|byte| byte == b'x'));
    assert!(repository.find_reference(&format!("refs/tags/{FLOODED_TAG}")).is_ok());
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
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
            fixture.standalone_artifacts();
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

struct Workers {
    fixture: Fixture,
    home: PathBuf,
    agent: PathBuf,
    markers: PathBuf,
    catalog: PathBuf,
    catalog_bytes: Vec<u8>,
}
impl Workers {
    fn new() -> Self {
        let mut fixture = Fixture::new();
        let main = fixture.root.join("repository");
        let agent = fixture.root.join(AGENT_WORKTREE);
        git2::Repository::open(&main).unwrap().worktree(AGENT_WORKTREE, &agent, None).unwrap();
        let agent = agent.canonicalize().unwrap();
        let config = serde_json::to_vec(&serde_json::json!({"version":1,"repositories":[
            {"label":MAIN_LABEL,"path":main},
            {"label":AGENT_LABEL,"path":agent}
        ]}))
        .unwrap();
        fs::write(fixture.runtime.join("config.json"), &config).unwrap();
        fixture.config = config;
        let markers = fixture.root.join("markers");
        fs::create_dir(&markers).unwrap();
        let helper = fixture.root.join("marker-helper.sh");
        let staged_helper = helper.with_extension("tmp");
        fs::write(&staged_helper, HELPER_SCRIPT).unwrap();
        fs::set_permissions(&staged_helper, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(&staged_helper, &helper).unwrap();
        let home = fixture.root.join("home");
        let directory = home.join(".config").join("gitvane");
        fs::create_dir_all(&directory).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(home.join(".config"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let catalog_bytes = serde_json::to_vec(&serde_json::json!({"version":1,"profiles":[
            {"id":MARKER_PROFILE,"label":MARKER_LABEL,"executable":helper,"arguments":[],
             "environment":[
                {"name":"PATH","value":SEARCH_PATH},
                {"name":MARKER_VARIABLE,"value":markers}
             ]},
            {"id":IDLE_PROFILE,"label":IDLE_LABEL,"executable":IDLE_EXECUTABLE,
             "arguments":[],"environment":[]}
        ]}))
        .unwrap();
        let catalog = directory.join(CATALOG_NAME);
        fs::write(&catalog, &catalog_bytes).unwrap();
        fs::set_permissions(&catalog, fs::Permissions::from_mode(0o600)).unwrap();
        Self { fixture, home, agent, markers, catalog, catalog_bytes }
    }
    fn spawn(&self) -> Running {
        self.fixture.spawn_with(true, Some(&self.home))
    }
    async fn start(&self) -> (Running, Client, ClientWorkerOutput) {
        let mut daemon = self.spawn();
        let mut client = self.fixture.connect(&mut daemon, NONCE).await;
        let output = client.take_worker_output().unwrap();
        (daemon, client, output)
    }
    fn marker(&self, name: &str) -> (PathBuf, rustix::process::Pid) {
        let text = fs::read_to_string(self.markers.join(name)).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2, "{text}");
        let pid = rustix::process::Pid::from_raw(lines[1].parse().unwrap()).unwrap();
        (PathBuf::from(lines[0]), pid)
    }
    fn markers(&self) -> usize {
        fs::read_dir(&self.markers).unwrap().count()
    }
    fn persisted(&self) {
        assert_eq!(fs::read(&self.catalog).unwrap(), self.catalog_bytes);
        let metadata = fs::symlink_metadata(&self.catalog).unwrap();
        assert_eq!(metadata.mode() & 0o7777, 0o600);
        assert_eq!(metadata.nlink(), 1);
        let main = git2::Repository::open(self.fixture.root.join("repository")).unwrap();
        assert_eq!(
            main.head().unwrap().peel_to_commit().unwrap().id().to_string(),
            self.fixture.sha
        );
        assert!(self.agent.join("tracked.txt").is_file());
        self.fixture.preserved_artifact();
    }
    fn branch_exists(&self, name: &str) -> bool {
        git2::Repository::open(self.fixture.root.join("repository"))
            .unwrap()
            .find_branch(name, git2::BranchType::Local)
            .is_ok()
    }
}

fn expected_profiles() -> Vec<WorkerProfile> {
    [(MARKER_PROFILE, MARKER_LABEL), (IDLE_PROFILE, IDLE_LABEL)]
        .into_iter()
        .map(|(id, label)| WorkerProfile {
            profile_id: WorkerProfileId::try_from(id.to_owned()).unwrap(),
            label: WorkerProfileLabel::try_from(label.to_owned()).unwrap(),
        })
        .collect()
}
fn grant(client: &Client, label: &str) -> RemoteGrantId {
    let granted = &client.repository_grants().repositories;
    assert_eq!(granted.len(), 2);
    granted.iter().find(|entry| entry.label.as_str() == label).unwrap().grant_id.clone()
}
async fn call(
    client: &Client,
    grant: &RemoteGrantId,
    operation: RepositoryOperation,
) -> RpcResponse<RepositoryResult> {
    tokio::time::timeout(DEADLINE, client.request(grant.clone(), operation)).await.unwrap().unwrap()
}
fn success(response: RpcResponse<RepositoryResult>) -> RepositoryResult {
    match response {
        RpcResponse::Success(success) => success.result,
        other => panic!("expected success, got {other:?}"),
    }
}
fn failure(response: RpcResponse<RepositoryResult>) -> RpcFailure {
    match response {
        RpcResponse::Failure(failure) => failure.error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}
async fn profiles(client: &Client, grant: &RemoteGrantId) -> Vec<WorkerProfile> {
    let list = RepositoryOperation::WorkerControl(WorkerControlOperation::ListProfiles {});
    match success(call(client, grant, list).await) {
        RepositoryResult::WorkerControl(WorkerControlResult::ProfilesListed { profiles }) => {
            profiles.profiles().to_vec()
        }
        other => panic!("unexpected profile list {other:?}"),
    }
}
fn launch(profile: &str, task: &str, input: &str) -> RepositoryOperation {
    RepositoryOperation::WorkerControl(WorkerControlOperation::Launch {
        profile_id: WorkerProfileId::try_from(profile.to_owned()).unwrap(),
        task_id: WorkerTaskId::try_from(task.to_owned()).unwrap(),
        input: WorkerTaskInput::try_from(input.to_owned()).unwrap(),
    })
}
async fn launched(
    client: &Client,
    grant: &RemoteGrantId,
    task: &str,
    input: &str,
) -> RemoteLeaseId {
    match success(call(client, grant, launch(MARKER_PROFILE, task, input)).await) {
        RepositoryResult::WorkerControl(WorkerControlResult::Launched {
            profile_id,
            task_id,
            lease_id,
        }) => {
            assert_eq!(profile_id.as_str(), MARKER_PROFILE);
            assert_eq!(task_id.as_str(), task);
            lease_id
        }
        other => panic!("unexpected launch result {other:?}"),
    }
}
async fn leases(client: &Client, grant: &RemoteGrantId) -> Vec<AgentWorktreeLease> {
    let list = RepositoryOperation::LeaseControl(LeaseControlOperation::List {});
    match success(call(client, grant, list).await) {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
            leases.leases().to_vec()
        }
        other => panic!("unexpected lease list {other:?}"),
    }
}
fn create_branch(name: &str, sha: &str) -> RepositoryOperation {
    RepositoryOperation::Mutation(MutationOperation::CreateBranch {
        request: BranchCreateRequest { branch_name: name.to_owned(), start_point: sha.to_owned() },
    })
}
async fn frame(output: &mut ClientWorkerOutput) -> WorkerOutputFrame {
    tokio::time::timeout(DEADLINE, output.next()).await.unwrap().unwrap()
}
async fn ready_output(
    output: &mut ClientWorkerOutput,
    lease: &RemoteLeaseId,
    grant: &RemoteGrantId,
) {
    let mut ready = String::new();
    let mut frames = 0_u64;
    while ready.len() < WORKER_READY.len() {
        assert!(frames < WORKER_READY.len() as u64, "ready output exceeded its chunk bound");
        let next = frame(output).await;
        frames += 1;
        assert_eq!(next.lease_id(), lease);
        assert_eq!(next.grant_id(), grant);
        assert_eq!(next.sequence().value(), frames);
        match next.update() {
            WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text } => {
                ready.push_str(text.as_str())
            }
            other => panic!("unexpected worker output before readiness: {other:?}"),
        }
    }
    assert!(frames > 0);
    assert_eq!(ready, WORKER_READY);
}
async fn terminal(output: &mut ClientWorkerOutput, lease: &RemoteLeaseId) -> WorkerOutcome {
    loop {
        let next = frame(output).await;
        assert_eq!(next.lease_id(), lease);
        if let WorkerOutputUpdate::Finished { outcome } = next.update() {
            return *outcome;
        }
    }
}
fn process_exists(pid: rustix::process::Pid) -> bool {
    match rustix::process::test_kill_process(pid) {
        Ok(()) => true,
        Err(error) if error == rustix::io::Errno::SRCH => false,
        Err(error) => panic!("unexpected liveness probe error: {error}"),
    }
}

#[tokio::test]
async fn catalog_worker_runs_in_the_admitted_worktree_and_shares_the_mutation_lease() {
    let workers = Workers::new();
    let (mut daemon, client, mut output) = workers.start().await;
    let main = grant(&client, MAIN_LABEL);
    let agent = grant(&client, AGENT_LABEL);
    let expected = expected_profiles();
    assert!(!expected.is_empty());
    assert_eq!(profiles(&client, &agent).await, expected);
    assert_eq!(profiles(&client, &main).await, expected);
    assert_eq!(workers.markers(), 0);
    let lease = launched(&client, &agent, "task-admitted", "admitted").await;
    ready_output(&mut output, &lease, &agent).await;
    let (cwd, pid) = workers.marker("admitted");
    assert_eq!(cwd, workers.agent);
    assert!(process_exists(pid));
    let held = leases(&client, &agent).await;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].lease_id, lease.as_str());
    assert_eq!(held[0].task_id, "task-admitted");
    let refused =
        failure(call(&client, &main, create_branch("occupied", &workers.fixture.sha)).await);
    assert_eq!(refused.code, RpcFailureCode::WorktreeOccupiedByAgent);
    assert_eq!(refused.data.unwrap().task_id, "task-admitted");
    assert!(!workers.branch_exists("occupied"));
    let operation = LeaseControlOperation::Break { lease_id: lease.clone() };
    match success(call(&client, &agent, RepositoryOperation::LeaseControl(operation)).await) {
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { lease_id }) => {
            assert_eq!(lease_id, lease)
        }
        other => panic!("unexpected break result {other:?}"),
    }
    assert_eq!(terminal(&mut output, &lease).await, WorkerOutcome::Fenced {});
    assert!(!process_exists(pid));
    assert!(leases(&client, &agent).await.is_empty());
    assert!(matches!(
        success(call(&client, &main, create_branch("released", &workers.fixture.sha)).await),
        RepositoryResult::Mutation(MutationResult::CreateBranch(()))
    ));
    assert!(workers.branch_exists("released"));
    drop(daemon.0.stdin.take().unwrap());
    let exited = finish(daemon).await;
    assert!(exited.status.success(), "{}", String::from_utf8_lossy(&exited.stderr));
    assert!(!workers.fixture.runtime.exists());
    workers.persisted();
    drop(client);
}

#[tokio::test]
async fn foreign_session_grant_is_refused_before_the_child_marker() {
    let workers = Workers::new();
    let (mut daemon, client, mut output) = workers.start().await;
    let mut survivor = workers.fixture.connect(&mut daemon, FOREIGN_NONCE).await;
    let mut survivor_output = survivor.take_worker_output().unwrap();
    let mut survivor_invalidations = survivor.take_invalidations().unwrap();
    let invalidation_drain =
        tokio::spawn(async move { while survivor_invalidations.next().await.is_ok() {} });
    let own = grant(&client, AGENT_LABEL);
    let borrowed = grant(&survivor, AGENT_LABEL);
    assert_ne!(own, borrowed);
    let refused =
        failure(call(&client, &borrowed, launch(MARKER_PROFILE, "task-foreign", "foreign")).await);
    assert_eq!(refused.code, RpcFailureCode::OutcomeUnknown);
    assert!(refused.data.is_none());
    assert!(tokio::time::timeout(DEADLINE, output.next()).await.unwrap().is_err());
    drop(output);
    drop(client);
    assert_eq!(workers.markers(), 0);
    assert!(!workers.markers.join("foreign").exists());
    assert!(leases(&survivor, &borrowed).await.is_empty());
    let lease = launched(&survivor, &borrowed, "task-own", "own").await;
    ready_output(&mut survivor_output, &lease, &borrowed).await;
    assert_eq!(workers.markers(), 1);
    assert!(!workers.markers.join("foreign").exists());
    assert_eq!(workers.marker("own").0, workers.agent);
    let held = leases(&survivor, &borrowed).await;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].lease_id, lease.as_str());
    drop(daemon.0.stdin.take().unwrap());
    let exited = finish(daemon).await;
    assert!(exited.status.success(), "{}", String::from_utf8_lossy(&exited.stderr));
    invalidation_drain.abort();
    drop(survivor);
}

#[tokio::test]
async fn owner_eof_kills_and_reaps_the_worker_before_cleanup() {
    let workers = Workers::new();
    let (mut daemon, client, mut output) = workers.start().await;
    let agent = grant(&client, AGENT_LABEL);
    let lease = launched(&client, &agent, "task-owner-eof", "owner-eof").await;
    ready_output(&mut output, &lease, &agent).await;
    let (_, pid) = workers.marker("owner-eof");
    assert!(process_exists(pid));
    drop(daemon.0.stdin.take().unwrap());
    let exited = finish(daemon).await;
    assert!(exited.status.success(), "{}", String::from_utf8_lossy(&exited.stderr));
    assert!(exited.stdout.is_empty());
    assert!(!process_exists(pid));
    assert!(!workers.fixture.runtime.exists());
    workers.persisted();
    drop(client);
}

#[tokio::test]
async fn home_without_a_catalog_lists_no_profiles_and_still_reads() {
    let fixture = Fixture::new();
    let home = fixture.root.join("empty-home");
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
    let mut daemon = fixture.spawn_with(true, Some(&home));
    let client = fixture.ready(&mut daemon).await;
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    let list = RepositoryOperation::WorkerControl(WorkerControlOperation::ListProfiles {});
    assert!(matches!(
        success(call(&client, &grant, list).await),
        RepositoryResult::WorkerControl(WorkerControlResult::ProfilesListed { profiles })
            if profiles.profiles().is_empty()
    ));
    failure(call(&client, &grant, launch(MARKER_PROFILE, "task-absent", "absent")).await);
    fixture.read(&client).await;
    assert!(!home.join(".config").exists());
    drop(daemon.0.stdin.take().unwrap());
    let exited = finish(daemon).await;
    assert!(exited.status.success(), "{}", String::from_utf8_lossy(&exited.stderr));
    assert!(!fixture.runtime.exists());
    drop(client);
}

#[tokio::test]
async fn invalid_home_or_catalog_refuses_startup_and_removes_claimed_runtime() {
    let kinds = ["catalog-mode", "catalog-unknown-field", "relative-home"];
    let mut refused = Vec::new();
    for kind in kinds {
        let workers = Workers::new();
        let mut home = workers.home.clone();
        match kind {
            "catalog-mode" => {
                fs::set_permissions(&workers.catalog, fs::Permissions::from_mode(0o644)).unwrap()
            }
            "catalog-unknown-field" => {
                let mut catalog: serde_json::Value =
                    serde_json::from_slice(&workers.catalog_bytes).unwrap();
                catalog["editor"] = serde_json::json!(true);
                fs::write(&workers.catalog, serde_json::to_vec(&catalog).unwrap()).unwrap();
            }
            "relative-home" => home = PathBuf::from("relative-home"),
            _ => unreachable!(),
        }
        let output = finish(workers.fixture.spawn_with(true, Some(&home))).await;
        assert!(!output.status.success(), "{kind}");
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        if kind != "relative-home" {
            assert!(diagnostic.contains("worker_catalog"), "{kind}: {diagnostic}");
        }
        assert!(!workers.fixture.runtime.exists());
        assert_eq!(workers.markers(), 0);
        refused.push(output.status);
    }
    assert_eq!(refused.len(), kinds.len());
}

#[tokio::test]
async fn absent_optional_configs_under_group_writable_config_allow_owned_startup() {
    let fixture = Fixture::new();
    let config = fixture.root.join(".config");
    fs::create_dir(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(GROUP_WRITABLE_CONFIG_MODE)).unwrap();
    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    assert!(!fixture.runtime.exists());
    drop(client);
}

#[tokio::test]
async fn present_catalog_under_group_writable_config_reports_refusal_and_cleans_runtime() {
    let fixture = Fixture::new();
    let config = fixture.root.join(".config");
    let directory = config.join("gitvane");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(GROUP_WRITABLE_CONFIG_MODE)).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = directory.join(CATALOG_NAME);
    fs::write(&catalog, b"{}").unwrap();
    fs::set_permissions(&catalog, fs::Permissions::from_mode(0o600)).unwrap();
    let output = finish(fixture.spawn(true)).await;
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains(&config.display().to_string()), "{diagnostic}");
    assert!(diagnostic.contains("mode 775"), "{diagnostic}");
    assert!(!fixture.runtime.exists());
}
