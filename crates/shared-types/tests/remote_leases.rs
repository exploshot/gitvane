use serde_json::json;
use shared_types::remote_leases::{
    LeaseControlOperation, LeaseControlResult, MAX_REMOTE_LEASES, RemoteLeaseId, RemoteLeaseList,
};
use shared_types::remote_protocol::{
    REMOTE_PROTOCOL_VERSION, RpcFailure, RpcFailureCode, RpcMethod, RpcOperation,
};

const ID: &str = "0123456789abcdef0123456789abcdef";
fn lease(status: &str) -> serde_json::Value {
    json!({"leaseId": ID, "worktreePath": "/repo/worktree", "owner": "agent", "taskId": "run-243", "remainingMs": 0, "status": status})
}
#[test]
fn lease_control_has_no_caller_path_authority_and_break_response_matches_exact_id() {
    let list = LeaseControlOperation::List {};
    assert_eq!(list.method(), RpcMethod::RepositoryLeaseControl);
    assert_eq!(serde_json::to_value(&list).unwrap(), json!({"kind":"list"}));
    assert_eq!(
        serde_json::from_value::<LeaseControlOperation>(json!({"kind":"list"})).unwrap(),
        list
    );
    let listed = LeaseControlResult::Listed {
        leases: RemoteLeaseList::try_from(Vec::<shared_types::AgentWorktreeLease>::new()).unwrap(),
    };
    assert!(listed.matches(&list));

    let operation: LeaseControlOperation =
        serde_json::from_value(json!({"kind":"break","leaseId":ID})).unwrap();
    assert_eq!(operation.method(), RpcMethod::RepositoryLeaseControl);
    assert_eq!(serde_json::to_value(&operation).unwrap(), json!({"kind":"break","leaseId":ID}));
    assert!(!listed.matches(&operation));
    let result: LeaseControlResult =
        serde_json::from_value(json!({"kind":"breakRequested","leaseId":ID})).unwrap();
    assert!(result.matches(&operation));
    assert!(!result.matches(&LeaseControlOperation::List {}));
    let wrong: LeaseControlOperation = serde_json::from_value(
        json!({"kind":"break","leaseId":"ffffffffffffffffffffffffffffffff"}),
    )
    .unwrap();
    assert!(!result.matches(&wrong));
    let invalid_operations = [
        json!({"kind":"list","worktreePath":"/other"}),
        json!({"kind":"list","extra":"field"}),
        json!({"kind":"break","leaseId":ID,"owner":"claimed"}),
        json!({"kind":"break","leaseId":"bad"}),
    ];
    assert_eq!(invalid_operations.len(), 4);
    for value in invalid_operations {
        assert!(serde_json::from_value::<LeaseControlOperation>(value).is_err());
    }
    assert!(RemoteLeaseId::try_from(ID.to_uppercase()).is_err());
}
#[test]
fn retained_blockers_survive_wire_roundtrip_with_bounded_validated_lists() {
    let statuses = ["active", "expired", "broken", "ownerClosed", "draining"];
    assert_eq!(statuses.len(), 5);
    for status in statuses {
        let value = json!([lease(status)]);
        let list: RemoteLeaseList = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(list.leases().len(), 1);
        assert_eq!(serde_json::to_value(list).unwrap(), value);
    }
    for value in [
        json!([lease("active"), lease("active")]),
        json!(vec![lease("active"); MAX_REMOTE_LEASES + 1]),
    ] {
        assert!(serde_json::from_value::<RemoteLeaseList>(value).is_err());
    }
    let mut invalid = lease("active");
    invalid["remainingMs"] = json!(3_600_001u64);
    assert!(serde_json::from_value::<RemoteLeaseList>(json!([invalid])).is_err());
}
#[test]
fn occupied_failure_is_typed_and_cannot_be_mislabeled_as_unknown_outcome() {
    assert_eq!(REMOTE_PROTOCOL_VERSION, 27);
    let data = json!({"worktree":"/repo/worktree","owner":"agent","taskId":"run-243"});
    let value = json!({"code":-32003,"message":"Worktree occupied","data":data});
    let failure: RpcFailure = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(failure.code, RpcFailureCode::WorktreeOccupiedByAgent);
    assert_eq!(failure.data.as_ref().unwrap().task_id, "run-243");
    assert_eq!(serde_json::to_value(failure).unwrap(), value);
    for value in [
        json!({"code":-32003,"message":"occupied"}),
        json!({"code":-32002,"message":"unknown","data":data}),
        json!({"code":-32003,"message":"occupied","data":{"worktree":"/repo","owner":"bad\nowner","taskId":"run"}}),
    ] {
        assert!(serde_json::from_value::<RpcFailure>(value).is_err());
    }
    let unknown: RpcFailure =
        serde_json::from_value(json!({"code":-32002,"message":"unknown"})).unwrap();
    assert_eq!(unknown.code, RpcFailureCode::OutcomeUnknown);
    assert!(unknown.data.is_none());
}

