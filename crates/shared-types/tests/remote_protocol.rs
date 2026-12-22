use serde_json::json;
use shared_types::remote_protocol::{
    MAX_DETAIL_CHARACTERS, ProtocolText, RemoteGrantId, RequestId, RpcFailure, RpcFailureCode,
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

#[test]
fn git_exit_failure_requires_matching_nonzero_payload() {
    let value = json!({
        "code": -32007,
        "message": "Git command failed",
        "gitExit": {
            "exitCode": 128,
            "stdout": "",
            "stderr": "error: tag 'missing-tag' not found.\n",
            "stdoutTruncated": false,
            "stderrTruncated": false
        }
    });
    let failure: RpcFailure = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(failure.code, RpcFailureCode::GitExit);
    assert_eq!(failure.git_exit.as_ref().unwrap().exit_code, 128);
    assert_eq!(serde_json::to_value(failure).unwrap(), value);
    let mut rejected = Vec::new();
    let mut missing = value.clone();
    missing.as_object_mut().unwrap().remove("gitExit");
    rejected.push(missing);
    let mut zero = value.clone();
    zero["gitExit"]["exitCode"] = json!(0);
    rejected.push(zero);
    let mut mislabeled = value.clone();
    mislabeled["code"] = json!(-32002);
    rejected.push(mislabeled);
    assert_eq!(rejected.len(), 3);
    assert!(rejected.into_iter().all(|wire| serde_json::from_value::<RpcFailure>(wire).is_err()));
}

#[test]
fn typed_execution_failures_reject_unknown_and_mismatched_codes() {
    let valid = serde_json::json!({
        "code": -32000,
        "message": "invalid remote input",
        "typed": {"code": "validation", "class": "invalid_input"}
    });
    let parsed: RpcFailure = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), valid);
    for typed in [
        serde_json::json!({"code": "unknown", "class": "invalid_input"}),
        serde_json::json!({"code": "validation", "class": "internal"}),
    ] {
        let mut invalid = valid.clone();
        invalid["typed"] = typed;
        assert!(serde_json::from_value::<RpcFailure>(invalid).is_err());
    }
    let mut invalid = valid;
    invalid["code"] = serde_json::json!(-32002);
    assert!(serde_json::from_value::<RpcFailure>(invalid).is_err());
}

#[test]
fn head_change_and_uncertain_feedback_have_registered_daemon_wire_codes() {
    use shared_errors::{Error, ErrorClass};
    use shared_types::remote_protocol::RpcTypedFailure;
    fn roundtrip(error: Error, expected_code: &str, expected_class: ErrorClass) {
        let failure = RpcTypedFailure::from_error(&error).unwrap();
        let json = serde_json::to_value(failure).unwrap();
        let decoded: RpcTypedFailure = serde_json::from_value(json).unwrap();
        assert_eq!(decoded.code().unwrap(), expected_code);
        assert_eq!(decoded.class().unwrap(), expected_class);
    }
    roundtrip(
        Error::ReviewHeadChanged { reason: "the revision moved".into() },
        "review_head_changed",
        ErrorClass::Conflict,
    );
    roundtrip(
        Error::FeedbackDeliveryUncertain { detail: "acknowledgement lost".into() },
        "feedback_delivery_uncertain",
        ErrorClass::Transport,
    );
}
