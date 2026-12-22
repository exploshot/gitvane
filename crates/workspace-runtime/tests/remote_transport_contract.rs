use serde_json::{Value, json};
use shared_types::flow::{FlowExecutionState, FlowPackage};
use shared_types::remote_protocol::{RpcMethod, RpcOperation};
use shared_types::{FetchRequest, PushRequest};
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::TransportOperation;

fn request(operation: &str, request: Value) -> Value {
    json!({"kind":"transport","request":{"operation":operation,"parameters":{"request":request}}})
}

#[test]
fn flow_operations_round_trip_as_repository_scoped_read_and_mutation() {
    let package = FlowPackage {
        repository_path: "/client/repository".to_owned(),
        title: "Implement issue".to_owned(),
        brief: "Change code".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    let operations = [
        RepositoryOperation::Flow(FlowOperation::Start {
            flow_id: workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
            version: 1,
            package: package.clone(),
            definition: None,
        }),
        RepositoryOperation::Flow(FlowOperation::Get { id: "execution-id".to_owned() }),
    ];
    assert_eq!(operations.len(), 2);
    assert_eq!(operations[0].method(), RpcMethod::RepositoryMutation);
    assert_eq!(operations[1].method(), RpcMethod::RepositoryRead);
    assert!(operations[0].interrupted_outcome_unknown());
    assert!(!operations[1].interrupted_outcome_unknown());
    let mut checked = 0;
    for operation in operations {
        let encoded = serde_json::to_value(&operation).unwrap();
        assert_eq!(encoded["kind"], "flow");
        assert!(serde_json::from_value::<RepositoryOperation>(encoded).is_ok());
        checked += 1;
    }
    assert_eq!(checked, 2);
    let definition = workspace_runtime::flows::built_in_definition();
    let with_definition = RepositoryOperation::Flow(FlowOperation::Start {
        flow_id: definition.id.clone(),
        version: 1,
        package,
        definition: Some(Box::new(definition.clone())),
    });
    let encoded = serde_json::to_value(&with_definition).unwrap();
    assert_eq!(
        encoded["request"]["request"]["definition"],
        serde_json::to_value(definition).unwrap()
    );
    let decoded: RepositoryOperation = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
}

#[test]
fn flow_start_result_requires_requested_package_fields() {
    let definition = workspace_runtime::flows::built_in_definition();
    let package = FlowPackage {
        repository_path: "/client/repository".to_owned(),
        title: "Implement issue".to_owned(),
        brief: "Change code".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Check the change".to_owned()]),
        multiplan_approval: None,
    };
    let execution = workspace_runtime::flow_execution::start(
        "execution-id".to_owned(),
        definition.version,
        definition.clone(),
        FlowPackage { repository_path: "/remote/repository".to_owned(), ..package.clone() },
        1,
    )
    .unwrap();
    let result = FlowResult::Execution(execution);
    let start = |package| FlowOperation::Start {
        flow_id: definition.id.clone(),
        version: definition.version,
        package,
        definition: Some(Box::new(definition.clone())),
    };
    let operation = start(package.clone());
    assert!(result.matches(&operation, "/remote/repository"));
    assert!(RepositoryResult::Flow(result.clone()).matches(&RepositoryOperation::Flow(operation)));
    assert!(!result.matches(&start(package.clone()), "/foreign/repository"));
    let mismatched = |package| {
        let operation = start(package);
        assert!(!result.matches(&operation, "/remote/repository"));
        assert!(
            !RepositoryResult::Flow(result.clone()).matches(&RepositoryOperation::Flow(operation))
        );
    };
    mismatched(FlowPackage { title: "Different issue".to_owned(), ..package.clone() });
    mismatched(FlowPackage { brief: "Different change".to_owned(), ..package.clone() });
    mismatched(FlowPackage { target_branch: "other".to_owned(), ..package.clone() });
    mismatched(FlowPackage { plan: Some(vec!["Different plan".to_owned()]), ..package });
}

#[test]
fn flow_decision_results_require_a_new_revision_and_valid_outcome() {
    let definition = workspace_runtime::flows::built_in_definition();
    let package = FlowPackage {
        repository_path: "/remote/repository".to_owned(),
        title: "Implement issue".to_owned(),
        brief: "Change code".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    let mut execution = workspace_runtime::flow_execution::start(
        "execution-id".to_owned(),
        definition.version,
        definition,
        package,
        1,
    )
    .unwrap();
    let expected_revision = execution.revision;
    let approve = FlowOperation::Approve { id: execution.id.clone(), expected_revision };
    let reject = FlowOperation::Reject { id: execution.id.clone(), expected_revision };
    let resume = FlowOperation::Resume { id: execution.id.clone(), expected_revision };
    let stop = FlowOperation::Stop { id: execution.id.clone(), expected_revision };
    let result = FlowResult::Execution(execution.clone());
    assert!(!result.matches(&approve, "/remote/repository"));
    assert!(!result.matches(&reject, "/remote/repository"));
    assert!(!result.matches(&resume, "/remote/repository"));
    assert!(!result.matches(&stop, "/remote/repository"));
    execution.revision += 1;
    let running = FlowResult::Execution(execution.clone());
    assert!(running.matches(&approve, "/remote/repository"));
    assert!(running.matches(&reject, "/remote/repository"));
    assert!(running.matches(&resume, "/remote/repository"));
    assert!(!running.matches(&stop, "/remote/repository"));
    assert!(!RepositoryResult::Flow(running).matches(&RepositoryOperation::Flow(stop.clone())));
    execution.state = FlowExecutionState::Stopped;
    let stopped = FlowResult::Execution(execution.clone());
    assert!(stopped.matches(&stop, "/remote/repository"));
    assert!(!stopped.matches(&approve, "/remote/repository"));
    assert!(!stopped.matches(&reject, "/remote/repository"));
    assert!(!stopped.matches(&resume, "/remote/repository"));
    execution.state = FlowExecutionState::Rejected;
    let rejected = FlowResult::Execution(execution.clone());
    assert!(rejected.matches(&reject, "/remote/repository"));
    assert!(!rejected.matches(&approve, "/remote/repository"));
    assert!(!rejected.matches(&resume, "/remote/repository"));
    assert!(!rejected.matches(&stop, "/remote/repository"));
    execution.state = FlowExecutionState::Unavailable;
    execution.revision = expected_revision;
    let unavailable = FlowResult::Execution(execution);
    assert!(unavailable.matches(&stop, "/remote/repository"));
    assert!(unavailable.matches(&resume, "/remote/repository"));
    assert!(!unavailable.matches(&reject, "/remote/repository"));
}

#[test]
fn flow_for_run_result_requires_the_requested_run_link() {
    let definition = workspace_runtime::flows::built_in_definition();
    let package = FlowPackage {
        repository_path: "/remote/repository".to_owned(),
        title: "Implement issue".to_owned(),
        brief: "Change code".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    let mut execution = workspace_runtime::flow_execution::start(
        "execution-id".to_owned(),
        1,
        definition,
        package,
        1,
    )
    .unwrap();
    assert!(!execution.nodes.is_empty());
    execution.nodes[0].runs.push(shared_types::flow::FlowNodeRun::new(
        "linked-run".to_owned(),
        shared_types::flow::FlowNodeRunRole::Author,
    ));
    let repository_path = execution.package.repository_path.clone();
    let result = FlowResult::ForRun(Some(execution));
    let operation = FlowOperation::ForRun { run_id: "linked-run".to_owned() };
    assert!(result.matches(&operation, &repository_path));
    assert!(RepositoryResult::Flow(result.clone()).matches(&RepositoryOperation::Flow(operation)));
    assert!(
        !result.matches(&FlowOperation::ForRun { run_id: "linked-run".to_owned() }, "/foreign")
    );
    assert!(
        !result.matches(
            &FlowOperation::ForRun { run_id: "different-run".to_owned() },
            &repository_path
        )
    );
    assert!(!RepositoryResult::Flow(result).matches(&RepositoryOperation::Flow(
        FlowOperation::ForRun { run_id: "different-run".to_owned() }
    )));
}
fn fetch() -> Value {
    json!({"remoteName":"origin","refspecs":["+refs/heads/*:refs/remotes/origin/*"],"prune":true,"downloadTags":false})
}
fn cases() -> Vec<(Value, Value)> {
    vec![
        (
            request("fetch", fetch()),
            json!({"operation":"fetch","data":{"remoteName":"origin","updates":[{"refName":"refs/remotes/origin/main","oldOid":"1111111111111111111111111111111111111111","newOid":"2222222222222222222222222222222222222222"}]}}),
        ),
        (
            request("pull", json!({"policy":"fastForwardOnly"})),
            json!({"operation":"pull","data":{"branchName":"main","remoteName":"origin","upstreamRef":"refs/remotes/origin/main","previousOid":null,"targetOid":null,"headOid":null,"status":"upToDate","refusalReason":null,"rebase":null}}),
        ),
        (
            request("push", json!({"remoteName":"origin","branchName":"main","force":false})),
            json!({"operation":"push","data":{"remoteName":"origin","branchName":"main","localOid":"2222222222222222222222222222222222222222","advertisedRemoteOid":"1111111111111111111111111111111111111111","remoteOid":"2222222222222222222222222222222222222222","warnings":[]}}),
        ),
    ]
}

#[test]
fn dedicated_method_roundtrips_three_operations_and_exact_result_variants() {
    assert_eq!(
        serde_json::to_value(RpcMethod::RepositoryTransport).unwrap(),
        json!("repository.transport")
    );
    let cases = cases();
    assert_eq!(cases.len(), 3);
    let push = &cases[2].1["data"];
    assert_eq!(push["advertisedRemoteOid"], json!("1111111111111111111111111111111111111111"));
    assert_eq!(push["remoteOid"], json!("2222222222222222222222222222222222222222"));
    let operations: Vec<RepositoryOperation> =
        cases.iter().map(|(value, _)| serde_json::from_value(value.clone()).unwrap()).collect();
    let mut checked_operations = 0;
    let mut checked_pairings = 0;
    for (index, (value, result)) in cases.iter().enumerate() {
        let operation = &operations[index];
        assert_eq!(operation.method(), RpcMethod::RepositoryTransport);
        assert_eq!(serde_json::to_value(operation).unwrap(), *value);
        let wrapped = json!({"kind":"transport","result":result});
        let decoded: RepositoryResult = serde_json::from_value(wrapped.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), wrapped);
        for (candidate_index, candidate) in operations.iter().enumerate() {
            assert_eq!(decoded.matches(candidate), index == candidate_index);
            checked_pairings += 1;
        }
        checked_operations += 1;
    }
    assert!(checked_operations > 0);
    assert_eq!(checked_operations, 3);
    assert!(checked_pairings > 0);
    assert_eq!(checked_pairings, 9);
}

#[test]
fn requests_reject_extra_authority_fields_at_every_envelope_level() {
    let cases = cases();
    assert_eq!(cases.len(), 3);
    let mut checked = 0;
    for (value, _) in cases {
        for location in ["", "/request", "/request/parameters", "/request/parameters/request"] {
            let mut invalid = value.clone();
            invalid
                .pointer_mut(location)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("credential".into(), json!("must-not-be-accepted"));
            assert!(serde_json::from_value::<RepositoryOperation>(invalid).is_err());
            checked += 1;
        }
    }
    assert!(checked > 0);
    assert_eq!(checked, 12);
}

#[test]
fn fetch_text_and_collection_bounds_reject_both_inbound_and_outbound_excess() {
    let mut valid = fetch();
    valid["remoteName"] = json!("r".repeat(255));
    valid["refspecs"] = json!(vec!["r".repeat(1024); 256]);
    let accepted: RepositoryOperation =
        serde_json::from_value(request("fetch", valid.clone())).unwrap();
    assert_eq!(serde_json::to_value(accepted).unwrap(), request("fetch", valid));
    let invalid = [
        ("remoteName", json!("r".repeat(256))),
        ("remoteName", json!("\norigin")),
        ("remoteName", json!(" ")),
        ("refspecs", json!([])),
        ("refspecs", json!(vec!["refs/heads/main"; 257])),
        ("refspecs", json!(["r".repeat(1025)])),
        ("refspecs", json!(["refs/heads/main\u{0}"])),
    ];
    assert_eq!(invalid.len(), 7);
    let mut checked = 0;
    for (field, value) in invalid {
        let mut data = fetch();
        data[field] = value;
        assert!(
            serde_json::from_value::<RepositoryOperation>(request("fetch", data.clone())).is_err()
        );
        let dto: FetchRequest = serde_json::from_value(data).unwrap();
        assert!(
            serde_json::to_value(RepositoryOperation::from(TransportOperation::Fetch {
                request: dto
            }))
            .is_err()
        );
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 7);
}

#[test]
fn push_name_bounds_and_pull_policy_are_enforced_without_caller_paths() {
    let mut checked = 0;
    for (field, value) in [
        ("remoteName", "r".repeat(256)),
        ("branchName", "b".repeat(256)),
        ("branchName", "\nmain".into()),
    ] {
        let mut data = json!({"remoteName":"origin","branchName":"main","force":false});
        data[field] = json!(value);
        assert!(
            serde_json::from_value::<RepositoryOperation>(request("push", data.clone())).is_err()
        );
        let dto: PushRequest = serde_json::from_value(data).unwrap();
        assert!(serde_json::to_value(TransportOperation::Push { request: dto }).is_err());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 3);
    assert!(
        serde_json::from_value::<RepositoryOperation>(request("pull", json!({"policy":"shell"})))
            .is_err()
    );
    let mut result = json!({"kind":"transport","result":{"operation":"fetch","data":{"remoteName":"origin","updates":[]}}});
    result["result"]["authority"] = json!("/caller/path");
    assert!(serde_json::from_value::<RepositoryResult>(result).is_err());
}

#[test]
fn transport_crosses_current_framing_with_bound_grant_and_response() {
    use shared_types::remote_codec::ProtocolBinding;
    use shared_types::remote_protocol::{
        ClientHello, HandshakeNonce, JsonRpcVersion, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
        ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
        RequestId, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
    };
    let nonce = HandshakeNonce::try_from("transport-client-nonce".to_owned()).unwrap();
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: nonce.clone(),
        client_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
    };
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: nonce,
        session_id: RemoteSessionId::try_from("transport-session".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("transport-incarnation".to_owned()).unwrap(),
        daemon_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        request_bytes: MAX_REQUEST_BYTES,
        response_bytes: MAX_RESPONSE_BYTES,
    };
    let codec = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    let cases = cases();
    assert_eq!(cases.len(), 3);
    let mut checked = 0;
    for (index, (operation, result)) in cases.into_iter().enumerate() {
        let request = RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            id: RequestId::new(index as u64 + 1).unwrap(),
            grant_id: RemoteGrantId::try_from("transport-grant-one".to_owned()).unwrap(),
            method: RpcMethod::RepositoryTransport,
            params: serde_json::from_value::<RepositoryOperation>(operation).unwrap(),
        };
        let encoded = codec.encode_request(&request).unwrap();
        let decoded = codec.decode_request::<RepositoryOperation>(&encoded).unwrap();
        assert_eq!(decoded.method, decoded.params.method());
        assert_eq!(decoded.grant_id, request.grant_id);
        let response = RpcResponse::Success(RpcSuccess {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            id: request.id,
            grant_id: request.grant_id.clone(),
            result: serde_json::from_value::<RepositoryResult>(
                json!({"kind":"transport","result":result}),
            )
            .unwrap(),
        });
        let encoded = codec.encode_response(&response, &request).unwrap();
        let RpcResponse::Success(decoded) =
            codec.decode_response::<RepositoryResult, _>(&encoded, &request).unwrap()
        else {
            panic!("expected transport success fixture")
        };
        assert!(decoded.result.matches(&request.params));
        let mut foreign = serde_json::from_slice::<Value>(&encoded).unwrap();
        foreign["grantId"] = json!("foreign-transport-grant");
        assert!(
            codec
                .decode_response::<RepositoryResult, _>(
                    &serde_json::to_vec(&foreign).unwrap(),
                    &request
                )
                .is_err()
        );
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 3);
}

