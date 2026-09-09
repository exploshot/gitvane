#![cfg(target_os = "linux")]
use providers_remote::{
    discover_ssh_host, prepare_and_launch, stage_daemon, verify_daemon_artifact_bundle,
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
    let original = fs::read_to_string(&fixture.config.ssh_binary).unwrap();
    let gate = format!("case \"$remote\" in *'rmdir -- '* ) printf ready > '{0}/cleanup-ready'; n=0; while [ ! -f '{0}/release' ] && [ \"$n\" -lt 1500 ]; do sleep 0.01; n=$((n+1)); done;; esac\n",fixture.root.path().display());
    fs::write(&fixture.config.ssh_binary, original.replace("HOME=", &format!("{gate}HOME=")))
        .unwrap();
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
