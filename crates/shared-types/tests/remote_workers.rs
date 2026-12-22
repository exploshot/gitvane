use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::remote_leases::RemoteLeaseId;
use shared_types::remote_protocol::*;
use shared_types::remote_workers::*;

const LEASE: &str = "0123456789abcdef0123456789abcdef";
const PROFILE: &str = "claude-review";
const TASK: &str = "run-243";
const GRANT: &str = "grant-fixture-one";

fn session() -> RemoteSessionId {
    RemoteSessionId::try_from("session-fixture-one".to_owned()).unwrap()
}
fn incarnation() -> RemoteIncarnationId {
    RemoteIncarnationId::try_from("daemon-fixture-one".to_owned()).unwrap()
}
fn grant() -> RemoteGrantId {
    RemoteGrantId::try_from(GRANT.to_owned()).unwrap()
}
fn other_grant() -> RemoteGrantId {
    RemoteGrantId::try_from("grant-fixture-two".to_owned()).unwrap()
}
fn lease(index: usize) -> RemoteLeaseId {
    RemoteLeaseId::try_from(format!("{index:032x}")).unwrap()
}
fn chunk(text: &str) -> WorkerOutputUpdate {
    WorkerOutputUpdate::Chunk {
        stream: WorkerStream::Stdout,
        text: WorkerOutputText::try_from(text.to_owned()).unwrap(),
    }
}
fn finished(outcome: WorkerOutcome) -> WorkerOutputUpdate {
    WorkerOutputUpdate::Finished { outcome }
}
fn granted_frame(
    grant: RemoteGrantId,
    lease: RemoteLeaseId,
    sequence: u64,
    update: WorkerOutputUpdate,
) -> WorkerOutputFrame {
    WorkerOutputFrame::new(
        session(),
        incarnation(),
        grant,
        lease,
        RequestId::new(sequence).unwrap(),
        update,
    )
}
fn frame(lease: RemoteLeaseId, sequence: u64, update: WorkerOutputUpdate) -> WorkerOutputFrame {
    granted_frame(grant(), lease, sequence, update)
}
fn launch_request(id: u64, grant: RemoteGrantId) -> RpcRequest<WorkerControlOperation> {
    RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session(),
        incarnation: incarnation(),
        id: RequestId::new(id).unwrap(),
        grant_id: grant,
        method: RpcMethod::RepositoryWorkerControl,
        params: serde_json::from_value(launch_value()).unwrap(),
    }
}
fn acknowledge(
    request: &RpcRequest<WorkerControlOperation>,
    lease: RemoteLeaseId,
) -> RpcSuccess<WorkerControlResult> {
    let WorkerControlOperation::Launch { profile_id, task_id, .. } = &request.params else {
        panic!("acknowledgement fixtures answer launches only");
    };
    RpcSuccess {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: request.session_id.clone(),
        incarnation: request.incarnation.clone(),
        id: request.id,
        grant_id: request.grant_id.clone(),
        result: WorkerControlResult::Launched {
            profile_id: profile_id.clone(),
            task_id: task_id.clone(),
            lease_id: lease,
        },
    }
}
fn output_order() -> WorkerOutputOrder {
    WorkerOutputOrder::new(session(), incarnation())
}
fn register(
    order: &mut WorkerOutputOrder,
    index: usize,
    grant: RemoteGrantId,
) -> shared_errors::Result<RemoteLeaseId> {
    let request = launch_request(u64::try_from(index).unwrap() + 1, grant);
    order.register(&request, &acknowledge(&request, lease(index)))
}
fn reason(error: Error) -> String {
    match error {
        Error::Validation { reason } => reason,
        other => panic!("expected a validation refusal, got {other:?}"),
    }
}
fn launch_value() -> Value {
    json!({"kind": "launch", "profileId": PROFILE, "taskId": TASK, "input": "Review the diff.\n"})
}
fn launched_value() -> Value {
    json!({"kind": "launched", "profileId": PROFILE, "taskId": TASK, "leaseId": LEASE})
}
#[test]
fn worker_control_is_one_grant_scoped_method_and_launch_acknowledgement_matches_exactly() {
    assert_eq!(
        serde_json::to_value(RpcMethod::RepositoryWorkerControl).unwrap(),
        json!("repository.workerControl")
    );
    let launch: WorkerControlOperation = serde_json::from_value(launch_value()).unwrap();
    let listing: WorkerControlOperation =
        serde_json::from_value(json!({"kind": "listProfiles"})).unwrap();
    assert_eq!(listing, WorkerControlOperation::ListProfiles {});
    for operation in [&launch, &listing] {
        assert_eq!(operation.method(), RpcMethod::RepositoryWorkerControl);
    }
    assert_eq!(serde_json::to_value(&launch).unwrap(), launch_value());
    assert_eq!(serde_json::to_value(&listing).unwrap(), json!({"kind": "listProfiles"}));
    let launched: WorkerControlResult = serde_json::from_value(launched_value()).unwrap();
    assert_eq!(serde_json::to_value(&launched).unwrap(), launched_value());
    assert!(launched.matches(&launch));
    assert!(!launched.matches(&listing));
    let listed: WorkerControlResult =
        serde_json::from_value(json!({"kind": "profilesListed", "profiles": []})).unwrap();
    assert!(listed.matches(&listing));
    assert!(!listed.matches(&launch));
    let mismatches = [("profileId", json!("other-profile")), ("taskId", json!("run-244"))];
    assert_eq!(mismatches.len(), 2);
    for (key, value) in mismatches {
        let mut other = launch_value();
        other[key] = value;
        let other: WorkerControlOperation = serde_json::from_value(other).unwrap();
        assert!(!launched.matches(&other), "{key} mismatch must not acknowledge the launch");
    }
}

