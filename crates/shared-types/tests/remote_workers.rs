use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::remote_clone::CloneProgressFrame;
use shared_types::remote_codec::ProtocolBinding;
use shared_types::remote_events::{RepositoryInvalidation, ServerMessage};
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
fn profile(index: usize) -> Value {
    json!({"profileId": format!("profile-{index}"), "label": format!("Profile {index}")})
}
fn handshake() -> (ClientHello, ServerWelcome) {
    let nonce = HandshakeNonce::try_from("client-nonce-fixture-1".to_owned()).unwrap();
    (
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: nonce.clone(),
            client_version: ProtocolText::try_from("test".to_owned()).unwrap(),
        },
        ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: nonce,
            session_id: session(),
            incarnation: incarnation(),
            daemon_version: ProtocolText::try_from("test".to_owned()).unwrap(),
            request_bytes: MAX_REQUEST_BYTES,
            response_bytes: MAX_RESPONSE_BYTES,
        },
    )
}

#[test]
fn worker_control_is_one_grant_scoped_method_and_launch_acknowledgement_matches_exactly() {
    assert_eq!(REMOTE_PROTOCOL_VERSION, 17);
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
fn profile_task_and_input_values_are_bounded_and_validated() {
    let valid_profiles = ["a".to_owned(), PROFILE.to_owned(), "x".repeat(64), "a-1".to_owned()];
    let invalid_profiles = [
        String::new(),
        "-lead".to_owned(),
        "Upper".to_owned(),
        "has space".to_owned(),
        "a/b".to_owned(),
        "a_b".to_owned(),
        "é".to_owned(),
        "x".repeat(65),
    ];
    assert_eq!((valid_profiles.len(), invalid_profiles.len()), (4, 8));
    for value in valid_profiles {
        assert!(WorkerProfileId::try_from(value).is_ok());
    }
    for value in invalid_profiles {
        assert!(WorkerProfileId::try_from(value.clone()).is_err(), "{value:?}");
    }
    let valid_tasks = [TASK.to_owned(), "x".repeat(256)];
    let invalid_tasks = [
        "".to_owned(),
        " ".to_owned(),
        "x".repeat(257),
        "a\nb".to_owned(),
        "a\u{202e}b".to_owned(),
    ];
    assert_eq!((valid_tasks.len(), invalid_tasks.len()), (2, 5));
    for value in valid_tasks {
        assert!(WorkerTaskId::try_from(value.clone()).is_ok());
        assert!(WorkerProfileLabel::try_from(value).is_ok());
    }
    for value in invalid_tasks {
        assert!(WorkerTaskId::try_from(value.clone()).is_err(), "{value:?}");
        assert!(WorkerProfileLabel::try_from(value.clone()).is_err(), "{value:?}");
    }
    let valid_inputs = [
        "Review.\n\tNext\r\n".to_owned(),
        "x".repeat(MAX_WORKER_TASK_INPUT_BYTES),
        "\"".repeat(MAX_WORKER_TASK_INPUT_BYTES),
    ];
    let invalid_inputs = [
        String::new(),
        " \n\t".to_owned(),
        "x".repeat(MAX_WORKER_TASK_INPUT_BYTES + 1),
        "a\0b".to_owned(),
        "a\u{1b}[31m".to_owned(),
        "a\u{7f}".to_owned(),
        "a\u{85}".to_owned(),
    ];
    assert_eq!((valid_inputs.len(), invalid_inputs.len()), (3, 7));
    for value in valid_inputs {
        assert!(WorkerTaskInput::try_from(value).is_ok());
    }
    for value in invalid_inputs {
        let mut operation = launch_value();
        operation["input"] = json!(value);
        assert!(serde_json::from_value::<WorkerControlOperation>(operation).is_err());
        assert!(WorkerTaskInput::try_from(value).is_err());
    }
}

#[test]
fn a_maximal_worst_case_escaped_launch_fits_the_request_frame() {
    let (hello, welcome) = handshake();
    let binding = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    let escaped = ["\"", "\\", "\n", "\t", "\r"];
    assert_eq!(escaped.len(), 5);
    for character in escaped {
        let input = format!("x{}", character.repeat(MAX_WORKER_TASK_INPUT_BYTES - 1));
        let request = RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: session(),
            incarnation: incarnation(),
            id: RequestId::new(1).unwrap(),
            grant_id: grant(),
            method: RpcMethod::RepositoryWorkerControl,
            params: WorkerControlOperation::Launch {
                profile_id: WorkerProfileId::try_from(PROFILE.to_owned()).unwrap(),
                task_id: WorkerTaskId::try_from("x".repeat(256)).unwrap(),
                input: WorkerTaskInput::try_from(input).unwrap(),
            },
        };
        let bytes = binding.encode_request(&request).unwrap();
        assert!(bytes.len() >= 2 * (MAX_WORKER_TASK_INPUT_BYTES - 1), "{character:?} unescaped");
        assert!(bytes.len() <= MAX_REQUEST_BYTES);
        let decoded = binding.decode_request::<WorkerControlOperation>(&bytes).unwrap();
        assert_eq!(decoded, request);
    }
}

