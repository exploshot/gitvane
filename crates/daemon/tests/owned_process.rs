#![cfg(unix)]
use daemon_binding::{RepositoryOperation, RepositoryResult};
use gitvane_cli::commands::branch::{self, BranchCommand, HygieneCommand};
use gitvane_cli::{GlobalArgs, Target};
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use redb::ReadableDatabase;
use sha2::{Digest, Sha256};
use shared_errors::{MicroVmRefusal, MicroVmStage};
use shared_types::AgentWorktreeLease;
use shared_types::flow::FlowPackage;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, MAX_RESPONSE_BYTES, ProtocolText, REMOTE_PROTOCOL_VERSION,
    RemoteGrantId, RpcFailure, RpcFailureCode, RpcResponse,
};
use shared_types::remote_workers::{
    WorkerControlOperation, WorkerControlResult, WorkerOutputUpdate, WorkerProfile,
    WorkerProfileId, WorkerTaskId, WorkerTaskInput,
};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TOKEN: [u8; 32] = [71; 32];
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const OUTPUT_LIMIT: u64 = 4097;
const CACHE_ENGINE_PEERS_NAME: &str = "cache.engine.peers";
const CACHE_ENGINE_FORMAT_MARKER_NAME: &str = "cache.engine.redb.format";
const UNRESOLVED_GUEST_DIGEST: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
const MICRO_VM_UNAVAILABLE_PREFIX: &str = "agent run microVM isolation unavailable";
const MISSING_TAG: &str = "missing-tag";
const FLOODED_TAG: &str = "flooded-tag";
const FLOODED_HOOK_EXIT_CODE: u8 = 128;
const FLOODED_HOOK_EXTRA_BYTES: usize = 1;
const GIT_EXIT_TEST_CAP_BYTES: usize = 64 * 1024;
const UTF8_BOUNDARY_PREFIX_BYTES: usize = GIT_EXIT_TEST_CAP_BYTES - 1;
const NONCE: &str = "owned-process-nonce-1234567";
const MAIN_LABEL: &str = "Owned repository";
const AGENT_LABEL: &str = "Agent worktree";
const AGENT_WORKTREE: &str = "agent";
const CATALOG_NAME: &str = "worker-profiles.json";
const CATALOG_VERSION: u16 = 2;
const GUEST_SHELL_COMMAND: &str = "sh";
const MARKER_PROFILE: &str = "marker-helper";
const MARKER_LABEL: &str = "Marker helper";
const IDLE_PROFILE: &str = "idle-helper";
const IDLE_LABEL: &str = "Idle helper";
const GROUP_WRITABLE_CONFIG_MODE: u32 = 0o775;
const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const STAGED_MANIFEST: &[u8] = b"staged guest manifest";
const TEST_GUEST_BYTES: &[u8] = b"fixture guest";
const TEST_GUEST_OUTPUT: &str = "guest ready\n";
const TEST_LAYER_VERSION: &str = "1";
const TEST_GUEST_FORMAT: &str = "squashfs";
const STAGED_GUEST_DIRECTORY: &str = "gitvane-data/guest-image";
const OWNED_DATA_DIRECTORY: &str = "gitvane-data";
const LAUNCH_PENDING_FILE: &str = ".launch-pending";
const FAILED_LAUNCH_SENTINEL: &str = "failed-launch-sentinel";
const LIVE_OWNER_SENTINEL: &str = "live-owner-sentinel";
const GUEST_MANIFEST_FILE: &str = "manifest.json";
const HOST_READY_PROBE_LIMIT: u32 = 1;
const BUSY_READY_NONCE: &str = "0123456789abcdef0123456789abcdef";
const PIPE_FILLER: u8 = b'.';
const PIPE_FILL_CHUNK: usize = 4096;

