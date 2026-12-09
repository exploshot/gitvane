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

const PREFIXED_REST_ORIGIN: &str = "https://ghes.example.test:8443/gh/api/v3";
const PREFIXED_WEB_ORIGIN: &str = "https://ghes.example.test:8443/gh";
const CLOUD_REST_ORIGIN: &str = "https://api.github.com";
const CLOUD_WEB_ORIGIN: &str = "https://github.com";

fn bound(deployment: Deployment, rest: &str, web: &str) -> BoundCredential {
    let origin = InstanceOrigin::parse(rest).unwrap();
    let scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            deployment,
            origin.clone(),
            InstanceOrigin::parse(web).unwrap(),
        ),
        AccountId::new("1").unwrap(),
    );
    BoundCredential::new(scope, origin, AuthScheme::Bearer, ApiToken::new("fixture-token").unwrap())
        .unwrap()
}

#[test]
fn ghes_credential_attaches_to_its_graphql_endpoint_only() {
    let cases = [
        (credential(), "https://ghes.example.test:8443/api/graphql", true),
        (credential(), "https://other.example.test:8443/api/graphql", false),
        (credential(), "https://ghes.example.test:9443/api/graphql", false),
        (credential(), "https://ghes.example.test:8443/api/v3/graphql", false),
        (credential(), "https://user:secret@ghes.example.test:8443/api/graphql", false),
        (
            bound(Deployment::SelfHosted, PREFIXED_REST_ORIGIN, PREFIXED_WEB_ORIGIN),
            "https://ghes.example.test:8443/gh/api/graphql",
            true,
        ),
        (
            bound(Deployment::SelfHosted, PREFIXED_REST_ORIGIN, PREFIXED_WEB_ORIGIN),
            "https://ghes.example.test:8443/api/graphql",
            false,
        ),
        (
            bound(Deployment::Cloud, CLOUD_REST_ORIGIN, CLOUD_WEB_ORIGIN),
            "https://api.github.com/api/graphql",
            false,
        ),
        (
            bound(Deployment::Cloud, CLOUD_REST_ORIGIN, CLOUD_WEB_ORIGIN),
            "https://api.github.com/graphql",
            true,
        ),
    ];
    for (credential, url, accepted) in cases {
        let outcome = credential.authorize(&Url::parse(url).unwrap());
        assert_eq!(outcome.is_ok(), accepted, "{url}");
    }
}
