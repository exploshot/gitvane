use serde_json::{Value, json};
use shared_types::agent_history::AgentArtifactChunk;
use shared_types::agent_runtime::{AgentRunId, IsolationClass};
use shared_types::microvm::{GuestArchitecture, SessionDescription};
use shared_types::remote_leases::{
    LeaseControlOperation, LeaseControlResult, MAX_REMOTE_LEASES, RemoteLeaseId, RemoteLeaseList,
};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
    ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcMethod, RpcOperation, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use shared_types::remote_workers::{
    MAX_WORKER_PROFILES, WorkerControlOperation, WorkerControlResult, WorkerProfile,
    WorkerProfileId, WorkerProfileLabel, WorkerProfileList, WorkerTaskId, WorkerTaskInput,
};
use shared_types::{AgentLeaseStatus, AgentWorktreeLease, HistoryIndexStatus};
use std::collections::BTreeSet;
use workspace_runtime::agent_author::{AuthorArtifact, AuthorArtifactUnavailableReason};
use workspace_runtime::agent_run_ownership::{OwnershipField, OwnershipFieldResult, OwnershipPage};
use workspace_runtime::agent_run_remote::{AgentRunOperation, AgentRunResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::remote_codec::ProtocolBinding;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const LEASE: &str = "0123456789abcdef0123456789abcdef";
const OTHER_LEASE: &str = "fedcba9876543210fedcba9876543210";
const PROFILE: &str = "codex";
const OTHER_PROFILE: &str = "claude";
const LABEL: &str = "Codex";
const TASK: &str = "task-1";
const OTHER_TASK: &str = "task-2";
const INPUT: &str = "review the diff\n";
const WORKTREE: &str = "/srv/worktrees/feature";
const OWNER: &str = "remote-session";
const REMAINING_MS: u64 = 1_000;
const EXCESS_REMAINING_MS: u64 = 3_600_001;
const LEASE_KINDS: [&str; 2] = ["list", "break"];
const WORKER_KINDS: [&str; 2] = ["listProfiles", "launch"];

#[test]
fn agent_run_and_conflict_dispatch_keep_distinct_remote_methods() {
    let operations = [
        (
            RepositoryOperation::AgentRun(AgentRunOperation::List { cursor: None, limit: 1 }),
            RpcMethod::RepositoryAgentRun,
            json!({"kind":"agentRun","request":{"kind":"list","request":{"cursor":null,"limit":1}}}),
        ),
        (
            RepositoryOperation::ConflictDispatch {
                operation_id: "paused".to_owned(),
                branch_name: "feature".to_owned(),
                account_id: "account".to_owned(),
                model_id: "model".to_owned(),
            },
            RpcMethod::RepositoryConflictDispatch,
            json!({"kind":"conflictDispatch","request":{"operationId":"paused","branchName":"feature","accountId":"account","modelId":"model"}}),
        ),
    ];
    for (operation, method, expected) in operations {
        assert_eq!(operation.method(), method);
        assert_eq!(wire(&operation), expected);
        let decoded: RepositoryOperation = serde_json::from_value(expected).unwrap();
        assert_eq!(decoded.method(), method);
    }
}

#[test]
fn agent_inspection_reads_have_exact_remote_shapes_and_matching_results() {
    let run_id = AgentRunId::from_bytes([7; 16]);
    let operations = [
        (
            AgentRunOperation::Artifact {
                run_id,
                artifact_id: "artifact-1".to_owned(),
                offset: 2,
                max_bytes: 8,
            },
            json!({"kind":"artifact","request":{"runId":run_id.to_hex(),"artifactId":"artifact-1","offset":2,"maxBytes":8}}),
        ),
        (
            AgentRunOperation::Author { run_id },
            json!({"kind":"author","request":{"runId":run_id.to_hex()}}),
        ),
        (
            AgentRunOperation::Session { run_id },
            json!({"kind":"session","request":{"runId":run_id.to_hex()}}),
        ),
        (
            AgentRunOperation::Owners { cursor: None },
            json!({"kind":"owners","request":{"cursor":null}}),
        ),
        (
            AgentRunOperation::OwnerField {
                cursor: "v2:cursor".to_owned(),
                field: OwnershipField::LockReason,
                offset: 2,
                revision: Some("v1:revision".to_owned()),
            },
            json!({"kind":"ownerField","request":{"cursor":"v2:cursor","field":"lock-reason","offset":2,"revision":"v1:revision"}}),
        ),
    ];
    let results = [
        AgentRunResult::Artifact(AgentArtifactChunk {
            artifact_id: "artifact-1".to_owned(),
            offset: 2,
            bytes: vec![1, 2],
            eof: true,
        }),
        AgentRunResult::Author(AuthorArtifact::Unavailable {
            reason: AuthorArtifactUnavailableReason::RepositoryUnavailable,
        }),
        AgentRunResult::Session(
            SessionDescription::new(
                run_id,
                IsolationClass::MicroVm,
                GuestArchitecture::X86_64,
                "0".repeat(64),
            )
            .unwrap(),
        ),
        AgentRunResult::Owners(OwnershipPage::CursorChanged),
        AgentRunResult::OwnerField(OwnershipFieldResult::Changed {
            field: OwnershipField::LockReason,
        }),
    ];
    assert!(!operations.is_empty());
    assert_eq!(operations.len(), results.len());
    assert_eq!(operations.len(), 5);
    for (index, (operation, expected)) in operations.iter().enumerate() {
        let request = RepositoryOperation::AgentRun(operation.clone());
        assert_eq!(request.method(), RpcMethod::RepositoryAgentRun);
        assert_eq!(&wire(operation), expected);
        let decoded: AgentRunOperation = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(&wire(&decoded), expected);
        for (result_index, result) in results.iter().enumerate() {
            assert_eq!(result.matches(operation), index == result_index);
        }
        let encoded = wire(&results[index]);
        let decoded: AgentRunResult = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(wire(&decoded), encoded);
    }
}

fn lease_id(value: &str) -> RemoteLeaseId {
    RemoteLeaseId::try_from(value.to_owned()).unwrap()
}
fn profile_id(value: &str) -> WorkerProfileId {
    WorkerProfileId::try_from(value.to_owned()).unwrap()
}
fn task_id(value: &str) -> WorkerTaskId {
    WorkerTaskId::try_from(value.to_owned()).unwrap()
}
fn wire<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}
fn status() -> Value {
    wire(&AgentLeaseStatus::Active)
}
fn lease(id: &str) -> AgentWorktreeLease {
    AgentWorktreeLease {
        lease_id: id.to_owned(),
        worktree_path: WORKTREE.to_owned(),
        owner: OWNER.to_owned(),
        task_id: TASK.to_owned(),
        remaining_ms: REMAINING_MS,
        status: AgentLeaseStatus::Active,
    }
}
fn launch(profile: &str, task: &str) -> WorkerControlOperation {
    WorkerControlOperation::Launch {
        profile_id: profile_id(profile),
        task_id: task_id(task),
        input: WorkerTaskInput::try_from(INPUT.to_owned()).unwrap(),
    }
}
fn launched(profile: &str, task: &str, lease: &str) -> WorkerControlResult {
    WorkerControlResult::Launched {
        profile_id: profile_id(profile),
        task_id: task_id(task),
        lease_id: lease_id(lease),
    }
}
fn listed() -> LeaseControlResult {
    LeaseControlResult::Listed { leases: RemoteLeaseList::try_from(vec![lease(LEASE)]).unwrap() }
}
fn profiles() -> WorkerControlResult {
    let profile = WorkerProfile {
        profile_id: profile_id(PROFILE),
        label: WorkerProfileLabel::try_from(LABEL.to_owned()).unwrap(),
    };
    WorkerControlResult::ProfilesListed {
        profiles: WorkerProfileList::try_from(vec![profile]).unwrap(),
    }
}
fn read() -> (ReadOperation, ReadResult) {
    let status = HistoryIndexStatus {
        refs: Vec::new(),
        snapshot: "snapshot".into(),
        indexed_count: 0,
        is_complete: true,
        total_count: Some(0),
    };
    (
        ReadOperation::CommitIndexProgress { snapshot: "snapshot".into() },
        ReadResult::CommitIndexProgress(status),
    )
}
fn operations() -> Vec<(RepositoryOperation, Value, RpcMethod)> {
    vec![
        (
            LeaseControlOperation::List {}.into(),
            json!({"kind": "leaseControl", "request": {"kind": "list"}}),
            RpcMethod::RepositoryLeaseControl,
        ),
        (
            LeaseControlOperation::Break { lease_id: lease_id(LEASE) }.into(),
            json!({"kind": "leaseControl", "request": {"kind": "break", "leaseId": LEASE}}),
            RpcMethod::RepositoryLeaseControl,
        ),
        (
            WorkerControlOperation::ListProfiles {}.into(),
            json!({"kind": "workerControl", "request": {"kind": "listProfiles"}}),
            RpcMethod::RepositoryWorkerControl,
        ),
        (
            launch(PROFILE, TASK).into(),
            json!({"kind": "workerControl", "request": {
                "kind": "launch", "profileId": PROFILE, "taskId": TASK, "input": INPUT
            }}),
            RpcMethod::RepositoryWorkerControl,
        ),
    ]
}
fn results() -> Vec<(RepositoryResult, Value)> {
    vec![
        (
            RepositoryResult::LeaseControl(listed()),
            json!({"kind": "leaseControl", "result": {"kind": "listed", "leases": [{
                "leaseId": LEASE, "worktreePath": WORKTREE, "owner": OWNER,
                "taskId": TASK, "remainingMs": REMAINING_MS, "status": status()
            }]}}),
        ),
        (
            RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested {
                lease_id: lease_id(LEASE),
            }),
            json!({"kind": "leaseControl", "result": {"kind": "breakRequested", "leaseId": LEASE}}),
        ),
        (
            RepositoryResult::WorkerControl(profiles()),
            json!({"kind": "workerControl", "result": {"kind": "profilesListed", "profiles": [
                {"profileId": PROFILE, "label": LABEL}
            ]}}),
        ),
        (
            RepositoryResult::WorkerControl(launched(PROFILE, TASK, LEASE)),
            json!({"kind": "workerControl", "result": {
                "kind": "launched", "profileId": PROFILE, "taskId": TASK, "leaseId": LEASE
            }}),
        ),
    ]
}
fn welcome() -> (ClientHello, ServerWelcome) {
    let nonce = HandshakeNonce::try_from("control-nonce-fixture".to_owned()).unwrap();
    (
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: nonce.clone(),
            client_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        },
        ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: nonce,
            session_id: RemoteSessionId::try_from("control-session-fixture".to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from("control-incarnation-fixture".to_owned())
                .unwrap(),
            daemon_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
            request_bytes: MAX_REQUEST_BYTES,
            response_bytes: MAX_RESPONSE_BYTES,
        },
    )
}
fn with(mut value: Value, pointer: &str, field: &str, replacement: Value) -> Value {
    value.pointer_mut(pointer).unwrap().as_object_mut().unwrap().insert(field.into(), replacement);
    value
}
fn decodes<T: serde::de::DeserializeOwned>(value: &Value) -> bool {
    serde_json::from_value::<T>(value.clone()).is_ok()
}
fn without(mut value: Value, pointer: &str, field: &str) -> Value {
    value.pointer_mut(pointer).unwrap().as_object_mut().unwrap().remove(field).unwrap();
    value
}

