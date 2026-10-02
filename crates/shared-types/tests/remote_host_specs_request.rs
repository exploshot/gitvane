use shared_errors::SshHostSpecsError;
use shared_types::remote_host_specs::RemoteHostSpecsRequest;

const ZERO_PORT: u16 = 0;

#[test]
fn remote_host_specs_request_rejects_zero_port_at_the_boundary() {
    let result = RemoteHostSpecsRequest::new("fixture.example.test".to_owned(), None, ZERO_PORT);

    assert!(matches!(result, Err(SshHostSpecsError::InvalidRequest { field: "port" })));

    let payload = serde_json::json!({
        "schemaVersion": 1,
        "host": "fixture.example.test",
        "user": null,
        "port": ZERO_PORT,
    });
    let decoded: Result<RemoteHostSpecsRequest, _> = serde_json::from_value(payload);

    assert!(decoded.is_err());
}