#[test]
fn profile_listings_are_bounded_unique_and_strict() {
    let full: Vec<Value> = (0..MAX_WORKER_PROFILES).map(profile).collect();
    assert_eq!(full.len(), 32);
    let list: WorkerProfileList = serde_json::from_value(json!(full)).unwrap();
    assert_eq!(list.profiles().len(), MAX_WORKER_PROFILES);
    assert_eq!(serde_json::to_value(&list).unwrap(), json!(full));
    let listed: WorkerControlResult =
        serde_json::from_value(json!({"kind": "profilesListed", "profiles": full})).unwrap();
    assert!(listed.matches(&WorkerControlOperation::ListProfiles {}));
    let empty: WorkerProfileList = serde_json::from_value(json!([])).unwrap();
    assert!(empty.profiles().is_empty());

    let oversized: Vec<Value> = (0..=MAX_WORKER_PROFILES).map(profile).collect();
    assert_eq!(oversized.len(), MAX_WORKER_PROFILES + 1);
    let encoded = serde_json::to_string(&oversized).unwrap();
    assert!(serde_json::from_str::<WorkerProfileList>(&encoded).is_err());
    assert!(serde_json::from_value::<WorkerProfileList>(json!(oversized)).is_err());
    let profiles: Vec<WorkerProfile> =
        oversized.into_iter().map(|value| serde_json::from_value(value).unwrap()).collect();
    assert!(WorkerProfileList::try_from(profiles).is_err());

    let mut unknown = profile(1);
    unknown["executable"] = json!("/bin/sh");
    let mut blank = profile(1);
    blank["label"] = json!(" ");
    let rejected = [json!([profile(1), profile(1)]), json!([unknown]), json!([blank]), json!({})];
    assert_eq!(rejected.len(), 4);
    for value in rejected {
        assert!(serde_json::from_value::<WorkerProfileList>(value).is_err());
    }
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

type FrameMutation = (&'static str, fn(&mut Value));

#[test]
fn malformed_output_frames_are_refused_by_type_not_by_consumer_checks() {
    let base = serde_json::to_value(frame(lease(1), 1, chunk("line"))).unwrap();
    let mutations: [FrameMutation; 21] = [
        ("unknown top-level field", |v| v["tail"] = json!("x")),
        ("missing grant", |v| {
            v.as_object_mut().unwrap().remove("grantId");
        }),
        ("invalid grant", |v| v["grantId"] = json!("grant/one")),
        ("unknown update field", |v| v["update"]["pid"] = json!(1)),
        ("stale protocol", |v| v["protocolVersion"] = json!(2)),
        ("foreign method", |v| v["method"] = json!("clone.progress")),
        ("zero sequence", |v| v["sequence"] = json!("0")),
        ("numeric sequence", |v| v["sequence"] = json!(1)),
        ("uppercase lease", |v| v["leaseId"] = json!(LEASE.to_uppercase())),
        ("missing lease", |v| {
            v.as_object_mut().unwrap().remove("leaseId");
        }),
        ("tail update", |v| v["update"] = json!({"kind": "tail", "text": "x"})),
        ("empty text", |v| v["update"]["text"] = json!("")),
        ("oversized text", |v| {
            v["update"]["text"] = json!("x".repeat(MAX_WORKER_OUTPUT_CHUNK_BYTES + 1))
        }),
        ("stdin stream", |v| v["update"]["stream"] = json!("stdin")),
        ("zero dropped", |v| v["update"] = json!({"kind": "truncated", "droppedBytes": "0"})),
        ("numeric dropped", |v| v["update"] = json!({"kind": "truncated", "droppedBytes": 4})),
        ("exit code overflow", |v| {
            v["update"] = json!({"kind": "finished", "outcome": {"kind": "exited", "code": 256}})
        }),
        ("signal zero", |v| {
            v["update"] = json!({"kind": "finished", "outcome": {"kind": "signaled", "signal": 0}})
        }),
        ("signal overflow", |v| {
            v["update"] = json!({"kind": "finished", "outcome": {"kind": "signaled", "signal": 65}})
        }),
        ("outcome field", |v| {
            v["update"] = json!({"kind": "finished", "outcome": {"kind": "fenced", "by": "x"}})
        }),
        ("launch failed outcome field", |v| {
            v["update"] =
                json!({"kind": "finished", "outcome": {"kind": "launchFailed", "by": "x"}})
        }),
    ];
    assert_eq!(mutations.len(), 21);
    for (label, mutate) in mutations {
        let mut value = base.clone();
        mutate(&mut value);
        assert!(serde_json::from_value::<WorkerOutputFrame>(value.clone()).is_err(), "{label}");
        let bytes = serde_json::to_vec(&value).unwrap();
        assert!(WorkerOutputFrame::decode(&bytes).is_err(), "{label}");
    }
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
fn output_frames_classify_only_as_worker_output_server_messages() {
    let encoded = serde_json::to_value(frame(lease(1), 1, chunk("x"))).unwrap();
    let decoded: ServerMessage<Value> = serde_json::from_value(encoded.clone()).unwrap();
    assert!(matches!(decoded, ServerMessage::WorkerOutput(_)));
    assert!(serde_json::from_value::<RpcResponse<Value>>(encoded.clone()).is_err());
    assert!(serde_json::from_value::<CloneProgressFrame>(encoded.clone()).is_err());
    assert!(serde_json::from_value::<RepositoryInvalidation>(encoded).is_err());

    let response = json!({
        "jsonrpc": "2.0", "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "sessionId": "session-fixture-one", "incarnation": "daemon-fixture-one",
        "id": "1", "grantId": "grant-fixture-one", "result": launched_value(),
    });
    let decoded: ServerMessage<WorkerControlResult> =
        serde_json::from_value(response.clone()).unwrap();
    assert!(matches!(decoded, ServerMessage::Response(RpcResponse::Success(_))));
    assert!(serde_json::from_value::<WorkerOutputFrame>(response).is_err());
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
    let duplicates =
        [(request.clone(), valid.clone()), (second.clone(), acknowledge(&second, lease(1)))];
    assert_eq!(duplicates.len(), 2);
    for (duplicate_request, duplicate) in &duplicates {
        let refusal = order.register(duplicate_request, duplicate).unwrap_err();
        assert_eq!(reason(refusal), WORKER_LEASE_ALREADY_REGISTERED);
    }
    assert_eq!(order.active_len(), 1);
    let claimed = granted_frame(other_grant(), lease(1), 1, chunk("x"));
    assert_eq!(reason(order.accept(&claimed).unwrap_err()), WORKER_OUTPUT_FOREIGN_GRANT);
}

#[test]
fn registrations_are_bounded_and_released_on_finish_without_tombstones() {
    let mut order = output_order();
    for index in 0..MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION {
        register(&mut order, index, grant()).unwrap();
    }
    assert_eq!(order.active_len(), MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION);
    let overflow = MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION;
    let refused = register(&mut order, overflow, grant()).unwrap_err();
    assert_eq!(reason(refused), WORKER_OUTPUT_CAPACITY);
    let unregistered = order.accept(&frame(lease(overflow), 1, chunk("x"))).unwrap_err();
    assert_eq!(reason(unregistered), WORKER_OUTPUT_UNREGISTERED_LEASE);
    order.accept(&frame(lease(0), 1, finished(WorkerOutcome::Exited { code: 1 }))).unwrap();
    assert_eq!(order.active_len(), MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION - 1);
    register(&mut order, overflow, grant()).unwrap();
    order.accept(&frame(lease(overflow), 1, chunk("x"))).unwrap();
    assert_eq!(order.active_len(), MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION);

    let mut churn = output_order();
    let launches = 72;
    for index in 0..launches {
        register(&mut churn, index, grant()).unwrap();
        churn.accept(&frame(lease(index), 1, chunk("x"))).unwrap();
        churn.accept(&frame(lease(index), 2, finished(WorkerOutcome::Exited { code: 0 }))).unwrap();
        assert_eq!(churn.active_len(), 0);
    }
    let replays: Vec<_> = [0, launches / 2, launches - 1]
        .into_iter()
        .flat_map(|index| [1, 2, 3].map(|sequence| (index, sequence)))
        .collect();
    assert_eq!(replays.len(), 9);
    for (index, sequence) in replays {
        let replay = churn.accept(&frame(lease(index), sequence, chunk("x"))).unwrap_err();
        assert_eq!(reason(replay), WORKER_OUTPUT_UNREGISTERED_LEASE, "{index}:{sequence}");
    }
    assert_eq!(churn.active_len(), 0);
}

#[test]
fn empty_struct_variants_round_trip_and_reject_extra_fields() {
    let list_profiles = WorkerControlOperation::ListProfiles {};
    let list_profiles_json = json!({"kind": "listProfiles"});
    assert_eq!(serde_json::to_value(&list_profiles).unwrap(), list_profiles_json);
    assert_eq!(
        serde_json::from_value::<WorkerControlOperation>(list_profiles_json).unwrap(),
        list_profiles
    );
    assert!(
        serde_json::from_value::<WorkerControlOperation>(
            json!({"kind": "listProfiles", "extra": "field"})
        )
        .is_err()
    );

    let fenced = WorkerOutcome::Fenced {};
    let fenced_json = json!({"kind": "fenced"});
    assert_eq!(serde_json::to_value(fenced).unwrap(), fenced_json);
    assert_eq!(serde_json::from_value::<WorkerOutcome>(fenced_json).unwrap(), fenced);
    assert!(
        serde_json::from_value::<WorkerOutcome>(json!({"kind": "fenced", "extra": "field"}))
            .is_err()
    );

    let finished_fenced = WorkerOutputUpdate::Finished { outcome: fenced };
    let finished_fenced_json = json!({"kind": "finished", "outcome": {"kind": "fenced"}});
    assert_eq!(serde_json::to_value(&finished_fenced).unwrap(), finished_fenced_json);
    assert_eq!(
        serde_json::from_value::<WorkerOutputUpdate>(finished_fenced_json).unwrap(),
        finished_fenced
    );
    assert!(
        serde_json::from_value::<WorkerOutputUpdate>(
            json!({"kind": "finished", "outcome": {"kind": "fenced", "extra": "field"}})
        )
        .is_err()
    );

    let launch_failed = WorkerOutcome::LaunchFailed {};
    let launch_failed_json = json!({"kind": "launchFailed"});
    assert_eq!(serde_json::to_value(launch_failed).unwrap(), launch_failed_json);
    assert_eq!(serde_json::from_value::<WorkerOutcome>(launch_failed_json).unwrap(), launch_failed);
    assert!(
        serde_json::from_value::<WorkerOutcome>(json!({"kind": "launchFailed", "extra": "field"}))
            .is_err()
    );

    let finished_launch_failed = WorkerOutputUpdate::Finished { outcome: launch_failed };
    let finished_launch_failed_json =
        json!({"kind": "finished", "outcome": {"kind": "launchFailed"}});
    assert_eq!(serde_json::to_value(&finished_launch_failed).unwrap(), finished_launch_failed_json);
    assert_eq!(
        serde_json::from_value::<WorkerOutputUpdate>(finished_launch_failed_json).unwrap(),
        finished_launch_failed
    );
    assert!(
        serde_json::from_value::<WorkerOutputUpdate>(
            json!({"kind": "finished", "outcome": {"kind": "launchFailed", "extra": "field"}})
        )
        .is_err()
    );
}
