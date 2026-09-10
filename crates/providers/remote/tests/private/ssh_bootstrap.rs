#![cfg(target_os = "linux")]
use super::*;
use crate::{
    daemon_deployment_consent_request, discover_ssh_host, stage_daemon,
    verify_daemon_artifact_bundle, DaemonDeploymentConsent, DeploymentConsentToken,
    SshStagingConfig, VerifiedDaemonArtifact,
};
#[path = "../support/bootstrap.rs"]
mod support;
#[test]
#[ignore]
fn bootstrap_process_helper() {
    support::helper();
}
#[tokio::test]
async fn undelivered_success_joins_actual_owned_child_cleanup() {
    let fixture = support::Fixture::new("normal", "ssh_bootstrap::tests::bootstrap_process_helper");
    let staged = fixture.staged().await;
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    assert_eq!(std::fs::read_dir(fixture.runtime()).unwrap().count(), 2);
    let token = std::fs::read(fixture.runtime().join("token")).unwrap();
    assert_eq!(token.len(), 32);
    let expected: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    assert!(owner.secret().identifier() == expected);
    let (sender, receiver) = oneshot::channel();
    drop(receiver);
    deliver(sender, Ok(owner)).await.unwrap();
    fixture.marker("stopped").await;
    fixture.no_stage().await;
    assert!(!fixture.runtime().exists());
}
#[tokio::test]
async fn undelivered_failure_retains_original_error() {
    let (sender, receiver) = oneshot::channel();
    drop(receiver);
    assert!(matches!(deliver(sender, Err(Error::Cancelled)).await, Err(Error::Cancelled)));
}

#[tokio::test]
async fn generated_frames_bind_one_repository_and_independent_session_and_secret() {
    let fixture = support::Fixture::new("normal", "ssh_bootstrap::tests::bootstrap_process_helper");
    let staged = fixture.staged().await;
    let mut sessions = std::collections::HashSet::new();
    let mut secrets = std::collections::HashSet::new();
    for _ in 0..2 {
        let input = input(&staged, &fixture.config.intent).unwrap();
        let (request, token) = shared_types::daemon_bootstrap::decode_bootstrap_frame(
            match &input.frame {
                Input::Bootstrap(frame) => frame.as_bytes(),
                _ => panic!("unexpected fixture input"),
            },
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap()
        .into_parts();
        assert_eq!(request.repositories().len(), 1);
        assert_eq!(request.repositories()[0].path(), fixture.config.intent.repository().path());
        assert_eq!(request.session_id().len(), 32);
        assert_eq!(token.as_bytes().len(), 32);
        let expected: String = token.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(input.secret.identifier() == expected);
        assert!(sessions.insert(request.session_id().to_owned()));
        assert!(secrets.insert(expected));
    }
    assert_eq!(sessions.len(), 2);
    assert_eq!(secrets.len(), 2);
    staged.cleanup().await.unwrap();
}

#[tokio::test]
async fn successful_child_bound_receipt_cannot_confirm_with_incomplete_frame_writer() {
    let fixture = support::Fixture::new("prefix", "ssh_bootstrap::tests::bootstrap_process_helper");
    let staged = fixture.staged().await;
    let PreparedInput { request, frame, secret } = input(&staged, &fixture.config.intent).unwrap();
    let frame = match frame {
        Input::Bootstrap(frame) => frame,
        _ => panic!("unexpected input"),
    };
    let (expected, _) = shared_types::daemon_bootstrap::decode_bootstrap_frame(
        frame.as_bytes(),
        env!("CARGO_PKG_VERSION"),
    )
    .unwrap()
    .into_parts();
    let (release, receiver) = oneshot::channel();
    let prepared = PreparedInput {
        request,
        secret,
        frame: Input::BootstrapPrefix { frame, release: receiver },
    };
    let result = tokio::time::timeout(
        support::WAIT,
        supervise_prepared(staged, prepared, Cancellation::default()),
    )
    .await
    .unwrap();
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("incomplete writer cannot confirm"),
    };
    match error {
        Error::CleanupFailed { primary, cleanup } => {
            assert!(matches!(*primary, Error::Io { operation: "frame_incomplete", .. }));
            assert!(matches!(
                *cleanup,
                Error::Io { operation: "unconfirmed_preparation_runtime", .. }
            ));
        }
        other => panic!("unexpected writer result: {other:?}"),
    }
    assert!(release.is_closed(), "writer was aborted and joined without releasing token gate");
    let population: usize =
        std::fs::read_to_string(fixture.root.path().join("request-prefix-read"))
            .unwrap()
            .parse()
            .unwrap();
    assert!(population > 0);
    let emitted = std::fs::read(fixture.root.path().join("emitted-receipt")).unwrap();
    assert!(!emitted.is_empty());
    let receipt = decode_bootstrap_receipt(&emitted, &expected).unwrap();
    assert_eq!(receipt.runtime_directory(), fixture.runtime().to_str().unwrap());
    assert_eq!(std::fs::read_dir(fixture.runtime()).unwrap().count(), 2);
    assert!(!fixture.root.path().join("serving").exists());
    assert!(fixture.stages().is_empty());
}
