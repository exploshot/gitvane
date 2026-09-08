use std::{
    future::{poll_fn, Future},
    sync::mpsc,
    task::Poll,
    time::Duration,
};

use ngg::{
    error::IpcErrorCode,
    ipc::{
        dispatch::{run_git_operation, GitOperationKind},
        get_repository_change_token, list_branches,
    },
};

const TEST_DEADLINE: Duration = Duration::from_secs(10);
const WORKER_DEADLINE: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "current_thread")]
async fn a_heavy_read_leaves_the_runtime_and_ordinary_commands_responsive() {
    let runtime_thread = std::thread::current().id();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let heavy = tokio::spawn(run_git_operation(GitOperationKind::HeavyRead, move || {
        started_tx.send(std::thread::current().id()).expect("report worker thread");
        release_rx.recv_timeout(WORKER_DEADLINE).expect("release worker");
        Ok(())
    }));
    let worker_thread = tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("blocking work must not occupy the runtime thread")
        .expect("worker started");
    assert_ne!(runtime_thread, worker_thread);

    let error = tokio::time::timeout(TEST_DEADLINE, list_branches(String::new()))
        .await
        .expect("ordinary IPC must respond while a heavy read is held")
        .expect_err("empty repository is rejected");
    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
    let error = tokio::time::timeout(TEST_DEADLINE, get_repository_change_token(String::new()))
        .await
        .expect("change-token IPC must respond while a heavy read is held")
        .expect_err("empty repository is rejected");
    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
    release_tx.send(()).expect("worker still awaiting release");
    heavy.await.expect("dispatcher task").expect("heavy read completed");
}

#[tokio::test(flavor = "current_thread")]
async fn abandoning_a_heavy_read_does_not_release_its_slot_before_work_finishes() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first = tokio::spawn(run_git_operation(GitOperationKind::HeavyRead, move || {
        started_tx.send(()).expect("report first worker start");
        release_rx.recv_timeout(WORKER_DEADLINE).expect("release first worker");
        Ok(())
    }));
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("first worker starts")
        .expect("first worker reports start");

    let (second_tx, second_rx) = mpsc::channel();
    let mut second = Box::pin(run_git_operation(GitOperationKind::HeavyRead, move || {
        second_tx.send(()).expect("report second worker start");
        Ok(())
    }));
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));

    first.abort();
    assert!(first.await.expect_err("caller task cancelled").is_cancelled());
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    release_tx.send(()).expect("first worker still awaiting release");
    tokio::time::timeout(TEST_DEADLINE, second)
        .await
        .expect("second worker obtains the released slot")
        .expect("second worker completes");
    second_rx.try_recv().expect("exactly one second worker started");
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
}

#[tokio::test(flavor = "current_thread")]
async fn mutations_are_serialized_without_excluding_ordinary_reads() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first = tokio::spawn(run_git_operation(GitOperationKind::Mutation, move || {
        started_tx.send(()).expect("report first mutation start");
        release_rx.recv_timeout(WORKER_DEADLINE).expect("release first mutation");
        Ok(())
    }));
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("first mutation starts")
        .expect("first mutation reports start");
    let (second_tx, second_rx) = mpsc::channel();
    let mut second = Box::pin(run_git_operation(GitOperationKind::Mutation, move || {
        second_tx.send(()).expect("report second mutation start");
        Ok(())
    }));
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    tokio::time::timeout(TEST_DEADLINE, run_git_operation(GitOperationKind::Read, || Ok(())))
        .await
        .expect("reads are independent of the mutation slot")
        .expect("read completes");
    release_tx.send(()).expect("first mutation still awaiting release");
    first.await.expect("first dispatcher task").expect("first mutation completes");
    tokio::time::timeout(TEST_DEADLINE, second)
        .await
        .expect("second mutation obtains the slot")
        .expect("second mutation completes");
    second_rx.try_recv().expect("second mutation started");
}

#[tokio::test]
async fn worker_errors_keep_their_typed_code_and_message() {
    let message = "invalid repository request";
    let error = run_git_operation::<(), _>(GitOperationKind::Read, move || {
        Err(shared_errors::Error::Validation { reason: message.to_string() })
    })
    .await
    .expect_err("worker validation must propagate");
    assert!(matches!(error.code, IpcErrorCode::Validation));
    assert!(error.message.contains(message));
}

#[tokio::test]
async fn a_failed_worker_returns_a_typed_ipc_error_and_keeps_the_dispatcher_usable() {
    let error = run_git_operation::<(), _>(GitOperationKind::Read, || {
        panic!("synthetic worker failure");
    })
    .await
    .expect_err("worker panic must cross IPC as an error");
    assert!(matches!(error.code, IpcErrorCode::Ipc));
    assert!(!error.message.contains("synthetic worker failure"));
    run_git_operation(GitOperationKind::Read, || Ok(())).await.expect("dispatcher remains usable");
}
