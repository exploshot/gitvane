use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_host_specs::RemoteHostSpecsRequest;

#[test]
fn remote_host_specs_request_accepts_ssh_config_port() {
    let result =
        RemoteHostSpecsRequest::new("fixture.example.test".to_owned(), None, SSH_CONFIG_PORT);
    let request = result.expect("SSH config port is accepted");
    assert_eq!(request.port(), SSH_CONFIG_PORT);

    let payload = serde_json::json!({
        "schemaVersion": 1,
        "host": "fixture.example.test",
        "user": null,
        "port": SSH_CONFIG_PORT,
    });
    let decoded: Result<RemoteHostSpecsRequest, _> = serde_json::from_value(payload);
    assert_eq!(decoded.expect("SSH config port is decoded").port(), SSH_CONFIG_PORT);
}