fn local_check_definition() -> shared_types::LocalCheckDefinition {
    shared_types::LocalCheckDefinition {
        name: "verify".to_owned(),
        program: "sh".to_owned(),
        args: vec!["-c".to_owned(), "exit 0".to_owned()],
        timeout_secs: shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS,
    }
}

#[test]
fn local_check_operations_round_trip_with_repository_permissions() {
    use workspace_runtime::local_check_remote::{LocalCheckOperation, LocalCheckResult};

    let operations = [
        (LocalCheckOperation::Set { definition: local_check_definition() }, LocalCheckResult::Set),
        (LocalCheckOperation::List, LocalCheckResult::List(vec![local_check_definition()])),
        (LocalCheckOperation::Remove { name: "verify".to_owned() }, LocalCheckResult::Remove(true)),
    ];
    let mut decoded_count = 0;
    for (operation, result) in operations {
        let read = matches!(operation, LocalCheckOperation::List);
        let operation = RepositoryOperation::LocalCheck(operation);
        assert_eq!(
            operation.method(),
            if read { RpcMethod::RepositoryRead } else { RpcMethod::RepositoryMutation }
        );
        assert_eq!(operation.interrupted_outcome_unknown(), !read);
        let encoded = serde_json::to_value(&operation).unwrap();
        assert_eq!(encoded["kind"], "localCheck");
        let decoded: RepositoryOperation = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), encoded);
        let result: RepositoryResult = serde_json::from_value(
            serde_json::to_value(RepositoryResult::LocalCheck(result)).unwrap(),
        )
        .unwrap();
        assert!(result.matches(&decoded));
        decoded_count += 1;
    }
    assert!(decoded_count >= 3);
}