#[test]
fn control_wrappers_have_exact_camel_case_wire_shapes_and_route_methods() {
    let operations = operations();
    let mut kinds = BTreeSet::new();
    let mut methods = BTreeSet::new();
    for (operation, expected, method) in &operations {
        assert_eq!(&wire(operation), expected);
        let decoded: RepositoryOperation = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(&wire(&decoded), expected);
        assert_eq!(decoded.method(), *method);
        kinds.insert(expected["request"]["kind"].as_str().unwrap().to_owned());
        methods.insert(format!("{method:?}"));
    }
    let expected_kinds: BTreeSet<_> =
        LEASE_KINDS.iter().chain(WORKER_KINDS.iter()).map(|kind| (*kind).to_owned()).collect();
    assert_eq!(kinds, expected_kinds);
    assert_eq!(kinds.len(), operations.len());
    assert_eq!(methods.len(), 2);
    let results = results();
    for (result, expected) in &results {
        assert_eq!(&wire(result), expected);
        let decoded: RepositoryResult = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(&wire(&decoded), expected);
    }
    assert_eq!(results.len(), operations.len());
}

#[test]
fn control_requests_and_responses_cross_the_protocol_envelope() {
    let (hello, welcome) = welcome();
    let codec = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    let pairs: Vec<_> = operations().into_iter().zip(results()).collect();
    let mut crossed = 0;
    for (number, ((operation, expected, method), (result, _))) in (1..).zip(pairs.iter()) {
        let request = RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            id: RequestId::new(number).unwrap(),
            grant_id: RemoteGrantId::try_from("control-grant-fixture".to_owned()).unwrap(),
            method: *method,
            params: operation.clone(),
        };
        let bytes = codec.encode_request(&request).unwrap();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(&json["params"], expected);
        assert_eq!(json["method"], wire(method));
        let decoded = codec.decode_request::<RepositoryOperation>(&bytes).unwrap();
        assert_eq!(decoded.method, decoded.params.method());
        let response = RpcResponse::Success(RpcSuccess {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: request.session_id.clone(),
            incarnation: request.incarnation.clone(),
            id: request.id,
            grant_id: request.grant_id.clone(),
            result: result.clone(),
        });
        let encoded = codec.encode_response(&response, &request).unwrap();
        let RpcResponse::Success(success) =
            codec.decode_response::<RepositoryResult, _>(&encoded, &decoded).unwrap()
        else {
            panic!("expected success")
        };
        assert!(success.result.matches(&decoded.params));
        crossed += 1;
    }
    assert_eq!(crossed, pairs.len());
    assert!(crossed > 0);
}