#[test]
fn caller_supplied_process_or_lease_authority_is_rejected_as_unknown_fields() {
    let forged = [
        ("executable", json!("/bin/sh")),
        ("argv", json!(["-c", "true"])),
        ("env", json!({"PATH": "/tmp"})),
        ("cwd", json!("/other")),
        ("worktreePath", json!("/other")),
        ("pid", json!(1)),
        ("leaseId", json!(LEASE)),
        ("owner", json!("claimed")),
    ];
    assert_eq!(forged.len(), 8);
    for (key, value) in &forged {
        let mut operation = launch_value();
        operation[*key] = value.clone();
        assert!(serde_json::from_value::<WorkerControlOperation>(operation).is_err(), "{key}");
    }
    let result_forgeries: Vec<_> = forged.iter().filter(|(key, _)| *key != "leaseId").collect();
    assert_eq!(result_forgeries.len(), 7);
    for (key, value) in result_forgeries {
        let mut result = launched_value();
        result[*key] = value.clone();
        assert!(serde_json::from_value::<WorkerControlResult>(result).is_err(), "{key}");
    }
    let unknown = [
        json!({"kind": "listProfiles", "worktreePath": "/other"}),
        json!({"kind": "attach", "leaseId": LEASE}),
        json!({"kind": "launch", "profileId": PROFILE, "taskId": TASK}),
        json!({"kind": "profilesListed", "profiles": [], "tail": "x"}),
    ];
    assert_eq!(unknown.len(), 4);
    for value in &unknown[..3] {
        assert!(serde_json::from_value::<WorkerControlOperation>(value.clone()).is_err());
    }
    assert!(serde_json::from_value::<WorkerControlResult>(unknown[3].clone()).is_err());
    let mut bad_lease = launched_value();
    bad_lease["leaseId"] = json!(LEASE.to_uppercase());
    assert!(serde_json::from_value::<WorkerControlResult>(bad_lease).is_err());
}

#[test]
fn output_frames_round_trip_every_update_through_the_bounded_codec() {
    let updates = [
        chunk("line\n"),
        WorkerOutputUpdate::Chunk {
            stream: WorkerStream::Stderr,
            text: WorkerOutputText::try_from("é".repeat(MAX_WORKER_OUTPUT_CHUNK_BYTES / 2))
                .unwrap(),
        },
        WorkerOutputUpdate::Truncated { dropped_bytes: WorkerDroppedBytes::new(4096).unwrap() },
        WorkerOutputUpdate::FrameLimitExceeded {},
        finished(WorkerOutcome::Exited { code: 0 }),
        finished(WorkerOutcome::Signaled { signal: WorkerSignal::try_from(9u8).unwrap() }),
        finished(WorkerOutcome::Fenced {}),
        finished(WorkerOutcome::LaunchFailed {}),
    ];
    assert_eq!(updates.len(), 8);
    for (index, update) in updates.into_iter().enumerate() {
        let sequence = u64::try_from(index).unwrap() + 1;
        let frame = frame(lease(1), sequence, update);
        let bytes = frame.encode().unwrap();
        assert_eq!(WorkerOutputFrame::decode(&bytes).unwrap(), frame);
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["method"], "worker.output");
        assert_eq!(value["protocolVersion"], REMOTE_PROTOCOL_VERSION);
        assert_eq!(value["grantId"], GRANT);
        assert_eq!(value["leaseId"], json!(format!("{:032x}", 1)));
        assert_eq!(value["sequence"], sequence.to_string());
    }
    let value = serde_json::to_value(frame(
        lease(1),
        1,
        WorkerOutputUpdate::Truncated { dropped_bytes: WorkerDroppedBytes::new(u64::MAX).unwrap() },
    ))
    .unwrap();
    assert_eq!(value["update"], json!({"kind": "truncated", "droppedBytes": u64::MAX.to_string()}));
    assert!(WorkerDroppedBytes::new(0).is_err());
    assert!(WorkerOutputText::try_from("é".repeat(MAX_WORKER_OUTPUT_CHUNK_BYTES / 2 + 1)).is_err());
}

