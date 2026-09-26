#![cfg(target_os = "linux")]
use providers_remote::{
    daemon_deployment_consent_request, deliver_owned, discover_ssh_host, prepare_and_launch,
    stage_daemon, verify_daemon_artifact_bundle, DaemonDeploymentConsent, DeploymentConsentToken,
    SshStagingConfig, StagedDaemon, VerifiedDaemonArtifact,
};
use shared_errors::RemoteConnectError;
use std::fs;
#[path = "support/bootstrap.rs"]
mod support;
use support::Fixture;
const HELPER: &str = "bootstrap_process_helper";

#[test]
#[ignore]
fn bootstrap_process_helper() {
    support::helper();
}

#[tokio::test]
async fn actual_frame_bound_receipt_launch_and_eof_preserve_installed_artifact() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    let runtime = fixture.runtime();
    assert_eq!(fs::read_dir(&runtime).unwrap().count(), 2);
    let token = fs::read(runtime.join("token")).unwrap();
    assert_eq!(token.len(), 32);
    let secret: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(owner.expected_version(), env!("CARGO_PKG_VERSION"));
    assert_eq!(owner.socket_path(), runtime.join("gitvane.sock").to_str().unwrap());
    let commands = fs::read_to_string(fixture.root.path().join("commands")).unwrap();
    assert!(commands.lines().count() > 3);
    assert!(!commands.contains(&secret));
    assert!(owner.is_running());
    let installed = fs::read_dir(fixture.root.path().join("home/.gitvane/bin"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("gitvane-daemon"))
        .collect::<Vec<_>>();
    assert_eq!(installed.len(), 1);
    let bytes = fs::read(&installed[0]).unwrap();
    assert!(!bytes.is_empty());
    assert_eq!(owner.shutdown().await.unwrap().code, Some(0));
    assert!(!runtime.exists());
    assert_eq!(fs::read(&installed[0]).unwrap(), bytes);
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn lost_unbound_and_nonzero_receipts_preserve_unconfirmed_runtime() {
    let mut outcomes = Vec::new();
    for mode in ["lost", "wrong", "nonzero"] {
        let fixture = Fixture::new(mode, HELPER);
        let staged = fixture.staged().await;
        let error = match prepare_and_launch(staged, fixture.config.intent.clone()).await {
            Ok(_) => panic!("unconfirmed receipt cannot launch"),
            Err(error) => error,
        };
        assert!(uncertain(&error));
        assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 2);
        assert!(!fixture.root.path().join("serving").exists());
        assert!(fixture.stages().is_empty());
        if mode == "nonzero" {
            assert!(exited(&error));
        }
        outcomes.push(mode);
    }
    assert_eq!(outcomes.len(), 3);
}
fn uncertain(error: &RemoteConnectError) -> bool {
    match error {
        RemoteConnectError::Io { operation: "unconfirmed_preparation_runtime", .. } => true,
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            uncertain(primary) || uncertain(cleanup)
        }
        _ => false,
    }
}
fn exited(error: &RemoteConnectError) -> bool {
    match error {
        RemoteConnectError::Exited { code: Some(42), .. } => true,
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            exited(primary) || exited(cleanup)
        }
        _ => false,
    }
}

#[tokio::test]
async fn cancelled_before_complete_receipt_never_deletes_unconfirmed_runtime() {
    let fixture = Fixture::new("held", HELPER);
    let staged = fixture.staged().await;
    let intent = fixture.config.intent.clone();
    let task = tokio::spawn(prepare_and_launch(staged, intent));
    fixture.marker("prepared").await;
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 2);
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    fixture.no_stage().await;
    assert!(fixture.runtime().join("token").exists());
    assert!(!fixture.root.path().join("serving").exists());
}

#[tokio::test]
async fn cancelled_after_confirmed_launch_joins_owned_eof_rollback() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    fs::write(fixture.root.path().join("shim-cleanup-gate"), b"armed").unwrap();
    let intent = fixture.config.intent.clone();
    let task = tokio::spawn(prepare_and_launch(staged, intent));
    fixture.marker("cleanup-ready").await;
    fixture.marker("serving").await;
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 2);
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    fs::write(fixture.root.path().join("release"), b"release").unwrap();
    fixture.marker("stopped").await;
    fixture.no_stage().await;
    assert!(!fixture.runtime().exists());
}