#[test]
fn results_match_only_their_exact_request() {
    let (read_operation, read_result) = read();
    let operations: Vec<RepositoryOperation> = vec![
        LeaseControlOperation::List {}.into(),
        LeaseControlOperation::Break { lease_id: lease_id(LEASE) }.into(),
        WorkerControlOperation::ListProfiles {}.into(),
        launch(PROFILE, TASK).into(),
        read_operation.into(),
    ];
    let results = [
        RepositoryResult::LeaseControl(listed()),
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested {
            lease_id: lease_id(LEASE),
        }),
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested {
            lease_id: lease_id(OTHER_LEASE),
        }),
        RepositoryResult::WorkerControl(profiles()),
        RepositoryResult::WorkerControl(launched(PROFILE, TASK, LEASE)),
        RepositoryResult::WorkerControl(launched(PROFILE, TASK, OTHER_LEASE)),
        RepositoryResult::WorkerControl(launched(OTHER_PROFILE, TASK, LEASE)),
        RepositoryResult::WorkerControl(launched(PROFILE, OTHER_TASK, LEASE)),
        RepositoryResult::Read(read_result),
    ];
    let mut evaluated = 0;
    let mut accepted = BTreeSet::new();
    for (o, operation) in operations.iter().enumerate() {
        for (r, result) in results.iter().enumerate() {
            evaluated += 1;
            if result.matches(operation) {
                accepted.insert((o, r));
            }
        }
    }
    assert_eq!(evaluated, operations.len() * results.len());
    assert_eq!(accepted, BTreeSet::from([(0, 0), (1, 1), (2, 3), (3, 4), (3, 5), (4, 8)]));
}