#[test]
fn local_check_results_reject_mismatches_and_untrusted_definition_lists() {
    use workspace_runtime::local_check_remote::{LocalCheckOperation, LocalCheckResult};

    let operation = LocalCheckOperation::List;
    let valid = vec![local_check_definition()];
    assert!(!valid.is_empty());
    assert!(LocalCheckResult::List(valid.clone()).matches(&operation));
    assert!(!LocalCheckResult::Set.matches(&operation));
    assert!(!LocalCheckResult::Remove(true).matches(&operation));
    assert!(
        !LocalCheckResult::List(valid.clone())
            .matches(&LocalCheckOperation::Set { definition: local_check_definition() })
    );
    let mut invalid = local_check_definition();
    invalid.program = "/bin/sh".to_owned();
    assert!(!LocalCheckResult::List(vec![invalid]).matches(&operation));
    let duplicate = vec![local_check_definition(), local_check_definition()];
    assert!(duplicate.len() >= 2);
    assert!(!LocalCheckResult::List(duplicate).matches(&operation));
    let oversized: Vec<_> = (0..=shared_types::MAX_LOCAL_CHECK_DEFINITIONS)
        .map(|index| shared_types::LocalCheckDefinition {
            name: format!("check-{index}"),
            ..local_check_definition()
        })
        .collect();
    assert!(oversized.len() > shared_types::MAX_LOCAL_CHECK_DEFINITIONS);
    assert!(!LocalCheckResult::List(oversized).matches(&operation));
}