#[test]
fn frame_size_is_refused_before_parsing_and_the_worst_case_fits_the_bound() {
    let mut padded = frame(lease(1), 1, chunk("line")).encode().unwrap();
    padded.resize(MAX_WORKER_OUTPUT_FRAME_BYTES + 1, b' ');
    assert!(serde_json::from_slice::<WorkerOutputFrame>(&padded).is_ok());
    assert_eq!(
        reason(WorkerOutputFrame::decode(&padded).unwrap_err()),
        INVALID_WORKER_OUTPUT.to_owned()
    );

    let widest_session = RemoteSessionId::try_from("s".repeat(128)).unwrap();
    let widest_incarnation = RemoteIncarnationId::try_from("i".repeat(128)).unwrap();
    let control_text = "\u{1}".repeat(MAX_WORKER_OUTPUT_CHUNK_BYTES);
    let widest_grant = RemoteGrantId::try_from("g".repeat(128)).unwrap();
    let worst = WorkerOutputFrame::new(
        widest_session,
        widest_incarnation,
        widest_grant,
        lease(usize::MAX),
        RequestId::new(u64::MAX).unwrap(),
        WorkerOutputUpdate::Chunk {
            stream: WorkerStream::Stderr,
            text: WorkerOutputText::try_from(control_text).unwrap(),
        },
    );
    let bytes = worst.encode().unwrap();
    assert!(bytes.len() > MAX_WORKER_OUTPUT_CHUNK_BYTES * WORKER_OUTPUT_JSON_ESCAPE_FACTOR);
    assert!(bytes.len() <= MAX_WORKER_OUTPUT_FRAME_BYTES);
    assert_eq!(WorkerOutputFrame::decode(&bytes).unwrap(), worst);
}

#[test]
fn output_requires_a_registered_lease_under_its_authorized_grant() {
    let mut order = output_order();
    let unregistered = order.accept(&frame(lease(1), 1, chunk("x"))).unwrap_err();
    assert_eq!(reason(unregistered), WORKER_OUTPUT_UNREGISTERED_LEASE);
    assert_eq!(order.active_len(), 0);
    assert_eq!(register(&mut order, 1, grant()).unwrap(), lease(1));
    assert_eq!(register(&mut order, 2, other_grant()).unwrap(), lease(2));
    assert_eq!(order.active_len(), 2);

    let foreign_session = WorkerOutputFrame::new(
        RemoteSessionId::try_from("session-fixture-two".to_owned()).unwrap(),
        incarnation(),
        grant(),
        lease(1),
        RequestId::new(1).unwrap(),
        chunk("x"),
    );
    let foreign_incarnation = WorkerOutputFrame::new(
        session(),
        RemoteIncarnationId::try_from("daemon-fixture-two".to_owned()).unwrap(),
        grant(),
        lease(1),
        RequestId::new(1).unwrap(),
        chunk("x"),
    );
    for foreign in [foreign_session, foreign_incarnation] {
        assert_eq!(reason(order.accept(&foreign).unwrap_err()), WORKER_OUTPUT_FOREIGN_SESSION);
    }

    let unknown_grant = RemoteGrantId::try_from("grant-fixture-unknown".to_owned()).unwrap();
    let claimed =
        [(other_grant(), lease(1)), (unknown_grant.clone(), lease(1)), (grant(), lease(2))];
    assert_eq!(claimed.len(), 3);
    for (claimed_grant, claimed_lease) in claimed {
        let forged = granted_frame(claimed_grant, claimed_lease, 1, chunk("x"));
        assert_eq!(reason(order.accept(&forged).unwrap_err()), WORKER_OUTPUT_FOREIGN_GRANT);
    }
    let stray = granted_frame(unknown_grant, lease(3), 1, chunk("x"));
    assert_eq!(reason(order.accept(&stray).unwrap_err()), WORKER_OUTPUT_UNREGISTERED_LEASE);

    order.accept(&frame(lease(1), 1, chunk("x"))).unwrap();
    order.accept(&granted_frame(other_grant(), lease(2), 1, chunk("x"))).unwrap();
    let switched = granted_frame(other_grant(), lease(1), 2, chunk("x"));
    assert_eq!(reason(order.accept(&switched).unwrap_err()), WORKER_OUTPUT_FOREIGN_GRANT);
    for sequence in [1, 3] {
        let refused = order.accept(&frame(lease(1), sequence, chunk("x"))).unwrap_err();
        assert_eq!(reason(refused), WORKER_OUTPUT_OUT_OF_ORDER);
    }
    let truncated =
        WorkerOutputUpdate::Truncated { dropped_bytes: WorkerDroppedBytes::new(1).unwrap() };
    order.accept(&frame(lease(1), 2, truncated)).unwrap();
    order.accept(&frame(lease(1), 3, finished(WorkerOutcome::Fenced {}))).unwrap();
    assert_eq!(order.active_len(), 1);
    for sequence in [4, 1] {
        let replay = order.accept(&frame(lease(1), sequence, chunk("x"))).unwrap_err();
        assert_eq!(reason(replay), WORKER_OUTPUT_UNREGISTERED_LEASE);
    }
}

