use serde_json::json;
use shared_types::remote_protocol::{
    MAX_DETAIL_CHARACTERS, ProtocolText, RemoteGrantId, RequestId, RpcFailureCode,
};

#[test]
fn request_ids_reject_ambiguous_or_lossy_json_representations() {
    let rejected: Vec<_> = ["0", "01", "-1", "18446744073709551616", "1.0", "1e2", " ", ""]
        .into_iter()
        .map(|value| serde_json::to_string(value).unwrap())
        .chain(["1".to_owned(), "null".to_owned()])
        .map(|json| serde_json::from_str::<RequestId>(&json))
        .collect();
    assert!(rejected.len() > 5);
    assert!(rejected.iter().all(Result::is_err));
    assert_eq!(RequestId::new(u64::MAX).unwrap().value(), u64::MAX);
}

#[test]
fn grant_handles_cannot_be_paths_and_wire_messages_cannot_hide_control_text() {
    let rejected: Vec<_> = ["/tmp/repository", "file:///work/repo", "grant with spaces", "short"]
        .into_iter()
        .map(|value| RemoteGrantId::try_from(value.to_owned()))
        .collect();
    assert!(rejected.len() > 2);
    assert!(rejected.iter().all(Result::is_err));
    assert!(ProtocolText::try_from("hidden\u{1b}[31m".to_owned()).is_err());
    assert!(ProtocolText::try_from("misleading\u{202e}text".to_owned()).is_err());
    assert!(ProtocolText::try_from("x".repeat(MAX_DETAIL_CHARACTERS + 1)).is_err());
    assert!(ProtocolText::try_from("Safe diagnostic".to_owned()).is_ok());
}

#[test]
fn failure_codes_are_closed_and_round_trip_as_json_rpc_numbers() {
    let codes = [
        RpcFailureCode::InvalidRequest,
        RpcFailureCode::MethodNotFound,
        RpcFailureCode::InvalidParameters,
        RpcFailureCode::ExecutionFailed,
        RpcFailureCode::Unauthorized,
        RpcFailureCode::OutcomeUnknown,
        RpcFailureCode::GitExit,
    ];
    let encoded: Vec<_> = codes.iter().map(|code| serde_json::to_value(code).unwrap()).collect();
    assert!(encoded.len() > 1);
    for (code, value) in codes.into_iter().zip(encoded) {
        assert!(value.is_i64());
        assert_eq!(serde_json::from_value::<RpcFailureCode>(value).unwrap(), code);
    }
    assert!(RpcFailureCode::try_from(0).is_err());
}
