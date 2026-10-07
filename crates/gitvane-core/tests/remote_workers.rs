use std::sync::{Arc, Mutex};

use gitvane_core::remote_workers::{
    MAX_UNACKNOWLEDGED_WORKER_OUTPUTS, OutputOwner, RemoteWorkerOrigin, RemoteWorkerOutputEvent,
    RemoteWorkerOutputUpdate, RemoteWorkerStream, SendOutput,
};
use shared_errors::{Error, RemoteConnectError};

const ENDPOINT: &str = "ngg-remote://host/repository";
const SESSION: &str = "session";
const INCARNATION: &str = "incarnation";
const GRANT: &str = "grant";
const LEASE: &str = "lease";
const TEXT: &str = "worker output";
const OUT_OF_RANGE: &str = "remote worker output acknowledgement out of range";
const SUPERSEDED: &str = "remote worker output subscription superseded";
const STALLED: &str = "remote worker output subscriber stalled";

fn event(sequence: u64) -> RemoteWorkerOutputEvent {
    RemoteWorkerOutputEvent {
        origin: RemoteWorkerOrigin {
            endpoint: ENDPOINT.to_owned(),
            session_id: SESSION.to_owned(),
            incarnation: INCARNATION.to_owned(),
            grant_id: GRANT.to_owned(),
        },
        lease_id: LEASE.to_owned(),
        sequence,
        update: RemoteWorkerOutputUpdate::Chunk {
            stream: RemoteWorkerStream::Stdout,
            text: TEXT.to_owned(),
        },
    }
}

fn capture(events: &Arc<Mutex<Vec<RemoteWorkerOutputEvent>>>) -> SendOutput {
    let events = Arc::clone(events);
    Arc::new(move |event| {
        events.lock().unwrap().push(event);
        Ok(())
    })
}

#[test]
fn output_acknowledgement_is_scoped_to_the_subscription_without_a_window() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut owner = OutputOwner::default();
    let first = owner.subscribe_channel(capture(&events)).unwrap();
    owner.deliver(event(1)).unwrap();
    assert_eq!(events.lock().unwrap().len(), 1);

    let ahead = owner.acknowledge(first.id, 2);
    assert!(matches!(ahead, Err(Error::Validation { reason }) if reason == OUT_OF_RANGE));
    owner.acknowledge(first.id, 1).unwrap();
    let second = owner.subscribe_channel(capture(&events)).unwrap();
    assert_ne!(first.id, second.id);
    assert!(matches!(
        owner.acknowledge(first.id, 1),
        Err(Error::RemoteTransport { reason: SUPERSEDED })
    ));
    owner.deliver(event(2)).unwrap();
    assert_eq!(events.lock().unwrap().len(), 2);
}

#[test]
fn output_credit_bounds_delivery_without_a_window() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut owner = OutputOwner::default();
    let subscription = owner.subscribe_channel(capture(&events)).unwrap();
    assert_eq!(subscription.unacknowledged_limit, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS);
    for sequence in 1..=MAX_UNACKNOWLEDGED_WORKER_OUTPUTS {
        owner.deliver(event(sequence)).unwrap();
    }
    assert_eq!(events.lock().unwrap().len(), MAX_UNACKNOWLEDGED_WORKER_OUTPUTS as usize);
    assert!(matches!(
        owner.deliver(event(MAX_UNACKNOWLEDGED_WORKER_OUTPUTS + 1)),
        Err(RemoteConnectError::Protocol(Error::RemoteTransport { reason: STALLED }))
    ));
    assert_eq!(Arc::strong_count(&events), 1);
}
