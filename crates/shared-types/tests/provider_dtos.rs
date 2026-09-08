use shared_types::provider::{ProviderConnectRequest, ProviderKind, ProviderReviewPage};

#[test]
fn provider_connection_request_rejects_unknown_secret_fields() {
    let value = serde_json::json!({"kind":"gitHub","deployment":"cloud","apiOrigin":"https://api.github.com","webOrigin":"https://github.com", "token":"fixture-token", "tokenKind":"personalAccess","proxy":null,"trustedRootPem":null});
    let parsed: ProviderConnectRequest = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed.kind, ProviderKind::GitHub);
    let mut injected = value;
    injected["redirectCredentials"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ProviderConnectRequest>(injected).is_err());
}

#[test]
fn provider_review_pages_preserve_the_section_discriminator() {
    let pages = vec![
        serde_json::json!({"kind":"files","page":{"items":[],"nextCursor":null}}),
        serde_json::json!({"kind":"comments","page":{"items":[],"nextCursor":null}}),
        serde_json::json!({"kind":"checks","page":{"items":[],"nextCursor":null}}),
        serde_json::json!({"kind":"statuses","page":{"items":[],"nextCursor":null}}),
    ];
    assert_eq!(pages.len(), 4);
    for value in pages {
        let page: ProviderReviewPage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(page).unwrap(), value);
    }
}