#[test]
fn malformed_inner_fields_are_refused_through_the_wrapper() {
    let valid = operations();
    let (list, brk, profiles, launch) = (&valid[0].1, &valid[1].1, &valid[2].1, &valid[3].1);
    let request = "/request";
    let bad_operations = [
        with(brk.clone(), request, "leaseId", json!("not-a-lease")),
        with(brk.clone(), request, "leaseId", json!(LEASE.to_uppercase())),
        with(brk.clone(), request, "owner", json!(OWNER)),
        without(brk.clone(), request, "leaseId"),
        with(list.clone(), request, "worktreePath", json!(WORKTREE)),
        with(list.clone(), "", "grantId", json!("claimed")),
        without(list.clone(), "", "request"),
        with(list.clone(), "", "request", json!("list")),
        with(list.clone(), "", "kind", json!("lease_control")),
        with(list.clone(), request, "kind", json!("listProfiles")),
        with(profiles.clone(), request, "kind", json!("list")),
        with(profiles.clone(), request, "profileId", json!(PROFILE)),
        with(launch.clone(), request, "profileId", json!("Codex!")),
        with(launch.clone(), request, "taskId", json!(" ")),
        with(launch.clone(), request, "input", json!("   ")),
        with(launch.clone(), request, "input", json!("run\u{0}")),
        with(launch.clone(), request, "executable", json!("/bin/sh")),
        with(launch.clone(), request, "env", json!({"PATH": "/tmp"})),
        with(launch.clone(), request, "cwd", json!(WORKTREE)),
        without(launch.clone(), request, "input"),
    ];
    let valid_results = results();
    let (leases, broke, listed_profiles, ack) =
        (&valid_results[0].1, &valid_results[1].1, &valid_results[2].1, &valid_results[3].1);
    let result = "/result";
    let lease_row = leases["result"]["leases"][0].clone();
    let profile_row = listed_profiles["result"]["profiles"][0].clone();
    let row = |field: &str, value: Value| json!([with(lease_row.clone(), "", field, value)]);
    let oversized: Vec<_> = (0..=MAX_REMOTE_LEASES)
        .map(|n| with(lease_row.clone(), "", "leaseId", json!(format!("{n:032x}"))))
        .collect();
    let bad_results = [
        with(leases.clone(), result, "leases", json!([lease_row.clone(), lease_row.clone()])),
        with(leases.clone(), result, "leases", json!(oversized)),
        with(leases.clone(), result, "leases", row("remainingMs", json!(EXCESS_REMAINING_MS))),
        with(leases.clone(), result, "leases", row("leaseId", json!(OTHER_LEASE.to_uppercase()))),
        with(leases.clone(), result, "leases", row("pid", json!(1))),
        with(leases.clone(), result, "leases", row("owner", json!(""))),
        with(broke.clone(), result, "leaseId", json!("zz")),
        with(listed_profiles.clone(), result, "profiles", json!(vec![profile_row.clone(); 2])),
        with(
            listed_profiles.clone(),
            result,
            "profiles",
            json!(
                (0..=MAX_WORKER_PROFILES)
                    .map(|n| with(profile_row.clone(), "", "profileId", json!(format!("p{n}"))))
                    .collect::<Vec<_>>()
            ),
        ),
        with(
            listed_profiles.clone(),
            result,
            "profiles",
            json!([with(profile_row, "", "executable", json!("/bin/sh"))]),
        ),
        without(ack.clone(), result, "leaseId"),
        with(ack.clone(), result, "pid", json!(1)),
        with(ack.clone(), result, "kind", json!("listed")),
        with(broke.clone(), "", "kind", json!("workerControl")),
        with(ack.clone(), "", "request", json!({})),
    ];
    for (_, baseline, _) in &valid {
        serde_json::from_value::<RepositoryOperation>(baseline.clone()).unwrap();
    }
    for (_, baseline) in &valid_results {
        serde_json::from_value::<RepositoryResult>(baseline.clone()).unwrap();
    }
    let (accepted_operations, refused_operations): (Vec<&Value>, Vec<&Value>) =
        bad_operations.iter().partition(|value| decodes::<RepositoryOperation>(value));
    let (accepted_results, refused_results): (Vec<&Value>, Vec<&Value>) =
        bad_results.iter().partition(|value| decodes::<RepositoryResult>(value));
    assert!(!refused_operations.is_empty() && !refused_results.is_empty());
    assert!(accepted_operations.is_empty(), "{accepted_operations:#?}");
    assert!(accepted_results.is_empty(), "{accepted_results:#?}");
}
