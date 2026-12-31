use providers::contract::auth::AuthScheme;
use providers::contract::identity::*;
use providers::deployment::deployed_preview;
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::ApiClient;
use serde_json::json;
use shared_types::preview_backend::MAX_PREVIEW_ADDRESS_BYTES;
use std::sync::Arc;

use super::support::{ScriptedTransport, instance, response};

const HEAD: &str = "0123456789012345678901234567890123456789";
const OTHER_HEAD: &str = "9876543210987654321098765432109876543210";

fn scope_for(kind: ProviderKind) -> AccountScope {
    AccountScope::new(instance(kind, Deployment::Cloud), AccountId::new("1").unwrap())
}

fn client(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
    let scheme = AuthScheme::default_for(scope.instance().kind());
    super::support::client(scope, transport, scheme, "fixture-token-never-live")
}

fn repository(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

#[test]
fn only_plain_https_addresses_are_offered() {
    let offered = deployed_preview("https://pr-7.example.test:8443/app").unwrap();
    assert_eq!(offered.host, "pr-7.example.test:8443");
    assert_eq!(offered.address, "https://pr-7.example.test:8443/app");
    let long = format!("https://example.test/{}", "a".repeat(MAX_PREVIEW_ADDRESS_BYTES));
    let refused = [
        "http://example.test",
        "javascript:alert(1)",
        "file:///etc/hosts",
        "https://user@example.test",
        "https://user:secret@example.test",
        "not an address",
        long.as_str(),
    ];
    assert!(refused.len() >= 7);
    for address in refused {
        assert_eq!(deployed_preview(address), None, "{address}");
    }
}

#[tokio::test]
async fn github_takes_the_newest_successful_deployment_of_the_head() {
    let scope = scope_for(ProviderKind::GitHub);
    let row = json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":true,"admin":false},
        "html_url":"https://github.com/group/project"});
    let transport = ScriptedTransport::new(vec![
        response(row),
        response(json!([{"id":2},{"id":1}])),
        response(json!([{"state":"failure","environment_url":"https://broken.example.test"}])),
        response(json!([{"state":"success","environment_url":"https://pr-7.example.test"}])),
    ]);
    let adapter = GithubAdapter::new(client(&scope, transport.clone())).unwrap();
    let found = adapter.deployed_preview(&repository(&scope), HEAD).await.unwrap();
    assert_eq!(found.unwrap().host, "pr-7.example.test");
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn gitlab_ignores_deployments_of_other_commits() {
    let scope = scope_for(ProviderKind::GitLab);
    let deployments = json!([
        {"sha":OTHER_HEAD,"environment":{"external_url":"https://other.example.test"}},
        {"sha":HEAD,"environment":{"external_url":null}},
        {"sha":HEAD,"environment":{"external_url":"https://review.example.test"}},
    ]);
    let transport = ScriptedTransport::new(vec![response(deployments)]);
    let adapter = GitlabAdapter::new(client(&scope, transport.clone())).unwrap();
    let found = adapter.deployed_preview(&repository(&scope), HEAD).await.unwrap();
    assert_eq!(found.unwrap().host, "review.example.test");
    transport.assert_exhausted(1);
}