#[test]
fn local_check_remote_operation_rejects_caller_repository_path() {
    let payload = json!({
        "kind": "localCheck",
        "request": {
            "kind": "set",
            "request": {
                "definition": local_check_definition(),
                "repository_path": "/ungranted/repository"
            }
        }
    });
    assert!(serde_json::from_value::<RepositoryOperation>(payload).is_err());
}

#[test]
fn pull_request_snapshot_operations_round_trip_with_repository_permissions() {
    use shared_types::outbox::{OutboxEntry, OutboxOperation, OutboxState, ReplayReport};
    use workspace_runtime::pull_request_snapshot_remote::{
        PullRequestSnapshotOperation, PullRequestSnapshotResult, SnapshotSyncFailure,
        SnapshotSyncReport,
    };

    let entry = || OutboxEntry {
        pull_request_id: "pr".to_owned(),
        idempotency_key: "key".to_owned(),
        expected_head: "head".to_owned(),
        operation: OutboxOperation::ReviewDraft { review_draft_id: "draft".to_owned() },
        state: OutboxState::Queued,
        enqueued_at: 1,
    };

    let operations = [
        (
            PullRequestSnapshotOperation::Sync { number: Some(7) },
            PullRequestSnapshotResult::Synced(SnapshotSyncReport {
                synced: Vec::new(),
                failed: vec![SnapshotSyncFailure { number: 7, reason: "closed".to_owned() }],
                budget_failed: Vec::new(),
                mirror_failed: Vec::new(),
                fallback: Vec::new(),
            }),
            false,
        ),
        (
            PullRequestSnapshotOperation::Pin { number: 7 },
            PullRequestSnapshotResult::Synced(SnapshotSyncReport::default()),
            false,
        ),
        (
            PullRequestSnapshotOperation::Unpin { number: 7 },
            PullRequestSnapshotResult::Unpinned(true),
            false,
        ),
        (
            PullRequestSnapshotOperation::Read { number: 7 },
            PullRequestSnapshotResult::Snapshot(None),
            true,
        ),
        (
            PullRequestSnapshotOperation::OutboxRetry {
                pull_request_id: "pr".to_owned(),
                idempotency_key: "key".to_owned(),
            },
            PullRequestSnapshotResult::OutboxTransitioned(entry()),
            false,
        ),
        (
            PullRequestSnapshotOperation::OutboxDiscard {
                pull_request_id: "pr".to_owned(),
                idempotency_key: "key".to_owned(),
            },
            PullRequestSnapshotResult::OutboxTransitioned(entry()),
            false,
        ),
        (PullRequestSnapshotOperation::List, PullRequestSnapshotResult::List(Vec::new()), true),
        (
            PullRequestSnapshotOperation::OutboxList,
            PullRequestSnapshotResult::OutboxList(Vec::new()),
            true,
        ),
        (
            PullRequestSnapshotOperation::OutboxFlush,
            PullRequestSnapshotResult::OutboxFlushed(ReplayReport::default()),
            false,
        ),
        (
            PullRequestSnapshotOperation::ThreadOpen {
                number: 7,
                path: "src/lib.rs".to_owned(),
                line: 1,
                body: "note".to_owned(),
            },
            PullRequestSnapshotResult::ThreadOpened("local".to_owned()),
            false,
        ),
        (
            PullRequestSnapshotOperation::ThreadPostBack {
                number: 7,
                local_id: "local".to_owned(),
            },
            PullRequestSnapshotResult::ThreadPostedBack(ReplayReport::default()),
            false,
        ),
    ];
    for (operation, result, read) in operations {
        let operation = RepositoryOperation::PullRequestSnapshot(operation);
        assert_eq!(
            operation.method(),
            if read { RpcMethod::RepositoryRead } else { RpcMethod::RepositoryMutation }
        );
        assert_eq!(operation.interrupted_outcome_unknown(), !read);
        let encoded = serde_json::to_value(&operation).unwrap();
        assert_eq!(encoded["kind"], "pullRequestSnapshot");
        let decoded: RepositoryOperation = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), encoded);
        let result: RepositoryResult = serde_json::from_value(
            serde_json::to_value(RepositoryResult::PullRequestSnapshot(result)).unwrap(),
        )
        .unwrap();
        assert!(result.matches(&decoded));
    }
}