#[tokio::test]
async fn undelivered_success_joins_actual_owned_child_cleanup() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    fs::write(fixture.root.path().join("serve-cleanup-gate"), b"armed").unwrap();
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    assert!(fixture.runtime().join("token").exists());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);
    let delivery = tokio::spawn(deliver_owned(sender, Ok(owner)));
    fixture.marker("cleanup-ready").await;
    assert!(!delivery.is_finished());
    assert!(fixture.runtime().join("token").exists());
    fs::write(fixture.root.path().join("release"), b"release").unwrap();
    delivery.await.unwrap().unwrap();
    fixture.marker("stopped").await;
    assert!(!fixture.runtime().exists());
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn undelivered_failure_retains_original_error() {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);
    assert!(matches!(
        deliver_owned(sender, Err(RemoteConnectError::Cancelled)).await,
        Err(RemoteConnectError::Cancelled)
    ));
}

#[tokio::test]
async fn generated_frames_bind_one_repository_and_independent_session_and_secret() {
    let fixture = Fixture::new("normal", HELPER);
    let mut sessions = std::collections::HashSet::new();
    let mut secrets = std::collections::HashSet::new();
    for _ in 0..2 {
        let staged = fixture.staged().await;
        let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
        let runtime_name = std::path::Path::new(owner.socket_path())
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let serving = format!("serving-{runtime_name}");
        fixture.marker(&serving).await;
        let session = fs::read_to_string(fixture.root.path().join("session-id")).unwrap();
        let secret = fs::read(fixture.runtime().join("token")).unwrap();
        assert_eq!(session.len(), 32);
        assert_eq!(secret.len(), 32);
        assert!(sessions.insert(session));
        assert!(secrets.insert(secret));
        owner.shutdown().await.unwrap();
    }
    assert_eq!(sessions.len(), 2);
    assert_eq!(secrets.len(), 2);
}

#[tokio::test]
async fn incomplete_frame_is_rejected_and_missing_receipt_cannot_launch() {
    use shared_types::daemon_bootstrap::decode_bootstrap_frame;
    let frame = b"{\"schemaVersion\":1,\"sessionId\":";
    assert!(decode_bootstrap_frame(frame, env!("CARGO_PKG_VERSION")).is_err());
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    fs::write(fixture.root.path().join("shim-short-upload"), b"armed").unwrap();
    let result = prepare_and_launch(staged, fixture.config.intent.clone()).await;
    assert!(result.is_err());
    fixture.no_stage().await;
    assert!(!fixture.root.path().join("prepared").exists());
    assert!(!fixture.root.path().join("serving").exists());
}

#[tokio::test]
async fn bootstrap_uses_kernel_default_pipe_capacity() {
    let expected = support::default_pipe_capacity();
    let fixture = Fixture::new("pipe-default", HELPER);
    let staged = fixture.staged().await;
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("bootstrap-pipe-capacity").await;
    let actual: i32 = fs::read_to_string(fixture.root.path().join("bootstrap-pipe-capacity"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(actual, expected);
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn early_receipt_with_incomplete_bootstrap_writer_cannot_launch() {
    let mut fixture = Fixture::new("early-blocked", HELPER);
    fixture.long_repository();
    fixture.config.bootstrap_pipe_capacity_bytes = Some(support::PIPE_CAPACITY_BYTES);
    let staged = fixture.staged().await;
    let intent = fixture.config.intent.clone();
    let task = tokio::spawn(prepare_and_launch(staged, intent));
    fixture.marker("writer-blocked").await;
    let blocked_remaining: usize =
        fs::read_to_string(fixture.root.path().join("writer-blocked")).unwrap().parse().unwrap();
    assert!(blocked_remaining > support::PIPE_CAPACITY_BYTES as usize);
    assert!(!task.is_finished());
    fs::write(fixture.root.path().join("send-receipt"), b"send").unwrap();
    fixture.marker("receipt-while-writer-blocked").await;
    let remaining: usize =
        fs::read_to_string(fixture.root.path().join("receipt-while-writer-blocked"))
            .unwrap()
            .parse()
            .unwrap();
    assert!(remaining > support::PIPE_CAPACITY_BYTES as usize);
    assert_eq!(remaining, blocked_remaining);
    assert!(!fixture.root.path().join("serving").exists());
    assert!(!fixture.root.path().join("prepared").exists());
    fs::write(fixture.root.path().join("release"), b"release").unwrap();
    let error = match task.await.unwrap() {
        Ok(_) => panic!("incomplete bootstrap frame accepted"),
        Err(error) => error,
    };
    fs::write(fixture.root.path().join("holder-release"), b"release").unwrap();
    fixture.marker("holder-done").await;
    assert!(frame_incomplete(&error));
    assert!(!fixture.root.path().join("serving").exists());
    assert!(!fixture.root.path().join("prepared").exists());
    fixture.no_stage().await;
}

fn frame_incomplete(error: &RemoteConnectError) -> bool {
    match error {
        RemoteConnectError::Io { operation: "frame_incomplete", .. } => true,
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            frame_incomplete(primary) || frame_incomplete(cleanup)
        }
        _ => false,
    }
}
