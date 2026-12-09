use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use reqwest::Url;

const REST_ORIGIN: &str = "https://ghes.example.test:8443/api/v3";
const WEB_ORIGIN: &str = "https://ghes.example.test:8443";

fn credential() -> BoundCredential {
    let origin = InstanceOrigin::parse(REST_ORIGIN).unwrap();
    let scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::SelfHosted,
            origin.clone(),
            InstanceOrigin::parse(WEB_ORIGIN).unwrap(),
        ),
        AccountId::new("1").unwrap(),
    );
    BoundCredential::new(scope, origin, AuthScheme::Bearer, ApiToken::new("fixture-token").unwrap())
        .unwrap()
}

#[test]
fn ghes_credential_attaches_to_its_graphql_endpoint_only() {
    let credential = credential();
    let accepted = ["https://ghes.example.test:8443/api/graphql"];
    let refused = [
        "https://other.example.test:8443/api/graphql",
        "https://ghes.example.test:9443/api/graphql",
        "https://ghes.example.test:8443/api/v3/graphql",
        "https://user:secret@ghes.example.test:8443/api/graphql",
    ];
    assert_eq!(accepted.len(), 1);
    assert_eq!(refused.len(), 4);
    for url in accepted {
        assert!(credential.authorize(&Url::parse(url).unwrap()).is_ok(), "{url}");
    }
    for url in refused {
        assert!(credential.authorize(&Url::parse(url).unwrap()).is_err(), "{url}");
    }
}