fn handshake()
-> (shared_types::remote_protocol::ClientHello, shared_types::remote_protocol::ServerWelcome) {
    use shared_types::remote_protocol::*;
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
            session_id: RemoteSessionId::try_from("session-fixture-one".to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from("daemon-fixture-one".to_owned()).unwrap(),
            daemon_version: ProtocolText::try_from("test".to_owned()).unwrap(),
            request_bytes: MAX_REQUEST_BYTES,
            response_bytes: MAX_RESPONSE_BYTES,
        },
    )
}
#[test]
fn version_two_handshakes_are_refused_in_both_directions() {
    use shared_types::remote_codec::*;
    let (mut hello, mut welcome) = handshake();
    assert!(ProtocolBinding::from_welcome(&hello, &welcome).is_ok());
    hello.protocol_version = 2;
    assert!(decode_hello(&serde_json::to_vec(&hello).unwrap()).is_err());
    assert!(encode_hello(&hello).is_err());
    hello.protocol_version = REMOTE_PROTOCOL_VERSION;
    welcome.protocol_version = 2;
    assert!(decode_welcome(&serde_json::to_vec(&welcome).unwrap(), &hello).is_err());
    assert!(encode_welcome(&welcome, &hello).is_err());
}
#[test]
fn version_three_handshakes_are_refused_in_both_directions() {
    use shared_types::remote_codec::*;
    let (mut hello, mut welcome) = handshake();
    assert!(ProtocolBinding::from_welcome(&hello, &welcome).is_ok());
    hello.protocol_version = 3;
    assert!(decode_hello(&serde_json::to_vec(&hello).unwrap()).is_err());
    assert!(encode_hello(&hello).is_err());
    hello.protocol_version = REMOTE_PROTOCOL_VERSION;
    welcome.protocol_version = 3;
    assert!(decode_welcome(&serde_json::to_vec(&welcome).unwrap(), &hello).is_err());
    assert!(encode_welcome(&welcome, &hello).is_err());
}
#[test]
fn previous_protocol_version_is_rejected_at_handshake() {
    use shared_types::remote_codec::*;
    const PREVIOUS_VERSION: u16 = 24;
    let (mut hello, mut welcome) = handshake();
    assert_eq!(REMOTE_PROTOCOL_VERSION, PREVIOUS_VERSION + 1);
    hello.protocol_version = PREVIOUS_VERSION;
    assert!(decode_hello(&serde_json::to_vec(&hello).unwrap()).is_err());
    assert!(encode_hello(&hello).is_err());
    hello.protocol_version = REMOTE_PROTOCOL_VERSION;
    welcome.protocol_version = PREVIOUS_VERSION;
    assert!(decode_welcome(&serde_json::to_vec(&welcome).unwrap(), &hello).is_err());
    assert!(encode_welcome(&welcome, &hello).is_err());
}
#[test]
fn unique_list_capacity_and_nested_lease_fields_are_validated() {
    let mut leases: Vec<_> = (0..MAX_REMOTE_LEASES)
        .map(|index| {
            let mut value = lease("draining");
            value["leaseId"] = json!(format!("{index:032x}"));
            value
        })
        .collect();
    let accepted: RemoteLeaseList = serde_json::from_value(json!(leases)).unwrap();
    assert_eq!(accepted.leases().len(), MAX_REMOTE_LEASES);
    let mut extra = lease("broken");
    extra["leaseId"] = json!(format!("{:032x}", MAX_REMOTE_LEASES));
    leases.push(extra);
    assert!(serde_json::from_value::<RemoteLeaseList>(json!(leases)).is_err());
    let bad_fields = [
        ("leaseReleased", json!(true)),
        ("owner", json!(" ")),
        ("taskId", json!(" ")),
        ("owner", json!("x".repeat(257))),
        ("taskId", json!("x".repeat(257))),
        ("status", json!("released")),
    ];
    assert_eq!(bad_fields.len(), 6);
    for (key, value) in bad_fields {
        let mut entry = lease("active");
        entry[key] = value;
        assert!(serde_json::from_value::<RemoteLeaseList>(json!([entry])).is_err());
    }
}
#[test]
fn outbound_codec_rejects_invalid_failure_pairings_and_occupied_text() {
    use shared_types::remote_codec::ProtocolBinding;
    use shared_types::remote_leases::RemoteOccupiedRefusal;
    use shared_types::remote_protocol::*;
    let (hello, welcome) = handshake();
    let binding = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    let request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("grant-fixture-one".to_owned()).unwrap(),
        method: RpcMethod::RepositoryMutation,
        params: (),
    };
    let valid = RemoteOccupiedRefusal {
        worktree: "/repo".into(),
        owner: "agent".into(),
        task_id: "run".into(),
    };
    let failures = [
        (RpcFailureCode::OutcomeUnknown, Some(valid.clone())),
        (RpcFailureCode::WorktreeOccupiedByAgent, None),
        (
            RpcFailureCode::WorktreeOccupiedByAgent,
            Some(RemoteOccupiedRefusal { owner: "x".repeat(257), ..valid.clone() }),
        ),
        (
            RpcFailureCode::WorktreeOccupiedByAgent,
            Some(RemoteOccupiedRefusal { task_id: " ".into(), ..valid }),
        ),
    ];
    assert_eq!(failures.len(), 4);
    for (code, data) in failures {
        let response: RpcResponse<()> = RpcResponse::Failure(RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: request.session_id.clone(),
            incarnation: request.incarnation.clone(),
            id: request.id,
            grant_id: request.grant_id.clone(),
            error: RpcFailure {
                code,
                message: ProtocolText::try_from("test".to_owned()).unwrap(),
                data,
                git_exit: None,
                typed: None,
            },
        });
        assert!(binding.encode_response(&response, &request).is_err());
    }
}

#[test]
fn repository_listing_round_trips_and_is_answered_only_by_a_listing() {
    let operation = LeaseControlOperation::ListRepository {};
    assert_eq!(operation.method(), RpcMethod::RepositoryLeaseControl);
    assert_eq!(serde_json::to_value(&operation).unwrap(), json!({"kind":"listRepository"}));
    assert_eq!(
        serde_json::from_value::<LeaseControlOperation>(json!({"kind":"listRepository"})).unwrap(),
        operation
    );
    assert!(
        serde_json::from_value::<LeaseControlOperation>(
            json!({"kind":"listRepository","worktreePath":"/other"})
        )
        .is_err()
    );
    let listed = LeaseControlResult::Listed {
        leases: RemoteLeaseList::try_from(Vec::<shared_types::AgentWorktreeLease>::new()).unwrap(),
    };
    assert!(listed.matches(&operation));
    let broken: LeaseControlResult =
        serde_json::from_value(json!({"kind":"breakRequested","leaseId":ID})).unwrap();
    assert!(!broken.matches(&operation));
}
