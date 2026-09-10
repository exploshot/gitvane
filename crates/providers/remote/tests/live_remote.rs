#![cfg(target_os = "linux")]
// Live-host acceptance for NGG-241/NGG-242. Every test is #[ignore] so the
// normal gate never runs it; run with --ignored --test-threads=1 against a
// real guest named entirely by the GITVANE_LIVE_* environment contract below.
// No test here has ever been run: NGG-267 builds the guest in parallel.

use providers_remote::{
    connect_owned_remote, discover_ssh_host, verify_daemon_artifact_bundle, RemoteClient,
    RemoteConnectionParts, SshConnectConfig, SshStagingConfig, TransportLimits,
    VerifiedDaemonArtifact,
};
use shared_errors::DaemonArtifactError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::{decode_remote_connect_intent, RemoteConnectIntent};
use shared_types::remote_events::{InvalidationKind, RepositoryInvalidation};
use shared_types::remote_protocol::{ProtocolText, RemoteGrantId, RpcResponse};
use shared_types::{BranchRef, CommitNode, RepositoryStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const SSH_HOST: &str = "GITVANE_LIVE_SSH_HOST";
const SSH_PORT: &str = "GITVANE_LIVE_SSH_PORT";
const SSH_USER: &str = "GITVANE_LIVE_SSH_USER";
const SSH_KEY: &str = "GITVANE_LIVE_SSH_KEY";
const SSH_KNOWN_HOSTS: &str = "GITVANE_LIVE_SSH_KNOWN_HOSTS";
const REPO_PATH: &str = "GITVANE_LIVE_REPO_PATH";
const DAEMON_BUNDLE: &str = "GITVANE_LIVE_DAEMON_BUNDLE";

const LIVE_REPOSITORY_LABEL: &str = "gitvane-live";
const CLIENT_VERSION: &str = "gitvane-live-acceptance";
const RPC_SAMPLES: usize = 5;
const RPC_TARGET_MS: u64 = 50;
const INVALIDATION_TARGET_MS: u64 = 150;
const INVALIDATION_WAIT: Duration = Duration::from_secs(15);
const BURST_QUIET_WINDOW: Duration = Duration::from_millis(750);
const MAX_BURST_FILES: usize = 500;
const MIN_BURST_FILES: usize = 200;

struct LiveEnv {
    host: String,
    port: u16,
    user: String,
    ssh_key: PathBuf,
    known_hosts: PathBuf,
    repo_path: String,
    daemon_bundle: PathBuf,
}

fn required_env(name: &'static str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => value,
        Ok(_) => panic!("live_remote: {name} is set but empty; the live host cannot be a skip"),
        Err(std::env::VarError::NotPresent) => {
            panic!("live_remote: {name} is required and not set; the live host cannot be a skip")
        }
        Err(std::env::VarError::NotUnicode(raw)) => {
            panic!("live_remote: {name} is not valid unicode: {raw:?}")
        }
    }
}

fn live_env() -> LiveEnv {
    let port_raw = required_env(SSH_PORT);
    let port = port_raw.parse::<u16>().unwrap_or_else(|error| {
        panic!("live_remote: {SSH_PORT}={port_raw:?} is not a u16: {error}")
    });
    LiveEnv {
        host: required_env(SSH_HOST),
        port,
        user: required_env(SSH_USER),
        ssh_key: PathBuf::from(required_env(SSH_KEY)),
        known_hosts: PathBuf::from(required_env(SSH_KNOWN_HOSTS)),
        repo_path: required_env(REPO_PATH),
        daemon_bundle: PathBuf::from(required_env(DAEMON_BUNDLE)),
    }
}

fn discover_ssh_binary() -> PathBuf {
    let path_var = std::env::var_os("PATH")
        .unwrap_or_else(|| panic!("live_remote: PATH is not set; cannot locate the ssh binary"));
    for directory in std::env::split_paths(&path_var) {
        let candidate = directory.join("ssh");
        if let Ok(metadata) = candidate.metadata() {
            if candidate.is_absolute()
                && metadata.is_file()
                && metadata.permissions().mode() & 0o111 != 0
            {
                return candidate;
            }
        }
    }
    panic!("live_remote: no executable `ssh` was found on PATH={path_var:?}");
}