#[tokio::test]
async fn owned_daemon_reads_started_flow_from_its_runtime_store() {
    let fixture = Fixture::new();
    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    tokio::time::timeout(DEADLINE, async {
        loop {
            let status = client
                .request(
                    grant.clone(),
                    RepositoryOperation::AgentRun(AgentRunOperation::List {
                        cursor: None,
                        limit: HOST_READY_PROBE_LIMIT,
                    }),
                )
                .await
                .unwrap();
            match status {
                RpcResponse::Success(_) => break,
                RpcResponse::Failure(failure)
                    if matches!(
                        failure.error.typed.as_ref().and_then(|error| error.code().ok()),
                        Some(
                            "agent_run_host_starting"
                                | "agent_run_host_busy"
                                | "agent_run_host_unavailable"
                        )
                    ) =>
                {
                    tokio::time::sleep(POLL).await;
                }
                other => panic!("owned agent host failed: {other:?}"),
            }
        }
    })
    .await
    .expect("owned agent host ready");
    let definition = workspace_runtime::flows::built_in_definition();
    let started = client
        .request(
            grant.clone(),
            RepositoryOperation::Flow(FlowOperation::Start {
                flow_id: definition.id.clone(),
                version: workspace_runtime::flows::BUILTIN_FLOW_VERSION,
                package: FlowPackage {
                    repository_path: fixture.root.join("repository").to_string_lossy().into_owned(),
                    title: "Owned flow".to_owned(),
                    brief: "Read the flow from its daemon".to_owned(),
                    target_branch: "main".to_owned(),
                    plan: Some(vec!["Read history".to_owned()]),
                    multiplan_approval: None,
                },
                definition: Some(Box::new(definition)),
            }),
        )
        .await
        .unwrap();
    let RpcResponse::Success(started) = started else { panic!("owned flow start failed") };
    let RepositoryResult::Flow(FlowResult::Execution(started)) = started.result else {
        panic!("owned flow start result")
    };
    let read = client
        .request(
            grant.clone(),
            RepositoryOperation::Flow(FlowOperation::Get { id: started.id.clone() }),
        )
        .await
        .unwrap();
    let RpcResponse::Success(read) = read else { panic!("owned flow get failed") };
    let RepositoryResult::Flow(FlowResult::Execution(found)) = read.result else {
        panic!("owned flow get result")
    };
    assert_eq!(found.id, started.id);
    let listed = client
        .request(
            grant,
            RepositoryOperation::Flow(FlowOperation::List {
                flow_id: started.flow_id.clone(),
                offset: 0,
            }),
        )
        .await
        .unwrap();
    let RpcResponse::Success(listed) = listed else { panic!("owned flow list failed") };
    let RepositoryResult::Flow(FlowResult::List { executions, next_offset }) = listed.result else {
        panic!("owned flow list result")
    };
    assert_eq!(executions.len(), 1);
    assert_eq!(next_offset, None);
    assert_eq!(executions[0].id, started.id);
    assert!(store::durable_engine_path(&fixture.root.join(OWNED_DATA_DIRECTORY)).exists());
}

