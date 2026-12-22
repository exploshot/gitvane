use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteProtocolRefusal};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, MAX_CHUNKED_REQUEST_BYTES,
    MAX_CHUNKED_REQUEST_FRAMING_BYTES, MAX_CHUNKED_REQUEST_WIRE_BYTES, MAX_REQUEST_BYTES,
    MAX_RESPONSE_BYTES, MIN_FRAME_BYTES, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
    RemoteIncarnationId, RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode,
    RpcMethod, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use shared_types::{WorkingFileSaveRequest, WorkingFileVersion};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::remote_codec::{
    ProtocolBinding, RequestReplayGuard, decode_hello, decode_welcome, encode_hello, encode_welcome,
};
use workspace_runtime::repository_operation::RepositoryOperation;

const VERSION_SIX: u16 = 6;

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
fn version_six_peers_are_refused_with_typed_handshake_errors() {
    let (mut hello, mut welcome) = handshake();
    assert_eq!(hello.protocol_version, REMOTE_PROTOCOL_VERSION);
    assert_eq!(welcome.protocol_version, REMOTE_PROTOCOL_VERSION);

    hello.protocol_version = VERSION_SIX;
    refuses(
        decode_hello(&serde_json::to_vec(&hello).unwrap()),
        RemoteProtocolRefusal::UnsupportedVersion,
    );
    refuses(encode_hello(&hello), RemoteProtocolRefusal::UnsupportedVersion);

    hello.protocol_version = REMOTE_PROTOCOL_VERSION;
    welcome.protocol_version = VERSION_SIX;
    refuses(
        decode_welcome(&serde_json::to_vec(&welcome).unwrap(), &hello),
        RemoteProtocolRefusal::UnsupportedVersion,
    );
    refuses(encode_welcome(&welcome, &hello), RemoteProtocolRefusal::UnsupportedVersion);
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
fn chunked_mutation_accepts_exactly_four_mibibytes_of_escaped_edit_text() {
    let codec = binding();
    let base = request(1);
    let mut edit = RpcRequest {
        jsonrpc: base.jsonrpc,
        protocol_version: base.protocol_version,
        session_id: base.session_id,
        incarnation: base.incarnation,
        id: base.id,
        grant_id: base.grant_id,
        method: RpcMethod::RepositoryMutation,
        params: RepositoryOperation::Mutation(MutationOperation::SaveWorkingFile {
            request: WorkingFileSaveRequest {
                path: "edit.txt".to_owned(),
                content: "\n".repeat(MAX_CHUNKED_REQUEST_BYTES),
                version: WorkingFileVersion {
                    scope: "scope".to_owned(),
                    identity: "identity".to_owned(),
                    blob_oid: "blob".to_owned(),
                    mode: 0,
                },
            },
        }),
    };
    let encoded = codec.encode_transfer_request(&edit).unwrap();
    assert!(encoded.len() > MAX_CHUNKED_REQUEST_BYTES);
    assert!(encoded.len() <= MAX_CHUNKED_REQUEST_WIRE_BYTES);
    let decoded: RpcRequest<RepositoryOperation> = codec.decode_transfer_request(&encoded).unwrap();
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), encoded);

    let RepositoryOperation::Mutation(MutationOperation::SaveWorkingFile { request }) =
        &mut edit.params
    else {
        panic!("expected edit fixture")
    };
    request.content.push('\n');
    refuses(codec.encode_transfer_request(&edit), RemoteProtocolRefusal::FrameTooLarge);
    let oversized = serde_json::to_vec(&edit).unwrap();
    refuses(
        codec.decode_transfer_request::<RepositoryOperation>(&oversized),
        RemoteProtocolRefusal::FrameTooLarge,
    );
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
fn response_cannot_contain_both_result_and_error_and_failures_remain_typed() {
    let codec = binding();
    let request = request(1);
    let failure: RpcResponse<Vec<String>> = RpcResponse::Failure(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: request.session_id.clone(),
        incarnation: request.incarnation.clone(),
        id: request.id,
        grant_id: request.grant_id.clone(),
        error: RpcFailure {
            data: None,
            git_exit: None,
            typed: None,
            code: RpcFailureCode::OutcomeUnknown,
            message: ProtocolText::try_from("Operation outcome is unknown".to_owned()).unwrap(),
        },
    });
    let bytes = codec.encode_response(&failure, &request).unwrap();
    assert_eq!(codec.decode_response::<Vec<String>, _>(&bytes, &request).unwrap(), failure);
    let mut combined = serde_json::to_value(&failure).unwrap();
    combined["result"] = serde_json::json!([]);
    refuses(
        codec.decode_response::<Vec<String>, _>(&serde_json::to_vec(&combined).unwrap(), &request),
        RemoteProtocolRefusal::InvalidEnvelope,
    );
}

#[test]
fn optional_diff_flags_keep_their_omitted_false_wire_contract() {
    use shared_types::DiffTarget;
    use workspace_runtime::reads::ReadOperation;
    for flag in [false, true] {
        for (operation, field) in [
            (
                ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: flag },
                "trackedOnly",
            ),
            (
                ReadOperation::DiffStats {
                    target: DiffTarget::WorkdirToIndex,
                    paths: vec!["a.txt".into()],
                    tracked_only: flag,
                },
                "trackedOnly",
            ),
            (
                ReadOperation::DiffPath {
                    target: DiffTarget::WorkdirToIndex,
                    path: "a.txt".into(),
                    ignore_whitespace: flag,
                },
                "ignoreWhitespace",
            ),
        ] {
            let wire = serde_json::to_value(&operation).unwrap();
            let params = wire.get("parameters").expect("parameters");
            assert_eq!(params.get(field), flag.then_some(&serde_json::Value::Bool(true)));
            let restored: ReadOperation = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(restored).unwrap(), wire);
        }
    }
}
