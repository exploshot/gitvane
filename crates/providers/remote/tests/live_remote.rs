#![cfg(target_os = "linux")]

// Live-host acceptance for NGG-241/NGG-242 (guest fixture: NGG-267).

use providers_remote::{
    RemoteClient, RemoteConnectionParts, SshConnectConfig, SshStagingConfig, TransportLimits,
    VerifiedDaemonArtifact, connect_owned_remote, discover_ssh_host, verify_daemon_artifact_bundle,
};
use shared_errors::DaemonArtifactError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::{RemoteConnectIntent, decode_remote_connect_intent};
use shared_types::remote_protocol::{ProtocolText, RemoteGrantId, RpcResponse};
use shared_types::{BranchRef, CommitNode, RepositoryStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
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
const RPC_SAMPLES: usize = 100;
const RPC_TARGET_MS: u64 = 50;
const RPC_P99_TARGET_MS: u64 = 200;
const TAILSCALE_BENCHMARK: &str = "GITVANE_LIVE_TAILSCALE_BENCHMARK";
const STATUS_DIRTY_MODIFIED_FILE: &str = "f.txt";
const STATUS_DIRTY_STAGED_FILE: &str = "corpus/file-1.txt";
const STATUS_DIRTY_UNTRACKED_FILE: &str = "live-remote-untracked.txt";
const EXPECTED_STATUS_FLOOR: usize = 3;
// tools/remote-vm/vm FIXTURE_TAG; peeled via `show-ref -d`'s `^{}` line.
const FIXTURE_ANNOTATED_TAG_REF: &str = "refs/tags/v1.0.0";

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
        if let Ok(metadata) = candidate.metadata()
            && candidate.is_absolute()
            && metadata.is_file()
            && metadata.permissions().mode() & 0o111 != 0
        {
            return candidate;
        }
    }
    panic!("live_remote: no executable `ssh` was found on PATH={path_var:?}");
}

fn parse_agent_line(output: &str, name: &str) -> String {
    output
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('=')?.split(';').next())
        .unwrap_or_else(|| panic!("live_remote: ssh-agent output had no {name}: {output:?}"))
        .to_owned()
}

static SSH_AGENT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct LiveSshAgent {
    _lock: tokio::sync::MutexGuard<'static, ()>,
    previous_sock: Option<OsString>,
    previous_pid: Option<OsString>,
    active: Option<(String, String)>,
}

impl Drop for LiveSshAgent {
    fn drop(&mut self) {
        if let Some((sock, pid)) = &self.active {
            let result = std::process::Command::new("ssh-agent")
                .arg("-k")
                .env("SSH_AUTH_SOCK", sock)
                .env("SSH_AGENT_PID", pid)
                .output();
            if !matches!(&result, Ok(output) if output.status.success()) {
                eprintln!("live_remote: ssh-agent cleanup failed: {result:?}");
            }
            unsafe {
                match &self.previous_sock {
                    Some(value) => std::env::set_var("SSH_AUTH_SOCK", value),
                    None => std::env::remove_var("SSH_AUTH_SOCK"),
                }
                match &self.previous_pid {
                    Some(value) => std::env::set_var("SSH_AGENT_PID", value),
                    None => std::env::remove_var("SSH_AGENT_PID"),
                }
            }
        }
    }
}

