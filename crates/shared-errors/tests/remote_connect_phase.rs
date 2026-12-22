use shared_errors::{RemoteConnectDiagnostics, RemoteConnectError};
use std::time::Duration;

const HOST: &str = "fixture.example.test";
const STAGING_PATH: &str = "/srv/fixture-staging";
const ELAPSED_MILLIS: u64 = 1500;

fn diagnostics() -> RemoteConnectDiagnostics {
    RemoteConnectDiagnostics {
        host: HOST.to_owned(),
        elapsed: Duration::from_millis(ELAPSED_MILLIS),
        budget: None,
    }
}

#[test]
fn cancellation_is_recognised_through_every_wrapper() {
    let cancelled = || Box::new(RemoteConnectError::Cancelled);
    let wrapped = [
        RemoteConnectError::Cancelled,
        RemoteConnectError::StagingCleanup { path: STAGING_PATH.to_owned(), source: cancelled() },
        RemoteConnectError::CleanupFailed {
            primary: cancelled(),
            cleanup: Box::new(RemoteConnectError::LauncherExited),
        },
        RemoteConnectError::Cancelled.diagnosed(diagnostics()),
    ];
    assert_eq!(wrapped.len(), 4);
    assert!(wrapped.iter().all(RemoteConnectError::is_cancelled));
    assert!(!RemoteConnectError::LauncherExited.is_cancelled());
}
