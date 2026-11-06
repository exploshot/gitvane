#![cfg(target_os = "linux")]
// Live-host acceptance for NGG-241/NGG-242 (guest fixture: NGG-267).
// Live SSH cases are ignored; timing regressions run without a host.

use providers_remote::{
    RemoteClient, RemoteConnectionParts, SshConnectConfig, SshStagingConfig, TransportLimits,
    VerifiedDaemonArtifact, connect_owned_remote, discover_ssh_host, prepare_and_launch,
    stage_daemon, verify_daemon_artifact_bundle,
};
use shared_errors::DaemonArtifactError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::{RemoteConnectIntent, decode_remote_connect_intent};
use shared_types::remote_events::{InvalidationKind, RepositoryInvalidation};
use shared_types::remote_protocol::{ProtocolText, RemoteGrantId, RpcResponse};
use shared_types::{BranchRef, CommitNode, RepositoryStatus, Signature};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_runtime::reads::{ReadOperation, ReadResult};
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
const INVALIDATION_TARGET_MS: u64 = 150;
const INVALIDATION_WAIT: Duration = Duration::from_secs(15);
const BURST_QUIET_WINDOW: Duration = Duration::from_millis(750);
const MAX_BURST_FILES: usize = 500;
const MIN_BURST_FILES: usize = 200;
// Mirrors repository_watch.rs REMOTE_SETTLE_INTERVAL (private there): the
// quiet gap that ends a burst early, so it bounds worst-case flush spacing.
const REMOTE_SETTLE_INTERVAL: Duration = Duration::from_millis(10);
// SSH/network scheduling jitter beyond the ideal coalescing-window count.
const BURST_COALESCE_SLACK_WINDOWS: u32 = 3;

const STATUS_DIRTY_MODIFIED_FILE: &str = "f.txt";
const STATUS_DIRTY_STAGED_FILE: &str = "corpus/file-1.txt";
const STATUS_DIRTY_UNTRACKED_FILE: &str = "live-remote-untracked.txt";
const EXPECTED_STATUS_FLOOR: usize = 3;
// tools/remote-vm/vm FIXTURE_TAG; peeled via `show-ref -d`'s `^{}` line.
const FIXTURE_ANNOTATED_TAG_REF: &str = "refs/tags/v1.0.0";

const STAGE_LEFTOVER_PATTERN: &str = "^\\.gitvane-stage-";
const STAGE_LEFTOVER_CONTROL_NAME: &str = ".gitvane-stage-live-remote-control";
const DENIED_CONSENT_HOST: &str = "consent-denied.invalid";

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