struct AgentGuard {
    pid: u32,
}
impl Drop for AgentGuard {
    fn drop(&mut self) {
        let _reaped = std::process::Command::new("kill").arg(self.pid.to_string()).status();
    }
}

fn parse_agent_line(output: &str, name: &str) -> String {
    output
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('=')?.split(';').next())
        .unwrap_or_else(|| panic!("live_remote: ssh-agent output had no {name}: {output:?}"))
        .to_owned()
}

// Production ssh spawns (ssh_probe/ssh_staging/ssh_tunnel/ssh_launcher.rs) pin
// `-F /dev/null` and never take an identity file, so GITVANE_LIVE_SSH_KEY can
// only reach them through an ambient ssh-agent. See NGG-241.
fn load_identity(key: &Path) -> AgentGuard {
    let output = std::process::Command::new("ssh-agent")
        .arg("-s")
        .output()
        .unwrap_or_else(|error| panic!("live_remote: failed to spawn ssh-agent: {error}"));
    if !output.status.success() {
        panic!("live_remote: ssh-agent exited with {:?}", output.status);
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let sock = parse_agent_line(&text, "SSH_AUTH_SOCK");
    let pid_text = parse_agent_line(&text, "SSH_AGENT_PID");
    let pid: u32 = pid_text.parse().unwrap_or_else(|error| {
        panic!("live_remote: SSH_AGENT_PID={pid_text:?} not numeric: {error}")
    });
    // Safety: called once at the start of each live test, before any child
    // ssh process is spawned by this test or by the crate under test.
    unsafe {
        std::env::set_var("SSH_AUTH_SOCK", &sock);
    }
    let added = std::process::Command::new("ssh-add")
        .arg(key)
        .env("SSH_AUTH_SOCK", &sock)
        .status()
        .unwrap_or_else(|error| panic!("live_remote: failed to spawn ssh-add: {error}"));
    if !added.success() {
        panic!("live_remote: `ssh-add {key:?}` exited with {added:?}");
    }
    AgentGuard { pid }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

async fn ssh_output(
    env: &LiveEnv,
    ssh_binary: &Path,
    remote_command: &str,
) -> std::process::Output {
    let mut command = tokio::process::Command::new(ssh_binary);
    command.args([
        "-F",
        "/dev/null",
        "-T",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "BatchMode=yes",
        "-o",
        "UpdateHostKeys=no",
    ]);
    command
        .arg("-o")
        .arg(format!("UserKnownHostsFile={}", env.known_hosts.display()))
        .arg("-p")
        .arg(env.port.to_string())
        .arg("-l")
        .arg(&env.user)
        .arg("--")
        .arg(&env.host)
        .arg(remote_command);
    command.output().await.unwrap_or_else(|error| {
        panic!("live_remote: ssh spawn failed for `{remote_command}`: {error}")
    })
}

async fn ssh_exec(env: &LiveEnv, ssh_binary: &Path, remote_command: &str) -> String {
    let output = ssh_output(env, ssh_binary, remote_command).await;
    if !output.status.success() {
        panic!(
            "live_remote: `{remote_command}` over ssh exited with {:?}; stderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

async fn ssh_git(env: &LiveEnv, ssh_binary: &Path, args: &str) -> String {
    let remote = format!("git -C {} {args}", shell_quote(&env.repo_path));
    ssh_exec(env, ssh_binary, &remote).await
}

fn verify_artifacts(bundle: &Path) -> Vec<Arc<VerifiedDaemonArtifact>> {
    let mut artifacts = Vec::new();
    let mut mismatches = Vec::new();
    for target in [
        DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
    ] {
        match verify_daemon_artifact_bundle(bundle, target, env!("CARGO_PKG_VERSION")) {
            Ok(artifact) => artifacts.push(Arc::new(artifact)),
            Err(DaemonArtifactError::TargetMismatch) => mismatches.push(target),
            Err(error) => panic!(
                "live_remote: {DAEMON_BUNDLE}={bundle:?} failed verification for {target:?}: {error:?}"
            ),
        }
    }
    assert!(
        !artifacts.is_empty(),
        "live_remote: {DAEMON_BUNDLE}={bundle:?} matched no known target (mismatches: {mismatches:?})"
    );
    artifacts
}

fn intent_for(env: &LiveEnv) -> RemoteConnectIntent {
    let payload = serde_json::json!({
        "schemaVersion": 1,
        "host": env.host,
        "user": env.user,
        "port": env.port,
        "repository": {"label": LIVE_REPOSITORY_LABEL, "path": env.repo_path},
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_else(|error| {
        panic!("live_remote: failed to encode the connect intent: {error}")
    });
    decode_remote_connect_intent(&bytes)
        .unwrap_or_else(|error| panic!("live_remote: connect intent failed validation: {error:?}"))
}

fn connect_config(
    env: &LiveEnv,
    ssh_binary: &Path,
    artifacts: &[Arc<VerifiedDaemonArtifact>],
) -> SshConnectConfig {
    SshConnectConfig {
        ssh_binary: ssh_binary.to_path_buf(),
        known_hosts: env.known_hosts.clone(),
        artifacts: artifacts.to_vec(),
        client_version: ProtocolText::try_from(CLIENT_VERSION.to_owned()).unwrap_or_else(|error| {
            panic!("live_remote: invalid client version literal: {error:?}")
        }),
        limits: TransportLimits::default(),
    }
}

fn parse_show_ref(output: &str) -> BTreeMap<String, String> {
    let mut refs = BTreeMap::new();
    for line in output.lines() {
        let Some((sha, name)) = line.split_once(' ') else { continue };
        // `show-ref -d` peels an annotated tag onto a trailing `^{}` line;
        // a commit-graph node is a commit, so the peeled sha wins. NGG-241.
        let name = name.strip_suffix("^{}").unwrap_or(name);
        refs.insert(name.to_owned(), sha.to_owned());
    }
    refs
}

fn parse_porcelain_paths(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter(|line| line.len() > 3)
        .map(|line| {
            line[3..].rsplit(" -> ").next().unwrap_or(&line[3..]).trim_matches('"').to_owned()
        })
        .collect()
}

fn expect_commit_graph(result: RepositoryResult) -> Vec<CommitNode> {
    let RepositoryResult::Read(read_result) = result else {
        panic!("live_remote: get_commit_graph returned a Mutation result, not a Read result");
    };
    read_result.into_commit_graph().unwrap_or_else(|error| {
        panic!("live_remote: get_commit_graph result did not match: {error:?}")
    })
}

fn expect_status(result: RepositoryResult) -> RepositoryStatus {
    let RepositoryResult::Read(read_result) = result else {
        panic!("live_remote: get_repository_status returned a Mutation result, not a Read result");
    };
    read_result.into_status().unwrap_or_else(|error| {
        panic!("live_remote: get_repository_status result did not match: {error:?}")
    })
}

fn expect_branches(result: RepositoryResult) -> Vec<BranchRef> {
    let RepositoryResult::Read(read_result) = result else {
        panic!("live_remote: list_branches returned a Mutation result, not a Read result");
    };
    read_result.into_branches().unwrap_or_else(|error| {
        panic!("live_remote: list_branches result did not match: {error:?}")
    })
}

async fn typed_read(
    client: &RemoteClient<RepositoryOperation, RepositoryResult>,
    grant: &RemoteGrantId,
    operation: ReadOperation,
) -> (RepositoryResult, Duration) {
    let label = operation.command_name();
    let started = Instant::now();
    let response = client.request(grant.clone(), RepositoryOperation::Read(operation)).await;
    let elapsed = started.elapsed();
    match response {
        Ok(RpcResponse::Success(success)) => (success.result, elapsed),
        Ok(RpcResponse::Failure(failure)) => {
            panic!("live_remote: {label} returned a typed RPC failure: {failure:?}")
        }
        Err(error) => panic!("live_remote: {label} transport failed: {error:?}"),
    }
}

async fn drain_initial_invalidation(invalidations: &mut providers_remote::ClientInvalidations) {
    match tokio::time::timeout(INVALIDATION_WAIT, invalidations.next()).await {
        Ok(Ok(event)) => {
            assert_eq!(
                event.kind,
                InvalidationKind::Changed,
                "live_remote: the initial remote watch event must be Changed, got {event:?}"
            );
        }
        Ok(Err(error)) => panic!("live_remote: initial invalidation stream failed: {error:?}"),
        Err(_) => panic!(
            "live_remote: no initial invalidation arrived within {INVALIDATION_WAIT:?}; \
             see crates/daemon-binding/src/watch_binding.rs the epoch-establishing publish"
        ),
    }
}

async fn shutdown_parts(parts: RemoteConnectionParts<RepositoryOperation, RepositoryResult>) {
    let RemoteConnectionParts { client, tunnel, daemon } = parts;
    if let Err(error) = client.shutdown().await {
        eprintln!("live_remote: client shutdown warning: {error:?}");
    }
    if let Err(error) = tunnel.shutdown().await {
        eprintln!("live_remote: tunnel shutdown warning: {error:?}");
    }
    if let Err(error) = daemon.shutdown().await {
        eprintln!("live_remote: daemon shutdown warning: {error:?}");
    }
}

#[tokio::test]
#[ignore]
async fn production_connect_path_reaches_typed_rpc_and_matches_independent_ssh_ground_truth() {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key);
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);

    let staging = SshStagingConfig {
        ssh_binary: ssh_binary.clone(),
        known_hosts: env.known_hosts.clone(),
        intent: intent.clone(),
    };
    let capabilities = discover_ssh_host(&staging)
        .await
        .unwrap_or_else(|error| panic!("live_remote: discover_ssh_host failed: {error:?}"));
    assert!(
        artifacts.iter().any(|artifact| artifact.manifest().target() == capabilities.target()),
        "live_remote: {DAEMON_BUNDLE} has no artifact for the discovered host target {:?}",
        capabilities.target()
    );

    let config = connect_config(&env, &ssh_binary, &artifacts);
    let owned = match connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent).await {
        Ok(owned) => owned,
        Err(error) => panic!(
            "live_remote: connect_owned_remote failed on the production path \
             (discover_ssh_host -> stage_daemon -> prepare_and_launch -> tunnel -> authenticate): {error:?}"
        ),
    };

    assert_eq!(
        owned.catalog().repositories().len(),
        1,
        "live_remote: expected exactly one granted repository, got {:?}",
        owned.catalog().repositories()
    );
    let Some(binding) = owned.catalog().repositories().first() else {
        panic!("live_remote: catalog had no repository binding after asserting len() == 1");
    };
    assert_eq!(binding.label().as_str(), LIVE_REPOSITORY_LABEL);
    let grant = binding.grant_id().clone();

    let expected_head = ssh_git(&env, &ssh_binary, "rev-parse HEAD").await;
    let expected_count: usize =
        ssh_git(&env, &ssh_binary, "rev-list --count HEAD").await.parse().unwrap_or_else(|error| {
            panic!("live_remote: rev-list --count HEAD was not a usize: {error}")
        });
    let expected_refs = parse_show_ref(&ssh_git(&env, &ssh_binary, "show-ref -d").await);
    let expected_status_paths =
        parse_porcelain_paths(&ssh_git(&env, &ssh_binary, "status --porcelain").await);

    let client =
        owned.client().unwrap_or_else(|error| panic!("live_remote: client() failed: {error:?}"));

    let mut graph_samples = Vec::with_capacity(RPC_SAMPLES);
    let mut nodes = Vec::new();
    for _ in 0..RPC_SAMPLES {
        let (result, elapsed) =
            typed_read(client, &grant, ReadOperation::CommitGraph { seed_filter: None }).await;
        graph_samples.push(elapsed);
        nodes = expect_commit_graph(result);
    }
    let graph_average = graph_samples.iter().sum::<Duration>() / RPC_SAMPLES as u32;
    println!(
        "live_remote: get_commit_graph latency samples={RPC_SAMPLES} values={graph_samples:?} \
         average={graph_average:?} target={RPC_TARGET_MS}ms (NGG-241, unproven for this VM)"
    );
    let expected_node_population = expected_count.min(5_000);
    assert_eq!(
        nodes.len(),
        expected_node_population,
        "live_remote: commit graph node count {} != expected {} (rev-list --count HEAD={expected_count}, \
         5000-node window)",
        nodes.len(),
        expected_node_population
    );
    assert!(
        !nodes.is_empty(),
        "live_remote: commit graph must be non-empty for a populated fixture repo"
    );
    assert!(
        nodes.iter().any(|node| node.sha == expected_head),
        "live_remote: commit graph does not contain HEAD {expected_head}; graph shas: {:?}",
        nodes.iter().map(|node| &node.sha).collect::<Vec<_>>()
    );

    let mut status_samples = Vec::with_capacity(RPC_SAMPLES);
    let mut status = None;
    for _ in 0..RPC_SAMPLES {
        let (result, elapsed) = typed_read(client, &grant, ReadOperation::Status {}).await;
        status_samples.push(elapsed);
        status = Some(expect_status(result));
    }
    let status_average = status_samples.iter().sum::<Duration>() / RPC_SAMPLES as u32;
    println!(
        "live_remote: get_repository_status latency samples={RPC_SAMPLES} values={status_samples:?} \
         average={status_average:?} target={RPC_TARGET_MS}ms (NGG-241, unproven for this VM)"
    );
    let Some(status) = status else { panic!("live_remote: status never sampled") };
    assert_eq!(
        status.head_sha.as_deref(),
        Some(expected_head.as_str()),
        "live_remote: repository status head_sha {:?} != ssh ground truth {expected_head}",
        status.head_sha
    );
    let actual_status_paths: BTreeSet<String> =
        status.entries.iter().map(|entry| entry.path.clone()).collect();
    assert_eq!(
        actual_status_paths, expected_status_paths,
        "live_remote: status entry paths differ from `git status --porcelain` ground truth"
    );

    let (result, _elapsed) = typed_read(client, &grant, ReadOperation::Branches {}).await;
    let branches = expect_branches(result);
    assert!(
        !branches.is_empty(),
        "live_remote: list_branches must be non-empty for a populated fixture repo"
    );
    for branch in &branches {
        let expected_sha = expected_refs.get(&branch.full_name);
        assert_eq!(
            expected_sha.map(String::as_str),
            Some(branch.target_sha.as_str()),
            "live_remote: branch {} target_sha {} != `git show-ref` ground truth {:?}",
            branch.full_name,
            branch.target_sha,
            expected_sha
        );
    }

    let parts = owned.into_parts().unwrap_or_else(|error| {
        panic!("live_remote: into_parts() failed after assertions: {error:?}")
    });
    shutdown_parts(parts).await;
}

#[tokio::test]
#[ignore]
async fn killed_remote_daemon_process_ends_the_client_driver_and_a_fresh_connect_recovers() {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key);
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);

    let config = connect_config(&env, &ssh_binary, &artifacts);
    let owned =
        connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent.clone())
            .await
            .unwrap_or_else(|error| {
                panic!("live_remote: initial connect_owned_remote failed: {error:?}")
            });
    let grant = owned
        .catalog()
        .repositories()
        .first()
        .unwrap_or_else(|| panic!("live_remote: catalog had no repository binding"))
        .grant_id()
        .clone();
    let RemoteConnectionParts { client, tunnel, mut daemon } = owned
        .into_parts()
        .unwrap_or_else(|error| panic!("live_remote: into_parts() failed: {error:?}"));
    assert!(
        daemon.is_running(),
        "live_remote: daemon must be observed running before it is killed"
    );

    // NGG-241 item 13: production has no persistent install and no auto-
    // redeploy loop yet, so "self-healing" here is the actual exposed
    // behavior: the driver ends, and a fresh connect_owned_remote recovers.
    ssh_exec(&env, &ssh_binary, "pkill -f 'gitvane-daemon --serve-owned'").await;

    match tokio::time::timeout(Duration::from_secs(30), daemon.wait_for_exit()).await {
        Ok(Ok(code)) => println!("live_remote: killed daemon observed exit code {code:?}"),
        Ok(Err(error)) => panic!("live_remote: wait_for_exit failed after kill: {error:?}"),
        Err(_) => panic!("live_remote: daemon.is_running() stayed true 30s after the remote kill"),
    }
    assert!(
        !daemon.is_running(),
        "live_remote: daemon must observably stop running after the remote kill"
    );

    let post_kill =
        client.request(grant.clone(), RepositoryOperation::Read(ReadOperation::Status {})).await;
    assert!(
        post_kill.is_err(),
        "live_remote: a request after the remote daemon died must fail closed, got {post_kill:?}"
    );

    if let Err(error) = tunnel.shutdown().await {
        eprintln!("live_remote: dead-daemon tunnel shutdown warning: {error:?}");
    }
    if let Err(error) = client.shutdown().await {
        eprintln!("live_remote: dead-daemon client shutdown warning: {error:?}");
    }
    if let Err(error) = daemon.shutdown().await {
        eprintln!("live_remote: already-exited daemon shutdown warning: {error:?}");
    }

    let recovered_config = connect_config(&env, &ssh_binary, &artifacts);
    let recovered =
        connect_owned_remote::<RepositoryOperation, RepositoryResult>(recovered_config, intent)
            .await
            .unwrap_or_else(|error| {
                panic!("live_remote: reconnect after daemon death failed: {error:?}")
            });
    let recovered_grant = recovered
        .catalog()
        .repositories()
        .first()
        .unwrap_or_else(|| panic!("live_remote: recovered catalog had no repository binding"))
        .grant_id()
        .clone();
    let recovered_client = recovered
        .client()
        .unwrap_or_else(|error| panic!("live_remote: recovered client() failed: {error:?}"));
    let (_result, _elapsed) =
        typed_read(recovered_client, &recovered_grant, ReadOperation::Status {}).await;
    let parts = recovered
        .into_parts()
        .unwrap_or_else(|error| panic!("live_remote: recovered into_parts() failed: {error:?}"));
    shutdown_parts(parts).await;
}

#[tokio::test]
#[ignore]
async fn each_connect_reprovisions_from_scratch_so_a_deleted_daemon_binary_cannot_block_recovery() {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key);
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);

    let config = connect_config(&env, &ssh_binary, &artifacts);
    let owned =
        connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent.clone())
            .await
            .unwrap_or_else(|error| {
                panic!("live_remote: first connect_owned_remote failed: {error:?}")
            });
    let parts = owned
        .into_parts()
        .unwrap_or_else(|error| panic!("live_remote: into_parts() failed: {error:?}"));
    shutdown_parts(parts).await;

    // ssh_bootstrap.rs supervise_prepared calls StagedDaemon::cleanup() right
    // after a successful launch, so no `.gitvane-stage-*` directory nor a
    // fixed `~/.gitvane/bin/gitvane-daemon` install should survive a session.
    let leftovers =
        ssh_exec(&env, &ssh_binary, "ls -a ~ | grep -c '^\\.gitvane-stage-' || true").await;
    assert_eq!(
        leftovers, "0",
        "live_remote: expected no leftover .gitvane-stage-* directory after a clean session, found {leftovers}"
    );
    let fixed_install = ssh_exec(
        &env,
        &ssh_binary,
        "test -e ~/.gitvane/bin/gitvane-daemon && echo present || echo absent",
    )
    .await;
    assert_eq!(
        fixed_install, "absent",
        "live_remote: no fixed ~/.gitvane/bin/gitvane-daemon install is expected to exist in this design"
    );

    let second_config = connect_config(&env, &ssh_binary, &artifacts);
    let recovered = connect_owned_remote::<RepositoryOperation, RepositoryResult>(second_config, intent)
        .await
        .unwrap_or_else(|error| {
            panic!("live_remote: a fresh connect after a fully cleaned-up session must reprovision: {error:?}")
        });
    let recovered_parts = recovered
        .into_parts()
        .unwrap_or_else(|error| panic!("live_remote: second into_parts() failed: {error:?}"));
    shutdown_parts(recovered_parts).await;
}