async fn load_identity(key: &Path) -> LiveSshAgent {
    let mut agent = LiveSshAgent {
        _lock: SSH_AGENT_LOCK.lock().await,
        previous_sock: std::env::var_os("SSH_AUTH_SOCK"),
        previous_pid: std::env::var_os("SSH_AGENT_PID"),
        active: None,
    };
    let output = std::process::Command::new("ssh-agent")
        .arg("-s")
        .output()
        .unwrap_or_else(|error| panic!("live_remote: failed to spawn ssh-agent: {error}"));
    if !output.status.success() {
        panic!("live_remote: ssh-agent exited with {:?}", output.status);
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let sock = parse_agent_line(&text, "SSH_AUTH_SOCK");
    let pid = parse_agent_line(&text, "SSH_AGENT_PID");
    agent.active = Some((sock.clone(), pid.clone()));
    unsafe {
        std::env::set_var("SSH_AUTH_SOCK", &sock);
        std::env::set_var("SSH_AGENT_PID", &pid);
    }
    let added = std::process::Command::new("ssh-add")
        .arg(key)
        .env("SSH_AUTH_SOCK", &sock)
        .status()
        .unwrap_or_else(|error| panic!("live_remote: failed to spawn ssh-add: {error}"));
    if !added.success() {
        panic!("live_remote: `ssh-add {key:?}` exited with {added:?}");
    }
    agent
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
    command.kill_on_drop(true);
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

// NGG-241 (M9): populates a modified-tracked, staged, and untracked path so
// the status ground-truth comparison exercises a non-empty set.
async fn dirty_status_fixture(env: &LiveEnv, ssh_binary: &Path) {
    let command = format!(
        "cd {repo} && echo gitvane-live-remote-dirty >> {modified} && printf x >> {staged} \
         && git add -- {staged} && printf x > {untracked}",
        repo = shell_quote(&env.repo_path),
        modified = shell_quote(STATUS_DIRTY_MODIFIED_FILE),
        staged = shell_quote(STATUS_DIRTY_STAGED_FILE),
        untracked = shell_quote(STATUS_DIRTY_UNTRACKED_FILE),
    );
    ssh_exec(env, ssh_binary, &command).await;
}

async fn restore_status_fixture(env: &LiveEnv, ssh_binary: &Path) {
    let command = format!(
        "cd {repo} && git checkout HEAD -- {modified} {staged} && rm -f {untracked}",
        repo = shell_quote(&env.repo_path),
        modified = shell_quote(STATUS_DIRTY_MODIFIED_FILE),
        staged = shell_quote(STATUS_DIRTY_STAGED_FILE),
        untracked = shell_quote(STATUS_DIRTY_UNTRACKED_FILE),
    );
    ssh_exec(env, ssh_binary, &command).await;
}

fn verify_artifacts(bundle: &Path) -> Vec<Arc<VerifiedDaemonArtifact>> {
    let mut artifacts = Vec::new();
    let mut mismatches = Vec::new();
    for target in [
        DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        DaemonArtifactTarget::Aarch64AppleDarwin,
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

struct FixtureDeploymentConsent;

impl providers_remote::DaemonDeploymentConsent for FixtureDeploymentConsent {
    fn evaluate(
        &self,
        _: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), shared_errors::RemoteConnectError> {
        Ok(())
    }
}

fn live_consent_token(
    intent: &RemoteConnectIntent,
    artifact: &Arc<VerifiedDaemonArtifact>,
) -> providers_remote::DeploymentConsentToken {
    live_consent_token_for_host(intent, artifact, intent.host())
}

fn live_consent_token_for_host(
    intent: &RemoteConnectIntent,
    artifact: &Arc<VerifiedDaemonArtifact>,
    host: &str,
) -> providers_remote::DeploymentConsentToken {
    let target = shared_types::remote_consent::RemoteDeploymentTarget::new(
        host.to_owned(),
        intent.user().map(str::to_owned),
        intent.port(),
    )
    .unwrap_or_else(|error| panic!("live_remote: fixture consent target rejected: {error}"));
    let request =
        providers_remote::daemon_deployment_consent_request(target, std::slice::from_ref(artifact))
            .unwrap_or_else(|error| {
                panic!("live_remote: fixture consent request rejected: {error}")
            });
    providers_remote::DaemonDeploymentConsent::authorize(&FixtureDeploymentConsent, &request)
        .unwrap_or_else(|error| panic!("live_remote: fixture consent must authorize: {error}"))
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
        rejected_artifacts: Vec::new(),
        client_version: ProtocolText::try_from(CLIENT_VERSION.to_owned()).unwrap_or_else(|error| {
            panic!("live_remote: invalid client version literal: {error:?}")
        }),
        limits: TransportLimits::default(),
        consent: Arc::new(FixtureDeploymentConsent),
    }
}

// NGG-241: serializes the tests that read or mutate the shared fixture repo
// (production_connect_path_*, external_git_commit_*, burst_of_*) so they can
// never interleave, however the suite is invoked.
static FIXTURE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn expect_commit_graph(result: RepositoryResult) -> Arc<Vec<CommitNode>> {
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

fn latency_percentile(samples: &[Duration], percentile: usize) -> Duration {
    assert!(!samples.is_empty());
    assert!((1..=100).contains(&percentile));
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    let index = (ordered.len() * percentile).div_ceil(100) - 1;
    ordered[index]
}

fn assert_tailscale_latency(label: &str, samples: &[Duration]) {
    if std::env::var_os(TAILSCALE_BENCHMARK).is_none() {
        return;
    }
    assert_eq!(samples.len(), RPC_SAMPLES);
    let p50 = latency_percentile(samples, 50);
    let p99 = latency_percentile(samples, 99);
    println!("live_remote: {label} Tailscale p50={p50:?} p99={p99:?}");
    assert!(p50 < Duration::from_millis(RPC_TARGET_MS));
    assert!(p99 < Duration::from_millis(RPC_P99_TARGET_MS));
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
    let _agent = load_identity(&env.ssh_key).await;
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);
    let _fixture = FIXTURE_LOCK.lock().await;

    let staging = SshStagingConfig {
        ssh_binary: ssh_binary.clone(),
        known_hosts: env.known_hosts.clone(),
        intent: intent.clone(),
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
    };
    let consent_artifact = artifacts
        .first()
        .unwrap_or_else(|| panic!("live_remote: {DAEMON_BUNDLE} has no verified artifacts"));
    let capabilities = discover_ssh_host(&staging, &live_consent_token(&intent, consent_artifact))
        .await
        .unwrap_or_else(|error| panic!("live_remote: discover_ssh_host failed: {error:?}"));
    assert!(
        artifacts.iter().any(|artifact| artifact.manifest().target() == capabilities.target()),
        "live_remote: {DAEMON_BUNDLE} has no artifact for the discovered host target {:?}",
        capabilities.target()
    );

    let config = connect_config(&env, &ssh_binary, &artifacts);
    let owned = match connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent)
        .await
    {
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

    dirty_status_fixture(&env, &ssh_binary).await;
    let expected_status_paths =
        parse_porcelain_paths(&ssh_git(&env, &ssh_binary, "status --porcelain").await);
    assert!(
        expected_status_paths.len() >= EXPECTED_STATUS_FLOOR,
        "live_remote: expected_status_paths ground truth has {} entries, need >= \
         {EXPECTED_STATUS_FLOOR} (dirty_status_fixture creates exactly {EXPECTED_STATUS_FLOOR}: \
         a modified tracked file, a staged file, and an untracked file); an empty ground truth \
         must never satisfy the comparison below",
        expected_status_paths.len()
    );

    let client =
        owned.client().unwrap_or_else(|error| panic!("live_remote: client() failed: {error:?}"));

    let mut graph_samples = Vec::with_capacity(RPC_SAMPLES);
    let mut nodes = Arc::new(Vec::new());
    for _ in 0..RPC_SAMPLES {
        let (result, elapsed) =
            typed_read(client, &grant, ReadOperation::CommitGraph { seed_filter: None }).await;
        graph_samples.push(elapsed);
        nodes = expect_commit_graph(result);
    }
    let graph_average = graph_samples.iter().sum::<Duration>() / RPC_SAMPLES as u32;
    assert_tailscale_latency("get_commit_graph", &graph_samples);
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
    assert_tailscale_latency("get_repository_status", &status_samples);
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
    restore_status_fixture(&env, &ssh_binary).await;

    let (result, _elapsed) = typed_read(client, &grant, ReadOperation::Branches {}).await;
    let branches = expect_branches(result);
    assert!(
        !branches.is_empty(),
        "live_remote: list_branches must be non-empty for a populated fixture repo"
    );

    let actual_head_refs: BTreeSet<&str> = branches
        .iter()
        .map(|branch| branch.full_name.as_str())
        .filter(|full_name| full_name.starts_with("refs/heads/"))
        .collect();
    let expected_head_refs: BTreeSet<&str> = expected_refs
        .keys()
        .map(String::as_str)
        .filter(|full_name| full_name.starts_with("refs/heads/"))
        .collect();
    assert_eq!(
        actual_head_refs, expected_head_refs,
        "live_remote: list_branches refs/heads/* {actual_head_refs:?} != \
         `git show-ref` ground truth {expected_head_refs:?} (a dropped or extra branch)"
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

    let expected_tag_commit = expected_refs.get(FIXTURE_ANNOTATED_TAG_REF).unwrap_or_else(|| {
        panic!(
            "live_remote: ground truth `git show-ref -d` did not resolve \
             {FIXTURE_ANNOTATED_TAG_REF}; cannot prove the ^{{}} peel precedence"
        )
    });
    let Some(tag_branch) =
        branches.iter().find(|branch| branch.full_name == FIXTURE_ANNOTATED_TAG_REF)
    else {
        panic!(
            "live_remote: list_branches dropped the annotated tag {FIXTURE_ANNOTATED_TAG_REF}; \
             the ^{{}} peel path in parse_show_ref/collect_tags is unexercised"
        );
    };
    assert_eq!(
        tag_branch.target_sha.as_str(),
        expected_tag_commit.as_str(),
        "live_remote: list_branches reports {FIXTURE_ANNOTATED_TAG_REF} target_sha {} but \
         `git show-ref -d`'s peeled commit is {expected_tag_commit}",
        tag_branch.target_sha
    );

    let parts = owned.into_parts().unwrap_or_else(|error| {
        panic!("live_remote: into_parts() failed after assertions: {error:?}")
    });
    shutdown_parts(parts).await;
}
