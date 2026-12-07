use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::gitlab::parse_change_request;
use providers::transport::origin::InstanceOrigin;
use serde_json::json;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const API: &str = "https://git.example.com:8443/gitlab/api/v4";
const WEB: &str = "https://git.example.com:8443/gitlab";
const MERGE_REQUEST_URL: &str =
    "https://git.example.com:8443/gitlab/group/subgroup/project/-/merge_requests/7";

fn identity(instance: ProviderInstance) -> RepositoryIdentity {
    RepositoryIdentity::new(
        AccountScope::new(instance, AccountId::new("tanuki").unwrap()),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/subgroup/project").unwrap(),
    )
}

fn payload(web_url: &str) -> serde_json::Value {
    json!({
        "id": 900,
        "iid": 7,
        "target_project_id": 42,
        "source_project_id": 42,
        "title": "Review",
        "description": "body",
        "state": "opened",
        "author": {"username": "author"},
        "source_branch": "topic",
        "target_branch": "main",
        "sha": HEAD,
        "diff_refs": {"head_sha": HEAD, "base_sha": BASE, "start_sha": BASE},
        "web_url": web_url,
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z"
    })
}

#[test]
fn self_managed_web_origin_with_prefix_and_port_yields_the_instance_merge_request_url() {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::SelfHosted,
        InstanceOrigin::parse(API).unwrap(),
        InstanceOrigin::parse(WEB).unwrap(),
    );
    let repository = identity(instance.clone());

    let parsed = parse_change_request(&payload(MERGE_REQUEST_URL), &instance, &repository).unwrap();
    assert_eq!(parsed.web_url, MERGE_REQUEST_URL);

    let foreign = payload("https://gitlab.com/group/subgroup/project/-/merge_requests/7");
    assert!(parse_change_request(&foreign, &instance, &repository).is_err());
}
