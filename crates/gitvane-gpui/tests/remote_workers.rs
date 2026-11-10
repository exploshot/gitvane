use gitvane_core::remote_workers::{
    RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerOutcome, RemoteWorkerOutputEvent,
    RemoteWorkerOutputUpdate, RemoteWorkerProfile, RemoteWorkerStream,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{MAX_EARLY_LEASES, MAX_LOG_BYTES, MAX_LOG_RECORDS, MAX_RUNS};
use gitvane_gpui::model::{
    RemoteWorkersModel, SessionKey, WorkerRefusal, bundle_line, outcome_label,
};
use shared_types::remote_consent::ResourceBundleStatus;

const ENDPOINT: &str = "ssh://host/repo";
const SESSION: &str = "session-aaaaaaaaaaaaaaaa";
const INCARNATION: &str = "incarnation-aaaaaaaaaaaa";
const GRANT: &str = "grant-aaaaaaaaaaaaaaaaaa";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const OTHER_LEASE: &str = "fedcba9876543210fedcba9876543210";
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
fn profiles_load_only_for_the_session_that_asked() {
    let mut model = RemoteWorkersModel::default();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    assert!(model.profiles_loading(ENDPOINT));
    let stale = SessionKey { session_id: "other".to_owned(), incarnation: INCARNATION.to_owned() };
    assert_eq!(model.finish_profiles(ENDPOINT, &stale, Ok(vec![profile(PROFILE)])), None);
    assert!(model.profiles_loading(ENDPOINT));
    model.finish_profiles(ENDPOINT, &session(), Ok(vec![profile(PROFILE)]));
    assert_eq!(model.profiles(ENDPOINT).map(<[_]>::len), Some(1));
    assert!(model.profiles_loaded(ENDPOINT));
}

#[test]
fn duplicate_profiles_are_rejected_as_invalid() {
    let mut model = RemoteWorkersModel::default();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    let error =
        model.finish_profiles(ENDPOINT, &session(), Ok(vec![profile(PROFILE), profile(PROFILE)]));
    assert_eq!(error, Some(copy::WORKER_INVALID));
    assert!(model.profiles(ENDPOINT).is_some_and(<[_]>::is_empty));
}

#[test]
fn profile_failure_message_is_kept() {
    let mut model = RemoteWorkersModel::default();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    model.finish_profiles(ENDPOINT, &session(), Err("refused".to_owned()));
    assert_eq!(model.profiles_error(ENDPOINT), Some("refused"));
}

#[test]
fn profile_capacity_is_bounded_per_endpoint_population() {
    let mut model = RemoteWorkersModel::default();
    for index in 0..MAX_RUNS {
        model.begin_profiles(&format!("{ENDPOINT}-{index}"), session()).expect("within capacity");
    }
    assert_eq!(model.begin_profiles("one-more", session()), Err(WorkerRefusal::Capacity));
    assert_eq!(model.connection_error(), Some(copy::WORKER_CAPACITY));
    assert!(model.begin_profiles(&format!("{ENDPOINT}-0"), session()).is_ok());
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
fn early_leases_are_capped() {
    let mut model = launching();
    for index in 0..MAX_EARLY_LEASES {
        let lease = format!("{index:032x}");
        assert!(model.receive(&frame(&lease, 1, chunk("a")), &session()));
    }
    assert!(!model.receive(&frame(OTHER_LEASE, 1, chunk("a")), &session()));
}

#[test]
fn discontinuous_sequence_poisons_the_run() {
    let mut model = launching();
    model.complete_launch(ENDPOINT, &session(), PROFILE, launch(LEASE)).expect("complete");
    assert!(model.receive(&frame(LEASE, 1, chunk("a")), &session()));
    assert!(!model.receive(&frame(LEASE, 3, chunk("b")), &session()));
    assert_eq!(model.run(ENDPOINT).expect("run").error, Some(copy::WORKER_INVALID));
    assert!(!model.receive(&frame(LEASE, 2, chunk("c")), &session()));
}

#[test]
fn log_window_drops_oldest_records_and_marks_truncation() {
    let mut model = launching();
    model.complete_launch(ENDPOINT, &session(), PROFILE, launch(LEASE)).expect("complete");
    let total = MAX_LOG_RECORDS + 3;
    for sequence in 1..=total {
        assert!(model.receive(&frame(LEASE, sequence as u64, chunk("line")), &session()));
    }
    let run = model.run(ENDPOINT).expect("run");
    assert_eq!(run.logs.len(), MAX_LOG_RECORDS);
    assert_eq!(run.logs.front().map(|log| log.sequence), Some(4));
    assert!(run.truncated);
}

#[test]
fn finished_outcome_labels_and_success() {
    let mut model = launching();
    model.complete_launch(ENDPOINT, &session(), PROFILE, launch(LEASE)).expect("complete");
    let finished =
        RemoteWorkerOutputUpdate::Finished { outcome: RemoteWorkerOutcome::Exited { code: 0 } };
    assert!(model.receive(&frame(LEASE, 1, finished), &session()));
    assert!(model.run(ENDPOINT).expect("run").succeeded());
    assert_eq!(outcome_label(RemoteWorkerOutcome::Exited { code: 3 }), "Exited with code 3");
    assert_eq!(outcome_label(RemoteWorkerOutcome::Signaled { signal: 9 }), "Stopped by signal 9");
    assert_eq!(outcome_label(RemoteWorkerOutcome::Fenced), copy::WORKER_OUTCOME_FENCED);
    assert_eq!(
        outcome_label(RemoteWorkerOutcome::LaunchFailed),
        copy::WORKER_OUTCOME_LAUNCH_FAILED
    );
}

#[test]
fn mismatched_launch_acknowledgement_is_refused() {
    let mut model = launching();
    let mut wrong = launch(LEASE);
    wrong.profile_id = "other".to_owned();
    assert_eq!(
        model.complete_launch(ENDPOINT, &session(), PROFILE, wrong),
        Err(copy::WORKER_INVALID)
    );
    assert!(model.run(ENDPOINT).is_none());
}

#[test]
fn frames_from_another_session_are_ignored() {
    let mut model = launching();
    let other = SessionKey { session_id: "other".to_owned(), incarnation: INCARNATION.to_owned() };
    assert!(!model.receive(&frame(LEASE, 1, chunk("a")), &other));
}

#[test]
fn retire_drops_every_endpoint_and_reports_the_interruption() {
    let mut model = launching();
    model.retire();
    assert!(!model.ready());
    assert_eq!(model.connection_error(), Some(copy::WORKER_INTERRUPTED));
    assert!(model.profiles(ENDPOINT).is_none());
    assert!(!model.pending(ENDPOINT));
}

#[test]
fn launch_gating_follows_bundle_status_and_input() {
    let model = ready_model();
    let available = ResourceBundleStatus::Available;
    assert!(model.can_launch(ENDPOINT, available, false, PROFILE, "x"));
    assert!(!model.can_launch(ENDPOINT, available, true, PROFILE, "x"));
    assert!(!model.can_launch(ENDPOINT, available, false, PROFILE, " "));
    assert!(!model.can_launch(ENDPOINT, ResourceBundleStatus::Unknown, false, PROFILE, "x"));
    assert!(!model.can_launch(
        ENDPOINT,
        ResourceBundleStatus::FailedVerification,
        false,
        PROFILE,
        "x"
    ));
    assert!(model.can_launch(ENDPOINT, ResourceBundleStatus::Missing, false, PROFILE, "x"));
}

#[test]
fn bundle_lines_are_distinct_per_status() {
    let lines = [
        bundle_line(ResourceBundleStatus::Unknown),
        bundle_line(ResourceBundleStatus::Missing),
        bundle_line(ResourceBundleStatus::FailedVerification),
        bundle_line(ResourceBundleStatus::Available),
    ];
    let distinct: std::collections::HashSet<&str> = lines.iter().copied().collect();
    assert_eq!(distinct.len(), lines.len());
}

#[test]
fn unavailable_bundle_overrides_the_recorded_status() {
    let mut model = ready_model();
    model.mark_bundle_unavailable(ENDPOINT);
    assert_eq!(
        model.bundle_status(ENDPOINT, ResourceBundleStatus::Available),
        ResourceBundleStatus::Missing
    );
    model.begin_launch(ENDPOINT, &session(), PROFILE, "x").expect("launch clears it");
    assert!(!model.bundle_unavailable(ENDPOINT));
}

#[test]
fn first_profile_is_selected_and_cycling_wraps() {
    let mut model = RemoteWorkersModel::default();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    assert!(model.selected_profile(ENDPOINT).is_none());
    model.finish_profiles(
        ENDPOINT,
        &session(),
        Ok(vec![profile("first"), profile("second"), profile("third")]),
    );
    let loaded = model.profiles(ENDPOINT).map(<[_]>::len).expect("profiles");
    let mut seen = vec![model.selected_profile(ENDPOINT).map(|p| p.profile_id.clone())];
    for _ in 0..loaded {
        model.cycle_profile(ENDPOINT);
        seen.push(model.selected_profile(ENDPOINT).map(|p| p.profile_id.clone()));
    }
    let expected: Vec<Option<String>> =
        ["first", "second", "third", "first"].iter().map(|id| Some((*id).to_owned())).collect();
    assert_eq!(seen.len(), loaded + 1);
    assert_eq!(seen, expected);
}

#[test]
fn empty_or_failed_profile_lists_select_nothing() {
    let mut model = RemoteWorkersModel::default();
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    model.finish_profiles(ENDPOINT, &session(), Ok(Vec::new()));
    model.cycle_profile(ENDPOINT);
    assert!(model.selected_profile(ENDPOINT).is_none());
    model.begin_profiles(ENDPOINT, session()).expect("capacity");
    model.finish_profiles(ENDPOINT, &session(), Err("refused".to_owned()));
    assert!(model.selected_profile(ENDPOINT).is_none());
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

#[test]
fn consent_requirement_is_per_endpoint_and_cleared_by_a_new_launch() {
    let mut model = ready_model();
    model.require_consent("unknown", true);
    assert!(!model.consent_required("unknown"));
    model.require_consent(ENDPOINT, true);
    assert!(model.consent_required(ENDPOINT));
    model.begin_launch(ENDPOINT, &session(), PROFILE, "run it").expect("launch");
    assert!(!model.consent_required(ENDPOINT));
}
