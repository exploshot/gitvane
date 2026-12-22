use shared_types::provider::{ProviderConnectRequest, ProviderKind};

#[test]
fn provider_connection_request_rejects_unknown_secret_fields() {
    let value = serde_json::json!({"kind":"gitHub","deployment":"cloud","apiOrigin":"https://api.github.com","webOrigin":"https://github.com", "token":"fixture-token", "tokenKind":"personalAccess","proxy":null,"trustedRootPem":null});
    let parsed: ProviderConnectRequest = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed.kind, ProviderKind::GitHub);
    let mut injected = value;
    injected["redirectCredentials"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ProviderConnectRequest>(injected).is_err());
}
