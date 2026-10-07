use shared_errors::Error;
use shared_types::remote_leases::RemoteLeaseId;
use shared_types::remote_protocol::{
    RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId,
};
use shared_types::remote_workers::{WorkerOutcome, WorkerOutputFrame, WorkerOutputUpdate};
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_runtime::live_control::{LiveCapacity, LiveWorkerSubscription, MAX_LIVE_JOBS};

const SUBSCRIPTION: u64 = 42;
const LEASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FOREIGN_LEASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CONTENDERS: usize = 8;

#[test]
fn live_capacity_reserves_before_connection_and_releases_on_failure() {
    let capacity = LiveCapacity::default();
    let ready = Barrier::new(CONTENDERS + 1);
    let held = Barrier::new(CONTENDERS + 1);
    let accepted = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..CONTENDERS {
            scope.spawn(|| {
                ready.wait();
                let reservation = capacity.reserve(MAX_LIVE_JOBS - 1);
                if reservation.is_ok() {
                    accepted.fetch_add(1, Ordering::Relaxed);
                }
                held.wait();
                drop(reservation);
            });
        }
        ready.wait();
        held.wait();
    });
    assert_eq!(accepted.load(Ordering::Relaxed), 1);
    assert_eq!(capacity.reserved(), 0);
    assert!(capacity.reserve(MAX_LIVE_JOBS - 1).is_ok());
}

fn frame(lease: &str, sequence: u64, finished: bool) -> WorkerOutputFrame {
    let update = if finished {
        WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Exited { code: 0 } }
    } else {
        WorkerOutputUpdate::FrameLimitExceeded {}
    };
    WorkerOutputFrame::new(
        RemoteSessionId::try_from("session-1234567890abcdef".to_owned()).unwrap(),
        RemoteIncarnationId::try_from("incarnation-1234567890abcdef".to_owned()).unwrap(),
        RemoteGrantId::try_from("grant-1234567890abcdef".to_owned()).unwrap(),
        RemoteLeaseId::try_from(lease.to_owned()).unwrap(),
        RequestId::new(sequence).unwrap(),
        update,
    )
}

#[test]
fn scoped_worker_output_can_be_read_and_acknowledged_across_calls() {
    let mut subscription = LiveWorkerSubscription::new(LEASE.to_owned());
    assert!(!subscription.can_retire());
    assert!(subscription.push(frame(FOREIGN_LEASE, 1, false)).is_err());
    assert!(!subscription.push(frame(LEASE, 1, false)).unwrap());
    let first = subscription.read(SUBSCRIPTION).unwrap();
    assert_eq!(first.frames.len(), 1);
    assert_eq!(first.delivered, 1);
    assert!(!first.complete);
    assert_eq!(subscription.read(SUBSCRIPTION).unwrap().frames.len(), 1);
    assert!(subscription.acknowledge(2).is_err());
    subscription.acknowledge(first.delivered).unwrap();
    assert!(subscription.push(frame(LEASE, 2, true)).unwrap());
    assert!(subscription.push(frame(LEASE, 3, false)).is_err());
    let second = subscription.read(SUBSCRIPTION).unwrap();
    assert_eq!(second.frames.len(), 1);
    assert_eq!(second.delivered, 2);
    assert!(second.complete);
    assert!(!subscription.can_retire());
    subscription.acknowledge(second.delivered).unwrap();
    assert!(subscription.can_retire());
    assert!(subscription.read(SUBSCRIPTION).unwrap().frames.is_empty());
    let mut unavailable = LiveWorkerSubscription::new(LEASE.to_owned());
    unavailable.fail();
    assert!(matches!(unavailable.read(SUBSCRIPTION), Err(Error::ProcessStateUnavailable { .. })));
}
