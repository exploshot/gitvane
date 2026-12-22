use shared_types::ReverseRepositoryLinkResolution;

#[test]
fn reverse_link_returns_only_an_opaque_repository_id() {
    let value = serde_json::json!({
        "kind": "resolved",
        "localRepositoryId": "0123456789abcdef0123456789abcdef",
    });
    let resolution: ReverseRepositoryLinkResolution =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(resolution).unwrap(), value);
    let injected = serde_json::json!({
        "kind": "resolved",
        "localRepositoryId": "0123456789abcdef0123456789abcdef",
        "repoPath": "/private/checkout",
    });
    assert!(serde_json::from_value::<ReverseRepositoryLinkResolution>(injected).is_err());
}