#[test]
fn registration_requires_the_exact_launch_acknowledgement_and_no_live_duplicate() {
    let mut order = output_order();
    let request = launch_request(1, grant());
    let valid = acknowledge(&request, lease(1));
    let mut wrong_grant = valid.clone();
    wrong_grant.grant_id = other_grant();
    let mut wrong_id = valid.clone();
    wrong_id.id = RequestId::new(2).unwrap();
    let mut wrong_session = valid.clone();
    wrong_session.session_id = RemoteSessionId::try_from("session-fixture-two".to_owned()).unwrap();
    let mut wrong_incarnation = valid.clone();
    wrong_incarnation.incarnation =
        RemoteIncarnationId::try_from("daemon-fixture-two".to_owned()).unwrap();
    let mut wrong_task = valid.clone();
    let mut other_task = launched_value();
    other_task["taskId"] = json!("run-244");
    wrong_task.result = serde_json::from_value(other_task).unwrap();
    let mut listed = valid.clone();
    listed.result =
        serde_json::from_value(json!({"kind": "profilesListed", "profiles": []})).unwrap();
    let refused = [wrong_grant, wrong_id, wrong_session, wrong_incarnation, wrong_task, listed];
    assert_eq!(refused.len(), 6);
    for acknowledgement in &refused {
        let refusal = order.register(&request, acknowledgement).unwrap_err();
        assert_eq!(reason(refusal), WORKER_LAUNCH_NOT_ACKNOWLEDGED);
    }
    let mut wrong_method = request.clone();
    wrong_method.method = RpcMethod::RepositoryLeaseControl;
    let mut listing = request.clone();
    listing.params = WorkerControlOperation::ListProfiles {};
    for mismatched in [&wrong_method, &listing] {
        let refusal = order.register(mismatched, &valid).unwrap_err();
        assert_eq!(reason(refusal), WORKER_LAUNCH_NOT_ACKNOWLEDGED);
    }
    let mut foreign = request.clone();
    foreign.session_id = RemoteSessionId::try_from("session-fixture-two".to_owned()).unwrap();
    let refusal = order.register(&foreign, &acknowledge(&foreign, lease(1))).unwrap_err();
    assert_eq!(reason(refusal), WORKER_OUTPUT_FOREIGN_SESSION);
    assert_eq!(order.active_len(), 0);

    assert_eq!(order.register(&request, &valid).unwrap(), lease(1));
    let second = launch_request(2, other_grant());
    let duplicates = [(request, valid), (second.clone(), acknowledge(&second, lease(1)))];
    assert_eq!(duplicates.len(), 2);
    for (duplicate_request, duplicate) in &duplicates {
        let refusal = order.register(duplicate_request, duplicate).unwrap_err();
        assert_eq!(reason(refusal), WORKER_LEASE_ALREADY_REGISTERED);
    }
    assert_eq!(order.active_len(), 1);
    let claimed = granted_frame(other_grant(), lease(1), 1, chunk("x"));
    assert_eq!(reason(order.accept(&claimed).unwrap_err()), WORKER_OUTPUT_FOREIGN_GRANT);
}
