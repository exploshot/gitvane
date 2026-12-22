#![cfg(unix)]

use providers_remote::bounded_shutdown_retry;
use shared_errors::{Error, RemoteConnectError, RemoteConnectPhase};
use std::time::Duration;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(2);
const RETRY_WAIT: Duration = Duration::from_millis(10);

#[tokio::test]
async fn second_client_shutdown_wait_has_a_deadline() {
    let result = timeout(WAIT, bounded_shutdown_retry(std::future::pending(), RETRY_WAIT))
        .await
        .expect("bounded retry returned before the test limit");
    assert!(matches!(
        result,
        Err(RemoteConnectError::Timeout { phase: RemoteConnectPhase::Shutdown, .. })
    ));
}

#[tokio::test]
async fn shutdown_retry_over_an_already_closed_peer_is_not_a_cleanup_failure() {
    let result = bounded_shutdown_retry(async { Err(Error::RemotePeerClosed) }, WAIT).await;
    assert!(result.is_ok(), "{result:?}");
}
