use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteProtocolRefusal};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, MAX_CHUNKED_REQUEST_BYTES,
    MAX_CHUNKED_REQUEST_FRAMING_BYTES, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, MIN_FRAME_BYTES,
    ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcMethod, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use workspace_runtime::remote_codec::{
    ProtocolBinding, RequestReplayGuard, decode_hello, decode_welcome, encode_hello, encode_welcome,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", content = "parameters", deny_unknown_fields)]
enum FixtureOperation {
    Status {},
    File { path: String },
    Pair { first: String, second: String },
}

fn handshake() -> (ClientHello, ServerWelcome) {
    let nonce = HandshakeNonce::try_from("client-nonce-fixture-1".to_owned()).unwrap();
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: nonce.clone(),
        client_version: ProtocolText::try_from("fixture-client".to_owned()).unwrap(),
    };
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: nonce,
        session_id: RemoteSessionId::try_from("session-fixture-one".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("daemon-fixture-one".to_owned()).unwrap(),
        daemon_version: ProtocolText::try_from("fixture-daemon".to_owned()).unwrap(),
        request_bytes: MAX_REQUEST_BYTES,
        response_bytes: MAX_RESPONSE_BYTES,
    };
    (hello, welcome)
}

fn binding() -> ProtocolBinding {
    let (hello, welcome) = handshake();
    ProtocolBinding::from_welcome(&hello, &welcome).unwrap()
}

fn request(id: u64) -> RpcRequest<FixtureOperation> {
    let (_, welcome) = handshake();
    RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id,
        incarnation: welcome.incarnation,
        id: RequestId::new(id).unwrap(),
        grant_id: RemoteGrantId::try_from("grant-fixture-one".to_owned()).unwrap(),
        method: RpcMethod::RepositoryRead,
        params: FixtureOperation::Status {},
    }
}

fn success(request: &RpcRequest<FixtureOperation>) -> RpcResponse<Vec<String>> {
    RpcResponse::Success(RpcSuccess {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: request.session_id.clone(),
        incarnation: request.incarnation.clone(),
        id: request.id,
        grant_id: request.grant_id.clone(),
        result: vec!["first-commit".to_owned(), "second-commit".to_owned()],
    })
}

fn refuses<T>(result: Result<T, Error>, expected: RemoteProtocolRefusal) {
    match result {
        Err(Error::RemoteProtocol { reason }) => assert_eq!(reason, expected),
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("expected protocol refusal"),
    }
}

#[test]
fn handshake_round_trips_and_rejects_nonce_version_and_limit_changes() {
    let (hello, mut welcome) = handshake();
    assert_eq!(decode_hello(&encode_hello(&hello).unwrap()).unwrap(), hello);
    assert_eq!(
        decode_welcome(&encode_welcome(&welcome, &hello).unwrap(), &hello).unwrap(),
        welcome
    );
    welcome.client_nonce = HandshakeNonce::try_from("different-nonce-id".to_owned()).unwrap();
    refuses(ProtocolBinding::from_welcome(&hello, &welcome), RemoteProtocolRefusal::NonceMismatch);
    welcome.client_nonce = hello.client_nonce.clone();
    welcome.protocol_version += 1;
    refuses(
        ProtocolBinding::from_welcome(&hello, &welcome),
        RemoteProtocolRefusal::UnsupportedVersion,
    );
    welcome.protocol_version = REMOTE_PROTOCOL_VERSION;
    welcome.request_bytes = MAX_REQUEST_BYTES + 1;
    refuses(ProtocolBinding::from_welcome(&hello, &welcome), RemoteProtocolRefusal::InvalidLimits);
    welcome.request_bytes = MIN_FRAME_BYTES;
    welcome.response_bytes = 0;
    refuses(ProtocolBinding::from_welcome(&hello, &welcome), RemoteProtocolRefusal::InvalidLimits);
}

