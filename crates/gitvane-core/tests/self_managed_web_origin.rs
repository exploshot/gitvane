use gitvane_core::provider_commands::change_request_browser_url;
use providers::contract::identity::{
    Deployment, ProviderInstance, ProviderKind, RepositoryLocator,
};
use providers::transport::origin::InstanceOrigin;

const API: &str = "https://git.example.com:8443/gitlab/api/v4";
const WEB: &str = "https://git.example.com:8443/gitlab";
const REPOSITORY: &str = "group/subgroup/project";
const NUMBER: u64 = 7;
const MERGE_REQUEST_URL: &str =
    "https://git.example.com:8443/gitlab/group/subgroup/project/-/merge_requests/7";

#[test]
fn self_managed_web_origin_with_prefix_and_port_yields_the_exact_browser_url() {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::SelfHosted,
        InstanceOrigin::parse(API).unwrap(),
        InstanceOrigin::parse(WEB).unwrap(),
    );
    let locator = RepositoryLocator::parse(REPOSITORY).unwrap();
    let url = change_request_browser_url(&instance, &locator, NUMBER).unwrap();
    assert_eq!(url, MERGE_REQUEST_URL);
}
