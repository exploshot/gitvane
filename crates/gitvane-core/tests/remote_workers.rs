use std::sync::{Arc, Mutex};

use gitvane_core::remote_workers::{
    OutputOwner, RemoteWorkerOrigin, RemoteWorkerOutputEvent, RemoteWorkerOutputUpdate,
    RemoteWorkerStream, SendOutput,
};
const ENDPOINT: &str = "ngg-remote://host/repository";
const SESSION: &str = "session";
const INCARNATION: &str = "incarnation";
const GRANT: &str = "grant";
const LEASE: &str = "lease";
const TEXT: &str = "worker output";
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
fn an_ended_owner_records_why_and_refuses_frames_and_subscriptions() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut owner = OutputOwner::default();
    assert_eq!(owner.ended(), None);
    owner.subscribe_channel(capture(&events)).unwrap();
    owner.end(STALLED.to_owned());
    assert_eq!(owner.ended(), Some(STALLED));
    assert!(owner.deliver(event(1)).is_err());
    assert!(owner.subscribe_channel(capture(&events)).is_err());
    assert_eq!(Arc::strong_count(&events), 1);
    assert!(events.lock().unwrap().is_empty());
}