// NGG-241 (L14): count of `~/.gitvane-stage-*` leftovers, positive-controlled
// by the caller before it is trusted to detect a real one.
async fn count_stage_leftovers(env: &LiveEnv, ssh_binary: &Path) -> String {
    ssh_exec(env, ssh_binary, &format!("ls -a ~ | grep -c '{STAGE_LEFTOVER_PATTERN}' || true"))
        .await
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

#[test]
fn commit_graph_read_preserves_shared_nodes() {
    let signature = Signature {
        name: "fixture".to_string(),
        email: "fixture@example.test".to_string(),
        timestamp: 1,
        offset_minutes: 0,
    };
    let nodes = Arc::new(vec![CommitNode {
        sha: "a".repeat(40),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: "fixture".to_string(),
        body: None,
    }]);
    let result = RepositoryResult::Read(ReadResult::CommitGraph(Arc::clone(&nodes)));

    assert_eq!(nodes.len(), 1);
    assert!(Arc::ptr_eq(&nodes, &expect_commit_graph(result)));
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

#[test]
fn latency_percentiles_use_nearest_rank_and_include_the_tail() {
    let samples: Vec<_> = (1..=100).rev().map(Duration::from_millis).collect();
    assert_eq!(samples.len(), RPC_SAMPLES);
    assert_eq!(latency_percentile(&samples, 50), Duration::from_millis(50));
    assert_eq!(latency_percentile(&samples, 99), Duration::from_millis(99));
}

// NGG-268: timestamp stream observation without waiting for SSH exit.
async fn measure_command_and_event<C, E>(
    command: impl Future<Output = C>,
    event: impl Future<Output = E>,
) -> Result<((C, Duration), (E, Duration)), tokio::time::error::Elapsed> {
    let started = Instant::now();
    tokio::time::timeout(INVALIDATION_WAIT, async {
        let (event, command) = tokio::join!(
            biased;
            async {
                let result = event.await;
                (result, started.elapsed())
            },
            async {
                let result = command.await;
                (result, started.elapsed())
            },
        );
        (command, event)
    })
    .await
}

fn matches_commit_event(
    kind: &InvalidationKind,
    head: Option<&str>,
    updated_refs: &[String],
    previous_head: &str,
    expected_ref: &str,
) -> Result<bool, &'static str> {
    if *kind == InvalidationKind::ResyncRequired {
        return Err("live_remote: terminal resync invalidation cannot prove push delivery");
    }
    Ok(head.is_some_and(|head| head != previous_head)
        && updated_refs.iter().any(|reference| reference == expected_ref))
}

#[tokio::test]
async fn event_observation_does_not_wait_for_command_completion() {
    let (event_observed, wait_for_event) = tokio::sync::oneshot::channel();
    let (command_finished, event_arrived) = tokio::time::timeout(
        INVALIDATION_WAIT,
        measure_command_and_event(
            async { wait_for_event.await.expect("event observation releases command") },
            async { event_observed.send(()).expect("command still waits for event") },
        ),
    )
    .await
    .expect("event and command must be polled concurrently")
    .expect("paired measurement must finish before deadline");
    assert!(event_arrived.1 <= command_finished.1);
}

#[tokio::test]
async fn event_observation_can_follow_command_completion() {
    let (command_finished, wait_for_command) = tokio::sync::oneshot::channel();
    let (command_finished, event_arrived) = tokio::time::timeout(
        INVALIDATION_WAIT,
        measure_command_and_event(
            async { command_finished.send(()).expect("event still waits for command") },
            async { wait_for_command.await.expect("command completion releases event") },
        ),
    )
    .await
    .expect("event and command must be polled concurrently")
    .expect("paired measurement must finish before deadline");
    assert!(command_finished.1 <= event_arrived.1);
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

#[tokio::test]
#[ignore]
async fn killed_remote_daemon_process_ends_the_client_driver_and_a_fresh_connect_recovers() {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key).await;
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

    // No persistent install or auto-redeploy yet, so this proves the actual
    // behavior: driver ends, fresh connect recovers. Killed by THIS daemon's
    // unique runtime dir (socket_path), never a blanket pattern. NGG-241/M7.
    let socket_path = daemon.socket_path().to_owned();
    let Some(runtime_directory) = Path::new(&socket_path).parent().and_then(Path::to_str) else {
        panic!("live_remote: daemon socket_path {socket_path:?} had no parent directory");
    };
    // Verified against ssh_launcher.rs command(): the remote command is
    // `exec '<path>' --serve-owned '<runtime_directory>'`, so this substring
    // is genuinely the daemon's argv shape, not guessed.
    let kill_pattern = format!("--serve-owned {runtime_directory}");
    let quoted_pattern = shell_quote(&kill_pattern);
    // `--` stops pkill/pgrep from parsing the leading `--serve-owned` as an
    // option of their own (that bug produced pgrep(1) usage text on the VM).
    let pre_kill_matches =
        ssh_exec(&env, &ssh_binary, &format!("pgrep -f -- {quoted_pattern} | wc -l")).await;
    assert_ne!(
        pre_kill_matches, "0",
        "live_remote: pgrep -f -- {kill_pattern:?} matched no remote process before the kill; \
         the scoped pattern is wrong, not the daemon's liveness"
    );
    ssh_exec(&env, &ssh_binary, &format!("pkill -f -- {quoted_pattern}")).await;

    match tokio::time::timeout(Duration::from_secs(30), daemon.wait_for_exit()).await {
        Ok(Ok(code)) => println!("live_remote: killed daemon observed exit code {code:?}"),
        Ok(Err(error)) => panic!("live_remote: wait_for_exit failed after kill: {error:?}"),
        Err(_) => panic!(
            "live_remote: pgrep confirmed a live match before the kill, but \
             daemon.is_running() stayed true 30s after pkill signaled it"
        ),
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
    let _agent = load_identity(&env.ssh_key).await;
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

    // NGG-241 (L14): prove the detector can detect before trusting a zero.
    ssh_exec(&env, &ssh_binary, &format!("mkdir -p ~/{STAGE_LEFTOVER_CONTROL_NAME}")).await;
    let control_count = count_stage_leftovers(&env, &ssh_binary).await;
    assert_eq!(
        control_count, "1",
        "live_remote: leftover-stage detector failed its positive control: expected exactly 1 \
         match for ~/{STAGE_LEFTOVER_CONTROL_NAME}, got {control_count}"
    );
    ssh_exec(&env, &ssh_binary, &format!("rmdir ~/{STAGE_LEFTOVER_CONTROL_NAME}")).await;

    // ssh_bootstrap.rs supervise_prepared calls StagedDaemon::cleanup() right
    // after a successful launch, so no `.gitvane-stage-*` directory nor a
    // fixed `~/.gitvane/bin/gitvane-daemon` install should survive a session.
    let leftovers = count_stage_leftovers(&env, &ssh_binary).await;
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
async fn consented_stage_lifecycle_cleans_remote_resources() {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key).await;
    let ssh_binary = discover_ssh_binary();
    let probe = tempfile::tempdir()
        .unwrap_or_else(|error| panic!("live_remote: ssh probe directory failed: {error}"));
    let probe_binary = probe.path().join("ssh");
    let probe_calls = probe.path().join("calls");
    let probe_script = format!(
        "#!/bin/sh\nprintf 'call\\n' >> {}\nexec {} \"$@\"\n",
        shell_quote(&probe_calls.display().to_string()),
        shell_quote(&ssh_binary.display().to_string())
    );
    std::fs::write(&probe_binary, probe_script)
        .unwrap_or_else(|error| panic!("live_remote: ssh probe write failed: {error}"));
    std::fs::set_permissions(&probe_binary, std::fs::Permissions::from_mode(0o700))
        .unwrap_or_else(|error| panic!("live_remote: ssh probe permissions failed: {error}"));
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);
    let consent_artifact = artifacts
        .first()
        .unwrap_or_else(|| panic!("live_remote: {DAEMON_BUNDLE} has no verified artifacts"));
    let consent = live_consent_token(&intent, consent_artifact);
    let staging = SshStagingConfig {
        ssh_binary: probe_binary,
        known_hosts: env.known_hosts.clone(),
        intent: intent.clone(),
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
    };
    let capabilities = discover_ssh_host(&staging, &consent)
        .await
        .unwrap_or_else(|error| panic!("live_remote: consented discovery failed: {error:?}"));
    let artifact = artifacts
        .iter()
        .find(|artifact| artifact.manifest().target() == capabilities.target())
        .cloned()
        .unwrap_or_else(|| panic!("live_remote: no artifact matches the discovered host"));
    let denied_consent = live_consent_token_for_host(&intent, &artifact, DENIED_CONSENT_HOST);
    let calls_before = std::fs::read(&probe_calls)
        .unwrap_or_else(|error| panic!("live_remote: ssh probe read failed: {error}"));
    let denied =
        stage_daemon(staging.clone(), capabilities, Arc::clone(&artifact), &denied_consent).await;
    assert!(
        matches!(denied, Err(shared_errors::RemoteConnectError::ConsentMissing)),
        "live_remote: deployment for an unapproved host must be refused before upload"
    );
    let calls_after = std::fs::read(&probe_calls)
        .unwrap_or_else(|error| panic!("live_remote: ssh probe read failed: {error}"));
    assert_eq!(calls_after, calls_before, "live_remote: denied staging invoked ssh");
    let capabilities = discover_ssh_host(&staging, &consent)
        .await
        .unwrap_or_else(|error| panic!("live_remote: consented rediscovery failed: {error:?}"));
    let staged = stage_daemon(staging, capabilities, artifact, &consent)
        .await
        .unwrap_or_else(|error| panic!("live_remote: consented staging failed: {error:?}"));
    let executable = staged
        .executable_path()
        .unwrap_or_else(|error| panic!("live_remote: staged executable unavailable: {error:?}"));
    let stage_path = Path::new(&executable)
        .parent()
        .unwrap_or_else(|| panic!("live_remote: staged executable has no parent: {executable}"));
    let stage_check = format!(
        "test -d {} && echo present || echo absent",
        shell_quote(&stage_path.display().to_string())
    );
    assert_eq!(ssh_exec(&env, &ssh_binary, &stage_check).await, "present");

    let daemon = prepare_and_launch(staged, intent)
        .await
        .unwrap_or_else(|error| panic!("live_remote: consented launch failed: {error:?}"));
    assert!(daemon.is_running(), "live_remote: launched daemon is not running");
    let runtime_directory = Path::new(daemon.socket_path())
        .parent()
        .unwrap_or_else(|| panic!("live_remote: daemon socket has no runtime directory"));
    let daemon_query = format!(
        "pgrep -f -- {} || true",
        shell_quote(&format!("[g]itvane-daemon --serve-owned {}", runtime_directory.display()))
    );
    assert!(!ssh_exec(&env, &ssh_binary, &daemon_query).await.is_empty());
    assert_eq!(ssh_exec(&env, &ssh_binary, &stage_check).await, "absent");

    daemon
        .shutdown()
        .await
        .unwrap_or_else(|error| panic!("live_remote: daemon shutdown failed: {error:?}"));
    assert!(ssh_exec(&env, &ssh_binary, &daemon_query).await.is_empty());
    assert_eq!(ssh_exec(&env, &ssh_binary, &stage_check).await, "absent");
}

#[tokio::test]
#[ignore]
async fn external_git_commit_over_ssh_surfaces_a_repository_invalidation_and_prints_delivery_latency()
 {
    let env = live_env();
    let _agent = load_identity(&env.ssh_key).await;
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);
    let _fixture = FIXTURE_LOCK.lock().await;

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

    let previous_head = ssh_git(&env, &ssh_binary, "rev-parse HEAD").await;
    let commit =
        ssh_git(&env, &ssh_binary, "commit --allow-empty -m gitvane-live-acceptance-commit");
    let next_commit_event = async {
        loop {
            let event =
                invalidations.next().await.expect("live_remote: invalidation stream failed");
            if matches_commit_event(
                &event.kind,
                event.head_oid.as_deref(),
                &event.updated_refs,
                &previous_head,
                &expected_ref,
            )
            .expect("live_remote: stream requires resynchronization")
            {
                break event;
            }
        }
    };
    let ((_, command_roundtrip), (event, event_arrival)) =
        measure_command_and_event(commit, next_commit_event).await.expect(
            "live_remote: command and committed-head invalidation must finish before timeout",
        );
    let (arrival_order, completion_gap) = if event_arrival <= command_roundtrip {
        ("before", command_roundtrip - event_arrival)
    } else {
        ("after", event_arrival - command_roundtrip)
    };
    println!(
        "live_remote: SSH dispatch -> matching invalidation observed={event_arrival:?}; \
         SSH command roundtrip={command_roundtrip:?}; event observed {arrival_order} SSH completion \
         by {completion_gap:?}; server commit -> desktop graph render target={INVALIDATION_TARGET_MS}ms \
         remains unmeasured (NGG-268); dispatch interval includes SSH launch/auth and git execution"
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
    let _agent = load_identity(&env.ssh_key).await;
    let ssh_binary = discover_ssh_binary();
    let artifacts = verify_artifacts(&env.daemon_bundle);
    let intent = intent_for(&env);
    let _fixture = FIXTURE_LOCK.lock().await;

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
    let burst_started = Instant::now();
    ssh_exec(&env, &ssh_binary, &remote_command).await;
    let burst_duration = burst_started.elapsed();

    // NGG-241 (M8): bound by coalescing windows the burst could span, not
    // file count. +1 covers the landing window; BURST_COALESCE_SLACK_WINDOWS
    // is SSH/scheduler jitter on top of that ideal count.
    let ideal_windows = burst_duration.as_millis() / REMOTE_SETTLE_INTERVAL.as_millis().max(1) + 1;
    let max_expected_events = ideal_windows as u32 + BURST_COALESCE_SLACK_WINDOWS;

    let mut events = Vec::new();
    loop {
        match tokio::time::timeout(BURST_QUIET_WINDOW, invalidations.next()).await {
            Ok(Ok(event)) => events.push(event),
            Ok(Err(error)) => {
                panic!("live_remote: invalidation stream failed mid-burst: {error:?}")
            }
            Err(_) => break,
        }
        if events.len() as u32 > max_expected_events {
            panic!(
                "live_remote: received more invalidations ({}) than the coalescing bound \
                 {max_expected_events} for a {burst_duration:?} burst; coalescing is not working",
                events.len()
            );
        }
    }
    println!(
        "live_remote: burst of {burst_size} tracked-file edits over {burst_duration:?} coalesced \
         into {} invalidation(s), bound={max_expected_events} \
         ({REMOTE_SETTLE_INTERVAL:?} remote debounce, NGG-242)",
        events.len()
    );
    assert!(!events.is_empty(), "live_remote: the burst must produce at least one invalidation");
    assert!(
        (events.len() as u32) <= max_expected_events,
        "live_remote: {} invalidations for a {burst_duration:?} burst exceeds the coalescing \
         bound {max_expected_events} (= burst_duration / {REMOTE_SETTLE_INTERVAL:?} + 1 + \
         {BURST_COALESCE_SLACK_WINDOWS} slack windows)",
        events.len()
    );

    ssh_git(&env, &ssh_binary, "checkout -- .").await;
    shutdown_parts(RemoteConnectionParts { client, tunnel, daemon }).await;
}

#[test]
fn terminal_resync_is_rejected_even_with_the_matching_commit_and_branch() {
    let refs = vec!["refs/heads/main".to_owned()];
    assert_eq!(
        matches_commit_event(
            &InvalidationKind::Changed,
            Some("new"),
            &refs,
            "old",
            "refs/heads/main"
        ),
        Ok(true)
    );
    assert!(
        matches_commit_event(
            &InvalidationKind::ResyncRequired,
            Some("new"),
            &refs,
            "old",
            "refs/heads/main"
        )
        .is_err()
    );
    assert_eq!(
        matches_commit_event(
            &InvalidationKind::Changed,
            Some("old"),
            &refs,
            "old",
            "refs/heads/main"
        ),
        Ok(false)
    );
    assert_eq!(
        matches_commit_event(
            &InvalidationKind::Changed,
            Some("new"),
            &refs,
            "old",
            "refs/heads/other"
        ),
        Ok(false)
    );
}

#[tokio::test(start_paused = true)]
async fn paired_deadline_cancels_a_hung_command_even_after_the_event_arrives() {
    struct RetainedCommand(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for RetainedCommand {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let event_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let command_cancelled = cancelled.clone();
    let event_observed = event_seen.clone();
    let result = measure_command_and_event(
        async move {
            let _retained = RetainedCommand(command_cancelled);
            std::future::pending::<()>().await;
        },
        async move {
            event_observed.store(true, std::sync::atomic::Ordering::Release);
        },
    )
    .await;
    assert!(result.is_err());
    assert!(event_seen.load(std::sync::atomic::Ordering::Acquire));
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
}

#[tokio::test]
async fn cancelling_ssh_output_terminates_its_actual_child() {
    const PROCESS_WAIT: Duration = Duration::from_secs(5);
    const PROCESS_POLL: Duration = Duration::from_millis(10);
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("ssh-fixture");
    let staged_executable = executable.with_extension("tmp");
    let pidfile = root.path().join("pid");
    let readyfile = root.path().join("ready");
    std::fs::write(
        &staged_executable,
        format!(
            r#"#!/bin/sh
printf '%s' "$$" > {}
: > {}
exec sleep 60
"#,
            shell_quote(pidfile.to_str().unwrap()),
            shell_quote(readyfile.to_str().unwrap()),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&staged_executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::rename(&staged_executable, &executable).unwrap();
    let env = LiveEnv {
        host: "fixture.invalid".into(),
        port: 2222,
        user: "fixture".into(),
        ssh_key: root.path().join("unused-key"),
        known_hosts: root.path().join("unused-hosts"),
        repo_path: root.path().join("unused-repo").to_str().unwrap().to_owned(),
        daemon_bundle: root.path().join("unused-bundle"),
    };
    struct AbortTask(tokio::task::AbortHandle);
    impl Drop for AbortTask {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let task = tokio::spawn(async move { ssh_output(&env, &executable, "fixture-command").await });
    let _abort = AbortTask(task.abort_handle());
    tokio::time::timeout(PROCESS_WAIT, async {
        while !readyfile.exists() {
            tokio::time::sleep(PROCESS_POLL).await;
        }
    })
    .await
    .expect("fixture child must start before cancellation");
    let pid =
        rustix::process::Pid::from_raw(std::fs::read_to_string(&pidfile).unwrap().parse().unwrap())
            .unwrap();
    assert!(rustix::process::test_kill_process(pid).is_ok());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(PROCESS_WAIT, async {
        loop {
            match rustix::process::test_kill_process(pid) {
                Err(error) if error == rustix::io::Errno::SRCH => break,
                Ok(()) => tokio::time::sleep(PROCESS_POLL).await,
                Err(error) => panic!("fixture child inspection failed: {error}"),
            }
        }
    })
    .await
    .expect("cancelled SSH fixture must be killed and reaped");
}