#[test]
fn typed_requests_and_populated_results_round_trip_without_javascript_integer_loss() {
    let codec = binding();
    let request = request(u64::MAX);
    let encoded = codec.encode_request(&request).unwrap();
    assert!(String::from_utf8(encoded.clone()).unwrap().contains("\"18446744073709551615\""));
    let decoded: RpcRequest<FixtureOperation> = codec.decode_request(&encoded).unwrap();
    assert_eq!(decoded, request);
    let response = success(&request);
    let bytes = codec.encode_response(&response, &request).unwrap();
    let decoded: RpcResponse<Vec<String>> = codec.decode_response(&bytes, &request).unwrap();
    let RpcResponse::Success(value) = &decoded else { panic!("expected populated result") };
    assert!(value.result.len() > 1);
    assert_eq!(decoded, response);
}

#[test]
fn envelope_and_typed_parameter_unknown_fields_duplicates_and_wrong_methods_are_refused() {
    let codec = binding();
    let request = request(1);
    let raw = String::from_utf8(codec.encode_request(&request).unwrap()).unwrap();
    let mut unknown = serde_json::to_value(&request).unwrap();
    unknown["unexpected"] = true.into();
    let mut wrong_method = serde_json::to_value(&request).unwrap();
    wrong_method["method"] = "repository.executeShell".into();
    let mut unknown_parameters = serde_json::to_value(&request).unwrap();
    unknown_parameters["params"]["parameters"]["unexpected"] = true.into();
    let cases = [
        serde_json::to_vec(&unknown).unwrap(),
        serde_json::to_vec(&wrong_method).unwrap(),
        serde_json::to_vec(&unknown_parameters).unwrap(),
        raw.replacen("{", "{\"id\":\"2\",", 1).into_bytes(),
        format!("{raw} {{}}").into_bytes(),
    ];
    let mut rejected = 0;
    for bytes in cases {
        refuses(
            codec.decode_request::<FixtureOperation>(&bytes),
            RemoteProtocolRefusal::InvalidEnvelope,
        );
        rejected += 1;
    }
    assert!(rejected > 3);
}

#[test]
fn session_incarnation_and_server_resolved_grant_must_match_before_replay_state_changes() {
    let codec = binding();
    let mut guard = RequestReplayGuard::new(codec.clone());
    let original = request(1);
    let mut changed = original.clone();
    changed.session_id = RemoteSessionId::try_from("different-session-id".to_owned()).unwrap();
    refuses(guard.accept(&changed, &original.grant_id), RemoteProtocolRefusal::SessionMismatch);
    changed = original.clone();
    changed.incarnation = RemoteIncarnationId::try_from("different-daemon-id".to_owned()).unwrap();
    refuses(guard.accept(&changed, &original.grant_id), RemoteProtocolRefusal::IncarnationMismatch);
    changed = original.clone();
    changed.grant_id = RemoteGrantId::try_from("different-grant-id".to_owned()).unwrap();
    refuses(guard.accept(&changed, &original.grant_id), RemoteProtocolRefusal::GrantMismatch);
    guard.accept(&original, &original.grant_id).unwrap();
    changed = original.clone();
    changed.params = FixtureOperation::File { path: "another-file".to_owned() };
    refuses(guard.accept(&changed, &original.grant_id), RemoteProtocolRefusal::ReplayedRequest);
    let newer = request(3);
    guard.accept(&newer, &newer.grant_id).unwrap();
    let older = request(2);
    refuses(guard.accept(&older, &older.grant_id), RemoteProtocolRefusal::ReplayedRequest);
}

#[test]
fn response_binding_allows_out_of_order_completion_but_not_another_request_or_grant() {
    let codec = binding();
    let first = request(1);
    let second = request(2);
    for request in [&second, &first] {
        let bytes = codec.encode_response(&success(request), request).unwrap();
        codec.decode_response::<Vec<String>, _>(&bytes, request).unwrap();
    }
    let bytes = codec.encode_response(&success(&second), &second).unwrap();
    refuses(
        codec.decode_response::<Vec<String>, _>(&bytes, &first),
        RemoteProtocolRefusal::ResponseMismatch,
    );
    let mut other_grant = first.clone();
    other_grant.grant_id = RemoteGrantId::try_from("other-grant-fixture".to_owned()).unwrap();
    let bytes = codec.encode_response(&success(&other_grant), &other_grant).unwrap();
    refuses(
        codec.decode_response::<Vec<String>, _>(&bytes, &first),
        RemoteProtocolRefusal::ResponseMismatch,
    );
}

