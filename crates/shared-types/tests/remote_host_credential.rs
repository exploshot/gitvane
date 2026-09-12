use serde_json::json;
use shared_types::remote_leases::RemoteOccupiedRefusal;
use shared_types::remote_protocol::{RpcFailure, RpcFailureCode};

#[test]
fn host_credential_failure_has_distinct_safe_code_and_no_data_payload() {
    let value = json!({"code":-32004,"message":"Remote host credentials are unavailable"});
    let failure: RpcFailure = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(failure.code, RpcFailureCode::HostCredentialUnavailable);
    assert!(failure.data.is_none());
    assert_eq!(i32::from(failure.code), -32004);
    assert_eq!(serde_json::to_value(&failure).unwrap(), value);
    let mut checked = 0;
    for data in [
        json!({"host":"private-host","token":"must-not-appear"}),
        json!({"worktree":"/repo","owner":"worker","taskId":"task"}),
    ] {
        let mut invalid = value.clone();
        invalid["data"] = data;
        assert!(serde_json::from_value::<RpcFailure>(invalid).is_err());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 2);
    let invalid = RpcFailure {
        data: Some(RemoteOccupiedRefusal {
            worktree: "/repo".to_owned(),
            owner: "worker".to_owned(),
            task_id: "task".to_owned(),
        }),
        ..failure
    };
    assert!(serde_json::to_value(invalid).is_err());
}