#[tokio::test]
async fn gv_branch_hygiene_report_can_remove_branch_through_daemon_target() {
    let fixture = Fixture::new();
    let repository_path = fixture.root.join("repository");
    let repository = git2::Repository::open(&repository_path).unwrap();
    let head = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("landed", &head, false).unwrap();
    let mut daemon = fixture.spawn(true);
    let ready = fixture.ready(&mut daemon).await;
    drop(ready);
    let target = Target::open(&GlobalArgs {
        remote: Some(fixture.runtime.clone()),
        grant: Some(MAIN_LABEL.to_owned()),
        ..GlobalArgs::default()
    })
    .await
    .unwrap();
    let report = branch::run(
        BranchCommand::Hygiene {
            command: None,
            base: Some("HEAD".to_owned()),
            stale_after_days: None,
            cleanup: false,
            dry_run: false,
            include_ignored: false,
            fresh_grace: None,
        },
        &target,
    )
    .await
    .unwrap();
    let entries = report.result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{}", report.result);
    assert_eq!(entries[0]["branchName"], "landed");
    let request = serde_json::json!({
        "branchName": entries[0]["branchName"],
        "observedTipOid": entries[0]["tipOid"],
        "observedVerdict": entries[0]["verdict"]
    })
    .to_string();
    let removed = branch::run(
        BranchCommand::Hygiene {
            command: Some(HygieneCommand::Remove {
                base_ref: "HEAD".to_owned(),
                request,
                yes: true,
            }),
            base: None,
            stale_after_days: None,
            cleanup: false,
            dry_run: false,
            include_ignored: false,
            fresh_grace: None,
        },
        &target,
    )
    .await
    .unwrap();
    assert_eq!(removed.result["branchName"], "landed");
    assert!(repository.find_branch("landed", git2::BranchType::Local).is_err());
    target.close().await.unwrap();
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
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
        fs::write(root.join("unrelated-artifact"), b"immutable sibling artifact").unwrap();
        let fixture = Self { _temporary: temporary, root, runtime, sha, config };
        fixture.install_runtime();
        fixture
    }
    fn install_runtime(&self) {
        fs::create_dir(&self.runtime).unwrap();
        fs::set_permissions(&self.runtime, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(self.runtime.join("config.json"), &self.config).unwrap();
        fs::write(self.runtime.join("token"), TOKEN).unwrap();
        for name in ["config.json", "token"] {
            fs::set_permissions(self.runtime.join(name), fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        assert_eq!(fs::read_dir(&self.runtime).unwrap().count(), 2);
    }
    fn spawn(&self, owned: bool) -> Running {
        self.spawn_with(owned, None)
    }
    fn spawn_with(&self, owned: bool, home: Option<&Path>) -> Running {
        self.spawn_with_resources(owned, home, None)
    }
    fn spawn_with_resources(
        &self,
        owned: bool,
        home: Option<&Path>,
        resources: Option<&Path>,
    ) -> Running {
        self.spawn_with_resources_and_test_digest(owned, home, resources, None)
    }
    fn spawn_with_resources_and_test_digest(
        &self,
        owned: bool,
        home: Option<&Path>,
        resources: Option<&Path>,
        test_digest: Option<&str>,
    ) -> Running {
        let mut command = self.command(owned);
        if let Some(home) = home {
            command.env("HOME", home);
        }
        if let Some(resources) = resources {
            command.env(RESOURCE_DIRECTORY_ENV, resources);
        }
        if let Some(digest) = test_digest {
            command.env(gitvane_daemon::TEST_GUEST_MANIFEST_DIGEST_ENV, digest);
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
    fn command(&self, owned: bool) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"));
        if owned {
            command.arg("--serve-owned");
        }
        command.arg(&self.runtime).env_clear().env("HOME", &self.root);
        command
    }
    async fn connect(&self, child: &mut Running) -> Client {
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
                    client_nonce: HandshakeNonce::try_from(NONCE.to_owned()).unwrap(),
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
        let client = self.connect(child).await;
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
        assert_eq!(
            names,
            [
                cache_name.as_str(),
                CACHE_ENGINE_PEERS_NAME,
                store::CACHE_ENGINE_FILE_NAME,
                CACHE_ENGINE_FORMAT_MARKER_NAME,
                "config.json",
                "token"
            ]
        );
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

fn valid_staged_manifest() -> Vec<u8> {
    let digest = format!("{:x}", Sha256::digest(TEST_GUEST_BYTES));
    let bytes = TEST_GUEST_BYTES.len();
    let arch = format!("{}-linux", std::env::consts::ARCH);
    serde_json::to_vec(&serde_json::json!({
        "arch": arch,
        "format": TEST_GUEST_FORMAT,
        "kernelSha256": digest,
        "kernelBytes": bytes,
        "rootfsSha256": digest,
        "rootfsUncompressedBytes": bytes,
        "rootfsShippedBytes": bytes,
        "layers": [
            {"name":"codex","version":TEST_LAYER_VERSION,"sha256":digest,"uncompressedBytes":bytes,"shippedBytes":bytes,"mountPoint":"/run/gitvane/layers/codex","device":"/dev/vdc","format":TEST_GUEST_FORMAT},
            {"name":"claude-code","version":TEST_LAYER_VERSION,"sha256":digest,"uncompressedBytes":bytes,"shippedBytes":bytes,"mountPoint":"/run/gitvane/layers/claude-code","device":"/dev/vdd","format":TEST_GUEST_FORMAT},
            {"name":"rust-toolchain","version":TEST_LAYER_VERSION,"sha256":digest,"uncompressedBytes":bytes,"shippedBytes":bytes,"mountPoint":"/run/gitvane/layers/rust-toolchain","device":"/dev/vde","format":TEST_GUEST_FORMAT}
        ]
    }))
    .unwrap()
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
    assert_eq!(output.stdout.as_slice(), providers_remote::DAEMON_READY_LINE);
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
    let (owner, writer) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(writer);
    let daemon = Running(
        fixture
            .command(true)
            .stdin(Stdio::from(std::os::fd::OwnedFd::from(owner)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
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
        assert_eq!(output.stdout.as_slice(), providers_remote::DAEMON_READY_LINE);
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
async fn failed_owned_launch_residue_is_reclaimed_by_the_next_successful_connect() {
    let fixture = Fixture::new();
    let data = fixture.root.join(OWNED_DATA_DIRECTORY);
    let invalid = serde_json::json!({"version":1,"repositories":[{"label":"Invalid repository","path":fixture.root.join("unrelated-artifact")}]});
    fs::write(fixture.runtime.join("config.json"), serde_json::to_vec(&invalid).unwrap()).unwrap();
    let failed = finish(fixture.spawn(true)).await;
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    assert!(!fixture.runtime.exists());
    assert!(!data.exists());
    let crashed = store::OwnedRemoteData::claim(&fixture.root).unwrap();
    fs::write(data.join(FAILED_LAUNCH_SENTINEL), b"failed launch residue").unwrap();
    assert_eq!(fs::read_dir(&data).unwrap().count(), 3);
    assert!(data.join(store::OWNED_REMOTE_DATA_LOCK_FILE).is_file());
    assert!(data.join(LAUNCH_PENDING_FILE).exists());
    drop(crashed);
    fixture.install_runtime();
    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    assert!(data.is_dir());
    assert!(!data.join(FAILED_LAUNCH_SENTINEL).exists());
    assert!(!data.join(LAUNCH_PENDING_FILE).exists());
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(data.is_dir());
    assert!(!data.join(FAILED_LAUNCH_SENTINEL).exists());
    fixture.preserved_artifact();
    drop(client);
}

#[tokio::test]
async fn live_owned_data_holder_refuses_a_second_owned_launch_as_busy() {
    let fixture = Fixture::new();
    let data = fixture.root.join(OWNED_DATA_DIRECTORY);
    let held = store::OwnedRemoteData::claim(&fixture.root).unwrap();
    fs::write(data.join(LIVE_OWNER_SENTINEL), b"live owner data").unwrap();
    let refused = finish(Running(
        fixture
            .command(true)
            .env(providers_remote::DAEMON_READY_NONCE_ENV, BUSY_READY_NONCE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    ))
    .await;
    assert_eq!(refused.status.code(), Some(providers_remote::OWNED_DATA_BUSY_EXIT));
    assert!(refused.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    let marker = format!("{} {BUSY_READY_NONCE}", providers_remote::OWNED_DATA_BUSY_MARKER);
    let markers: Vec<&str> = stderr.lines().filter(|line| *line == marker).collect();
    assert_eq!(markers.len(), 1, "{stderr}");
    assert!(stderr.contains(&shared_errors::DaemonBootstrapError::OwnedRemoteDataBusy.to_string()));
    assert!(!fixture.runtime.exists());
    assert_eq!(fs::read(data.join(LIVE_OWNER_SENTINEL)).unwrap(), b"live owner data");
    drop(held);
    fixture.install_runtime();
    let mut daemon = fixture.spawn(true);
    let client = fixture.ready(&mut daemon).await;
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    fixture.preserved_artifact();
    drop(client);
}

fn fill_pipe(writer: &std::io::PipeWriter) -> usize {
    let flags = rustix::fs::fcntl_getfl(writer).unwrap();
    rustix::fs::fcntl_setfl(writer, flags | rustix::fs::OFlags::NONBLOCK).unwrap();
    let chunk = [PIPE_FILLER; PIPE_FILL_CHUNK];
    let mut filled = 0;
    loop {
        match rustix::io::write(writer, &chunk) {
            Ok(written) => filled += written,
            Err(rustix::io::Errno::AGAIN) => break,
            Err(error) => panic!("pipe fill failed: {error}"),
        }
    }
    rustix::fs::fcntl_setfl(writer, flags).unwrap();
    filled
}

#[tokio::test]
async fn owned_launch_publishes_its_data_before_writing_the_ready_line() {
    let fixture = Fixture::new();
    let data = fixture.root.join(OWNED_DATA_DIRECTORY);
    let socket = fixture.runtime.join("gitvane.sock");
    let (mut reader, writer) = std::io::pipe().unwrap();
    let filled = fill_pipe(&writer);
    assert!(filled >= PIPE_FILL_CHUNK);
    let mut daemon = Running(
        fixture
            .command(true)
            .stdin(Stdio::piped())
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(DEADLINE, async {
        while !socket.exists() || data.join(LAUNCH_PENDING_FILE).exists() {
            assert!(daemon.0.try_wait().unwrap().is_none(), "daemon exited before publishing");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(data.is_dir());
    assert!(daemon.0.try_wait().unwrap().is_none());
    let drained = std::thread::spawn(move || {
        let mut output = Vec::new();
        reader.read_to_end(&mut output).unwrap();
        output
    });
    drop(daemon.0.stdin.take().unwrap());
    let status = tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(status.success());
    let output = drained.join().unwrap();
    assert_eq!(output.len(), filled + providers_remote::DAEMON_READY_LINE.len());
    assert!(output.ends_with(providers_remote::DAEMON_READY_LINE));
    assert!(!data.join(LAUNCH_PENDING_FILE).exists());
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
        let home = fixture.root.join("home");
        let directory = home.join(".config").join("gitvane");
        fs::create_dir_all(&directory).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(home.join(".config"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let catalog_bytes =
            serde_json::to_vec(&serde_json::json!({"version":CATALOG_VERSION,"profiles":[
                {"id":MARKER_PROFILE,"label":MARKER_LABEL,"command":GUEST_SHELL_COMMAND,
                 "arguments":[],"environment":[]},
                {"id":IDLE_PROFILE,"label":IDLE_LABEL,"command":GUEST_SHELL_COMMAND,
                 "arguments":[],"environment":[]}
            ]}))
            .unwrap();
        let catalog = directory.join(CATALOG_NAME);
        fs::write(&catalog, &catalog_bytes).unwrap();
        fs::set_permissions(&catalog, fs::Permissions::from_mode(0o600)).unwrap();
        Self { fixture, home, agent, catalog, catalog_bytes }
    }
    fn spawn(&self) -> Running {
        self.fixture.spawn_with(true, Some(&self.home))
    }
    async fn start(&self) -> (Running, Client) {
        let mut daemon = self.spawn();
        let client = self.fixture.connect(&mut daemon).await;
        (daemon, client)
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
async fn leases(client: &Client, grant: &RemoteGrantId) -> Vec<AgentWorktreeLease> {
    let list = RepositoryOperation::LeaseControl(LeaseControlOperation::List {});
    match success(call(client, grant, list).await) {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
            leases.leases().to_vec()
        }
        other => panic!("unexpected lease list {other:?}"),
    }
}
#[tokio::test]
async fn configured_catalog_lists_profiles_and_refuses_launch_until_guest_activation() {
    let workers = Workers::new();
    let catalog: serde_json::Value = serde_json::from_slice(&workers.catalog_bytes).unwrap();
    assert!(!catalog["profiles"].as_array().unwrap().is_empty());
    let (mut daemon, client) = workers.start().await;
    let main = grant(&client, MAIN_LABEL);
    let agent = grant(&client, AGENT_LABEL);
    let configured = profiles(&client, &agent).await;
    assert_eq!(configured.len(), 2);
    assert_eq!(configured[0].profile_id.as_str(), MARKER_PROFILE);
    assert_eq!(configured[1].profile_id.as_str(), IDLE_PROFILE);
    assert_eq!(profiles(&client, &main).await, configured);
    let refused =
        failure(call(&client, &agent, launch(MARKER_PROFILE, "task-refused", "refused")).await);
    let expected = shared_errors::Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    };
    assert_eq!(refused.code, RpcFailureCode::ExecutionFailed);
    let typed = refused.typed.as_deref().unwrap();
    assert_eq!(typed.code().unwrap(), expected.code());
    assert_eq!(typed.class().unwrap(), expected.class());
    assert!(leases(&client, &agent).await.is_empty());
    drop(daemon.0.stdin.take().unwrap());
    let exited = finish(daemon).await;
    assert!(exited.status.success(), "{}", String::from_utf8_lossy(&exited.stderr));
    assert!(!workers.fixture.runtime.exists());
    workers.persisted();
    drop(client);
}

fn assert_optional_micro_vm_refusal(bytes: &[u8]) {
    let diagnostic = String::from_utf8_lossy(bytes);
    let accepted = [
        MicroVmRefusal::MissingKvm,
        MicroVmRefusal::UserNamespaceDenied,
        MicroVmRefusal::MissingGuestImage,
    ]
    .map(|refusal| format!("{MICRO_VM_UNAVAILABLE_PREFIX}: {refusal}\n"));
    assert!(
        diagnostic.is_empty() || accepted.iter().any(|notice| *notice == diagnostic),
        "unexpected daemon diagnostic: {diagnostic}"
    );
}

#[tokio::test]
async fn missing_worker_resource_dir_is_silent_until_typed_launch_refusal() {
    let workers = Workers::new();
    let (mut daemon, client) = workers.start().await;
    let agent = grant(&client, AGENT_LABEL);
    let refused =
        failure(call(&client, &agent, launch(MARKER_PROFILE, "missing-image", "input")).await);
    let expected = shared_errors::Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    };
    assert_eq!(refused.code, RpcFailureCode::ExecutionFailed);
    assert_eq!(refused.message.as_str(), expected.to_string());
    let typed = refused.typed.as_deref().unwrap();
    assert_eq!(typed.code().unwrap(), expected.code());
    assert_eq!(typed.class().unwrap(), expected.class());
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout.as_slice(), providers_remote::DAEMON_READY_LINE);
    assert_optional_micro_vm_refusal(&output.stderr);
    drop(client);
}

#[tokio::test]
async fn running_daemon_rechecks_worker_resources_after_late_staging() {
    let workers = Workers::new();
    let resources = workers.fixture.root.join("resources");
    fs::create_dir(&resources).unwrap();
    let mut daemon =
        workers.fixture.spawn_with_resources(true, Some(&workers.home), Some(&resources));
    let client = workers.fixture.connect(&mut daemon).await;
    let agent = grant(&client, AGENT_LABEL);
    let missing =
        failure(call(&client, &agent, launch(MARKER_PROFILE, "before-stage", "input")).await);
    let missing_expected = shared_errors::Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    };
    assert_eq!(missing.code, RpcFailureCode::ExecutionFailed);
    assert_eq!(missing.typed.as_deref().unwrap().code().unwrap(), missing_expected.code());

    let guest = workers.fixture.root.join(STAGED_GUEST_DIRECTORY);
    fs::create_dir_all(&guest).unwrap();
    fs::write(guest.join(GUEST_MANIFEST_FILE), STAGED_MANIFEST).unwrap();
    let staged =
        failure(call(&client, &agent, launch(MARKER_PROFILE, "after-stage", "input")).await);
    let staged_expected = shared_errors::Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::InvalidGuestDigest,
    };
    assert_eq!(staged.code, RpcFailureCode::ExecutionFailed);
    assert_eq!(staged.typed.as_deref().unwrap().code().unwrap(), staged_expected.code());
    assert_ne!(missing_expected.code(), staged_expected.code());
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    drop(client);
}

#[tokio::test]
async fn running_daemon_launches_contained_worker_after_valid_late_staging() {
    let workers = Workers::new();
    let manifest = valid_staged_manifest();
    let digest = format!("{:x}", Sha256::digest(&manifest));
    let resources = workers.fixture.root.join("resources");
    fs::create_dir(&resources).unwrap();
    let mut daemon = workers.fixture.spawn_with_resources_and_test_digest(
        true,
        Some(&workers.home),
        Some(&resources),
        Some(&digest),
    );
    let mut client = workers.fixture.connect(&mut daemon).await;
    let agent = grant(&client, AGENT_LABEL);
    let missing = failure(call(&client, &agent, launch(MARKER_PROFILE, "missing", "input")).await);
    let missing_expected = shared_errors::Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    };
    assert_eq!(missing.code, RpcFailureCode::ExecutionFailed);
    assert_eq!(missing.typed.as_deref().unwrap().code().unwrap(), missing_expected.code());

    let guest = workers.fixture.root.join(STAGED_GUEST_DIRECTORY);
    fs::create_dir_all(&guest).unwrap();
    fs::write(guest.join(GUEST_MANIFEST_FILE), manifest).unwrap();
    let mut output = client.take_worker_output().unwrap();
    let launched = success(call(&client, &agent, launch(MARKER_PROFILE, "staged", "input")).await);
    assert!(matches!(
        launched,
        RepositoryResult::WorkerControl(WorkerControlResult::Launched { .. })
    ));
    let ready = tokio::time::timeout(DEADLINE, output.next()).await.unwrap().unwrap();
    assert!(matches!(
        ready.update(),
        WorkerOutputUpdate::Chunk { text, .. } if text.as_str() == TEST_GUEST_OUTPUT
    ));
    drop(daemon.0.stdin.take().unwrap());
    let exited = finish(daemon).await;
    assert!(exited.status.success(), "{}", String::from_utf8_lossy(&exited.stderr));
    assert!(!workers.fixture.runtime.exists());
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
    let mut daemon = fixture.spawn_with_resources_and_test_digest(
        true,
        None,
        None,
        Some(UNRESOLVED_GUEST_DIGEST),
    );
    let client = fixture.ready(&mut daemon).await;
    let stderr = daemon.0.stderr.take().unwrap();
    let (stderr, notice) = tokio::time::timeout(
        DEADLINE,
        tokio::task::spawn_blocking(move || {
            let mut stderr = stderr;
            let mut line = Vec::new();
            let mut byte = [0u8];
            while stderr.read(&mut byte).unwrap() == 1 {
                line.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            (stderr, line)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    daemon.0.stderr = Some(stderr);
    assert_eq!(
        String::from_utf8_lossy(&notice),
        format!("{MICRO_VM_UNAVAILABLE_PREFIX}: {}\n", MicroVmRefusal::RunnerUnavailable)
    );
    drop(daemon.0.stdin.take().unwrap());
    let output = finish(daemon).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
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