#[tokio::test]
#[ignore]
async fn external_git_commit_over_ssh_surfaces_a_repository_invalidation_and_prints_delivery_latency(
) {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key);
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);

    let config = connect_config(&env, &ssh_binary, &artifacts);
    let owned = connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent)
        .await
        .unwrap_or_else(|error| panic!("live_remote: connect_owned_remote failed: {error:?}"));
    let RemoteConnectionParts { mut client, tunnel, daemon } = owned
        .into_parts()
        .unwrap_or_else(|error| panic!("live_remote: into_parts() failed: {error:?}"));
    let Some(mut invalidations) = client.take_invalidations() else {
        panic!("live_remote: take_invalidations() returned None; a watch must already be attached");
    };
    drain_initial_invalidation(&mut invalidations).await;

    let branch = ssh_git(&env, &ssh_binary, "symbolic-ref --short HEAD").await;
    let expected_ref = format!("refs/heads/{branch}");

    let started = Instant::now();
    ssh_git(&env, &ssh_binary, "commit --allow-empty -m gitvane-live-acceptance-commit").await;
    let event = match tokio::time::timeout(INVALIDATION_WAIT, invalidations.next()).await {
        Ok(Ok(event)) => event,
        Ok(Err(error)) => {
            panic!("live_remote: invalidation stream failed after the commit: {error:?}")
        }
        Err(_) => panic!(
            "live_remote: no invalidation arrived within {INVALIDATION_WAIT:?} of the commit"
        ),
    };
    let latency = started.elapsed();
    println!(
        "live_remote: git commit -> RepositoryChangeEvent delivery latency={latency:?} \
         target={INVALIDATION_TARGET_MS}ms (NGG-242)"
    );

    let expected_head = ssh_git(&env, &ssh_binary, "rev-parse HEAD").await;
    let RepositoryInvalidation { head_oid, updated_refs, .. } = event;
    let Some(actual_head) = head_oid.clone() else {
        panic!("live_remote: invalidation after a commit carried no head_oid: {head_oid:?}")
    };
    assert_eq!(
        actual_head, expected_head,
        "live_remote: invalidation head_oid {actual_head} != `git rev-parse HEAD` ground truth {expected_head}"
    );
    assert!(
        updated_refs.iter().any(|reference| reference == &expected_ref),
        "live_remote: invalidation updated_refs {updated_refs:?} did not include the committed ref {expected_ref}"
    );

    shutdown_parts(RemoteConnectionParts { client, tunnel, daemon }).await;
}