#[test]
fn frames_are_bounded_before_decode_and_during_encode() {
    let (hello, mut welcome) = handshake();
    welcome.request_bytes = MIN_FRAME_BYTES;
    welcome.response_bytes = MIN_FRAME_BYTES;
    let codec = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    refuses(
        codec.decode_request::<FixtureOperation>(&vec![b' '; MIN_FRAME_BYTES + 1]),
        RemoteProtocolRefusal::FrameTooLarge,
    );
    let mut request = request(1);
    request.params = FixtureOperation::File { path: "x".repeat(MIN_FRAME_BYTES) };
    refuses(codec.encode_request(&request), RemoteProtocolRefusal::FrameTooLarge);
    let mut response = success(&request);
    let RpcResponse::Success(value) = &mut response else { panic!("expected success fixture") };
    value.result.push("x".repeat(MIN_FRAME_BYTES));
    refuses(codec.encode_response(&response, &request), RemoteProtocolRefusal::FrameTooLarge);
}

#[test]
fn chunked_mutation_rejects_aggregate_decoded_payload_above_the_framing_allowance() {
    let codec = binding();
    let mut request = request(2);
    let half = MAX_CHUNKED_REQUEST_BYTES / 2 + MAX_CHUNKED_REQUEST_FRAMING_BYTES;
    request.method = RpcMethod::RepositoryMutation;
    request.params = FixtureOperation::Pair { first: "x".repeat(half), second: "x".repeat(half) };
    refuses(codec.encode_transfer_request(&request), RemoteProtocolRefusal::FrameTooLarge);
    let oversized = serde_json::to_vec(&request).unwrap();
    refuses(
        codec.decode_transfer_request::<FixtureOperation>(&oversized),
        RemoteProtocolRefusal::FrameTooLarge,
    );
}

#[test]
fn only_lfs_store_gets_the_larger_decoded_request_budget() {
    use shared_types::remote_codec::RequestTransferBudget;
    use shared_types::remote_protocol::MAX_LFS_STORE_BASE64_BYTES;

    let codec = binding();
    let mut request = request(3);
    request.params = FixtureOperation::File { path: "x".repeat(MAX_CHUNKED_REQUEST_BYTES + 1) };
    request.method = RpcMethod::RepositoryLfsStore;
    let bytes = codec.encode_transfer_request(&request).unwrap();
    let mut lfs_budget = RequestTransferBudget::default();
    for chunk in bytes.chunks(MAX_REQUEST_BYTES - 1) {
        lfs_budget.accept(chunk).unwrap();
    }
    let decoded: RpcRequest<FixtureOperation> = codec.decode_transfer_request(&bytes).unwrap();
    assert_eq!(decoded.method, RpcMethod::RepositoryLfsStore);
    assert!(MAX_LFS_STORE_BASE64_BYTES > MAX_CHUNKED_REQUEST_BYTES);
    request.method = RpcMethod::RepositoryMutation;
    refuses(codec.encode_transfer_request(&request), RemoteProtocolRefusal::FrameTooLarge);
    let bytes = serde_json::to_vec(&request).unwrap();
    refuses(
        codec.decode_transfer_request::<FixtureOperation>(&bytes),
        RemoteProtocolRefusal::FrameTooLarge,
    );
    let mut ordinary_budget = RequestTransferBudget::default();
    let mut refused = false;
    for chunk in bytes.chunks(MAX_REQUEST_BYTES - 1) {
        if let Err(error) = ordinary_budget.accept(chunk) {
            assert!(matches!(
                error,
                Error::RemoteProtocol { reason: RemoteProtocolRefusal::FrameTooLarge }
            ));
            refused = true;
            break;
        }
    }
    assert!(refused);
}
