use serde_json::json;
use shared_types::remote_leases::{
    LeaseControlOperation, LeaseControlResult, RemoteLeaseId, RemoteLeaseList,
};
use shared_types::remote_protocol::{REMOTE_PROTOCOL_VERSION, RpcMethod};

const ID: &str = "0123456789abcdef0123456789abcdef";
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
fn previous_protocol_version_is_rejected_at_handshake() {
    use shared_types::remote_codec::*;
    const PREVIOUS_VERSION: u16 = 57;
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