#[tokio::test]
#[ignore]
async fn burst_of_working_tree_edits_coalesces_into_a_bounded_number_of_invalidations() {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key);
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);

    let tracked = ssh_git(&env, &ssh_binary, "ls-files").await;
    let tracked: Vec<&str> = tracked.lines().collect();
    assert!(
        tracked.len() >= MIN_BURST_FILES,
        "live_remote: fixture repo at {} has {} tracked files, need >= {MIN_BURST_FILES} to prove \
         coalescing rather than restate a small count; provision more (tools/remote-vm/vm, \
         FIXTURE_TRACKED_FILE_COUNT)",
        env.repo_path,
        tracked.len()
    );
    let burst_size = tracked.len().min(MAX_BURST_FILES);
    let burst_files = &tracked[..burst_size];

    let config = connect_config(&env, &ssh_binary, &artifacts);
    let owned = connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent)
        .await
        .unwrap_or_else(|error| panic!("live_remote: connect_owned_remote failed: {error:?}"));
    let RemoteConnectionParts { mut client, tunnel, daemon } = owned
        .into_parts()
        .unwrap_or_else(|error| panic!("live_remote: into_parts() failed: {error:?}"));
    let Some(mut invalidations) = client.take_invalidations() else {
        panic!("live_remote: take_invalidations() returned None; a watch must already be attached");
    };
    drain_initial_invalidation(&mut invalidations).await;

    let script: String =
        burst_files.iter().map(|file| format!("printf x >> {} ; ", shell_quote(file))).collect();
    let remote_command = format!("cd {} && {script}", shell_quote(&env.repo_path));
    ssh_exec(&env, &ssh_binary, &remote_command).await;

    let mut events = Vec::new();
    loop {
        match tokio::time::timeout(BURST_QUIET_WINDOW, invalidations.next()).await {
            Ok(Ok(event)) => events.push(event),
            Ok(Err(error)) => {
                panic!("live_remote: invalidation stream failed mid-burst: {error:?}")
            }
            Err(_) => break,
        }
        if events.len() > burst_size {
            panic!(
                "live_remote: received more invalidations ({}) than edited files ({burst_size}); \
                 coalescing is not working",
                events.len()
            );
        }
    }
    println!(
        "live_remote: burst of {burst_size} tracked-file edits coalesced into {} invalidation(s) \
         (50ms remote debounce, NGG-242)",
        events.len()
    );
    assert!(!events.is_empty(), "live_remote: the burst must produce at least one invalidation");
    assert!(
        events.len() < burst_size,
        "live_remote: {} invalidations for {burst_size} edited files is not bounded coalescing",
        events.len()
    );

    ssh_git(&env, &ssh_binary, "checkout -- .").await;
    shutdown_parts(RemoteConnectionParts { client, tunnel, daemon }).await;
}