#[test]
fn pull_request_snapshot_results_reject_mismatched_operations() {
    use workspace_runtime::pull_request_snapshot_remote::{
        PullRequestSnapshotOperation, PullRequestSnapshotResult,
    };

    assert!(
        !PullRequestSnapshotResult::List(Vec::new())
            .matches(&PullRequestSnapshotOperation::OutboxList)
    );
    assert!(
        !PullRequestSnapshotResult::OutboxList(Vec::new())
            .matches(&PullRequestSnapshotOperation::OutboxFlush)
    );
}

#[test]
fn team_document_sync_round_trips_as_a_repository_transport() {
    use workspace_runtime::team_document_sync::{TeamDocumentSyncOutcome, TeamDocumentSyncRequest};
    use workspace_runtime::transport::TransportResult;
    let operation = RepositoryOperation::Transport(TransportOperation::TeamDocumentSync {
        request: TeamDocumentSyncRequest {
            remote_name: "origin".to_owned(),
            document: "multiplan".to_owned(),
            take_ownership: false,
        },
    });
    assert_eq!(operation.method(), RpcMethod::RepositoryTransport);
    let encoded = serde_json::to_value(&operation).unwrap();
    assert_eq!(encoded["request"]["operation"], "teamDocumentSync");
    assert_eq!(encoded["request"]["parameters"]["request"]["document"], "multiplan");
    let decoded: RepositoryOperation = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
    let invalid = request("teamDocumentSync", json!({"remoteName": "origin", "document": "../x"}));
    assert!(serde_json::from_value::<RepositoryOperation>(invalid).is_err());
    let result = TransportResult::TeamDocumentSync(TeamDocumentSyncOutcome {
        document: "multiplan".to_owned(),
        peer: 7,
        merged_updates: 2,
        records: 3,
        skipped: Vec::new(),
    });
    let encoded = serde_json::to_value(&result).unwrap();
    let decoded: TransportResult = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
}
