#![cfg(unix)]

use providers_remote::{bounded_shutdown_retry, shutdown_driver};
use shared_errors::{Error, RemoteConnectError, RemoteConnectPhase, Result};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

type Driver = Arc<Mutex<Option<JoinHandle<Result<()>>>>>;
type HeldDriver = (Driver, mpsc::Sender<()>, oneshot::Receiver<()>, oneshot::Sender<()>);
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

fn held_driver() -> HeldDriver {
    let (sender, mut commands) = mpsc::channel(2);
    let (entered, received) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let task = tokio::spawn(async move {
        assert!(matches!(commands.recv().await, Some(())));
        entered.send(()).expect("observer present");
        released.await.expect("release owner present");
        Err(Error::RemoteTransport { reason: "held driver terminal result" })
    });
    (Arc::new(Mutex::new(Some(task))), sender, received, release)
}

#[tokio::test]
async fn shutdown_wait_is_cancellation_safe() {
    let (driver, sender, entered, release) = held_driver();
    let first_driver = Arc::clone(&driver);
    let first_sender = sender.clone();
    let first =
        tokio::spawn(async move { shutdown_driver(&first_driver, &first_sender, ()).await });
    timeout(WAIT, entered).await.expect("close reached driver").expect("handshake");
    first.abort();
    assert!(first.await.expect_err("waiter cancelled").is_cancelled());
    assert!(driver.lock().await.as_ref().is_some_and(|task| !task.is_finished()));
    let mut second = Box::pin(shutdown_driver(&driver, &sender, ()));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    release.send(()).expect("driver retained through cancelled wait");
    assert!(matches!(
        timeout(WAIT, second).await.expect("joined"),
        Err(Error::RemoteTransport { reason: "held driver terminal result" })
    ));
    assert!(driver.lock().await.is_none());
}

#[tokio::test]
async fn concurrent_shutdown_has_one_terminal_observer() {
    let (driver, sender, entered, release) = held_driver();
    let mut first = Box::pin(shutdown_driver(&driver, &sender, ()));
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    timeout(WAIT, entered).await.expect("close reached driver").expect("handshake");
    let mut second = Box::pin(shutdown_driver(&driver, &sender, ()));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    release.send(()).expect("driver retained");
    let results = timeout(WAIT, async { tokio::join!(first, second) }).await.expect("both joined");
    let results = [results.0, results.1];
    assert_eq!(results.len(), 2);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(Error::RemoteTransport { reason: "held driver terminal result" })
            ))
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(Error::RemoteTransport { reason: "client driver already observed" })
            ))
            .count(),
        1
    );
}

#[tokio::test]
async fn closed_command_channel_preserves_original_driver_failure() {
    let (sender, receiver) = mpsc::channel::<()>(1);
    drop(receiver);
    let (release, released) = oneshot::channel();
    let driver = Mutex::new(Some(tokio::spawn(async move {
        released.await.expect("release owner");
        Err(Error::RemoteTransport { reason: "original terminal failure" })
    })));
    let mut shutdown = Box::pin(shutdown_driver(&driver, &sender, ()));
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.send(()).expect("driver present");
    assert!(matches!(
        timeout(WAIT, shutdown).await.expect("joined"),
        Err(Error::RemoteTransport { reason: "original terminal failure" })
    ));
}
