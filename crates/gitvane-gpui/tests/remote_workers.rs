use gitvane_core::remote_workers::{
    RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerOutputEvent, RemoteWorkerOutputUpdate,
    RemoteWorkerProfile, RemoteWorkerStream,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{MAX_LOG_BYTES, MAX_LOG_RECORDS};
use gitvane_gpui::model::{RemoteWorkersModel, SessionKey, WorkerRefusal};

const ENDPOINT: &str = "ssh://host/repo";
const SESSION: &str = "session-aaaaaaaaaaaaaaaa";
const INCARNATION: &str = "incarnation-aaaaaaaaaaaa";
const GRANT: &str = "grant-aaaaaaaaaaaaaaaaaa";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const PROFILE: &str = "build";
const TASK: &str = "task-aaaaaaaaaaaaaaaaaa";

fn session() -> SessionKey {
    SessionKey { session_id: SESSION.to_owned(), incarnation: INCARNATION.to_owned() }
}

fn origin() -> RemoteWorkerOrigin {
    RemoteWorkerOrigin {
        endpoint: ENDPOINT.to_owned(),
        session_id: SESSION.to_owned(),
        incarnation: INCARNATION.to_owned(),
        grant_id: GRANT.to_owned(),
    }
}

fn profile(id: &str) -> RemoteWorkerProfile {
    RemoteWorkerProfile { profile_id: id.to_owned(), label: id.to_owned() }
}

fn frame(lease: &str, sequence: u64, update: RemoteWorkerOutputUpdate) -> RemoteWorkerOutputEvent {
    RemoteWorkerOutputEvent { origin: origin(), lease_id: lease.to_owned(), sequence, update }
}

fn chunk(text: &str) -> RemoteWorkerOutputUpdate {
    RemoteWorkerOutputUpdate::Chunk { stream: RemoteWorkerStream::Stdout, text: text.to_owned() }
}

fn launch(lease: &str) -> RemoteWorkerLaunch {
    RemoteWorkerLaunch {
        origin: origin(),
        profile_id: PROFILE.to_owned(),
        task_id: TASK.to_owned(),
        lease_id: lease.to_owned(),
    }
}

fn ready_model() -> RemoteWorkersModel {
    let mut model = RemoteWorkersModel::default();
    model.subscription_ready();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    model.finish_profiles(ENDPOINT, &session(), Ok(vec![profile(PROFILE)]));
    model
}

fn launching() -> RemoteWorkersModel {
    let mut model = ready_model();
    model.begin_launch(ENDPOINT, &session(), PROFILE, "run it").expect("launch");
    model
}

#[test]
fn duplicate_profiles_are_rejected_as_invalid() {
    let mut model = RemoteWorkersModel::default();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    let error =
        model.finish_profiles(ENDPOINT, &session(), Ok(vec![profile(PROFILE), profile(PROFILE)]));
    assert_eq!(error, Some(copy::WORKER_INVALID.as_str()));
    assert!(model.profiles(ENDPOINT).is_some_and(<[_]>::is_empty));
}

#[test]
fn launch_refusals_cover_every_gate() {
    let mut model = RemoteWorkersModel::default();
    assert_eq!(
        model.begin_launch(ENDPOINT, &session(), PROFILE, "x"),
        Err(WorkerRefusal::NotReady)
    );
    model.subscription_ready();
    assert_eq!(
        model.begin_launch(ENDPOINT, &session(), PROFILE, "x"),
        Err(WorkerRefusal::ProfilesUnavailable)
    );
    let mut model = ready_model();
    assert_eq!(
        model.begin_launch(ENDPOINT, &session(), "missing", "x"),
        Err(WorkerRefusal::UnknownProfile)
    );
    assert_eq!(
        model.begin_launch(ENDPOINT, &session(), PROFILE, "   "),
        Err(WorkerRefusal::InputInvalid)
    );
    model.begin_launch(ENDPOINT, &session(), PROFILE, "x").expect("launch");
    assert_eq!(model.begin_launch(ENDPOINT, &session(), PROFILE, "x"), Err(WorkerRefusal::Pending));
}

#[test]
fn output_before_acknowledgement_is_adopted_by_the_matching_launch() {
    let mut model = launching();
    assert!(model.receive(&frame(LEASE, 1, chunk("early")), &session()));
    model.complete_launch(ENDPOINT, &session(), PROFILE, launch(LEASE)).expect("complete");
    let run = model.run(ENDPOINT).expect("run");
    assert_eq!(run.sequence, 1);
    assert_eq!(run.logs.len(), 1);
    assert!(!model.pending(ENDPOINT));
}

#[test]
fn discontinuous_sequence_poisons_the_run() {
    let mut model = launching();
    model.complete_launch(ENDPOINT, &session(), PROFILE, launch(LEASE)).expect("complete");
    assert!(model.receive(&frame(LEASE, 1, chunk("a")), &session()));
    assert!(!model.receive(&frame(LEASE, 3, chunk("b")), &session()));
    assert_eq!(model.run(ENDPOINT).expect("run").error, Some(copy::WORKER_INVALID.as_str()));
    assert!(!model.receive(&frame(LEASE, 2, chunk("c")), &session()));
}

#[test]
fn frames_from_another_session_are_ignored() {
    let mut model = launching();
    let other = SessionKey { session_id: "other".to_owned(), incarnation: INCARNATION.to_owned() };
    assert!(!model.receive(&frame(LEASE, 1, chunk("a")), &other));
}

#[test]
fn byte_budget_evicts_oldest_records_below_the_record_cap() {
    let mut model = launching();
    model.complete_launch(ENDPOINT, &session(), PROFILE, launch(LEASE)).expect("complete");
    let text = "x".repeat(MAX_LOG_BYTES / 2 + 1);
    let sent = 3;
    assert!(sent < MAX_LOG_RECORDS);
    for sequence in 1..=sent {
        assert!(model.receive(&frame(LEASE, sequence as u64, chunk(&text)), &session()));
    }
    let run = model.run(ENDPOINT).expect("run");
    assert!(run.logs.len() < sent);
    assert_eq!(run.logs.front().map(|log| log.sequence), Some(sent as u64));
    assert_eq!(run.bytes, text.len());
    assert!(run.bytes <= MAX_LOG_BYTES);
    assert!(run.truncated);
}
