use providers::contract::identity::{Deployment, ProviderKind};
use providers::pull_request_start::new_change_request_url;
use providers::transport::origin::InstanceOrigin;
use shared_errors::{Error, PullRequestStartRejection};

const GITHUB_ORIGIN: &str = "https://github.com";
const GITLAB_ORIGIN: &str = "https://gitlab.com";

fn origin(raw: &str) -> InstanceOrigin {
    InstanceOrigin::parse(raw).expect("valid provider origin")
}

#[test]
fn github_start_url_uses_synced_default_branch_and_encoded_source() {
    let url = new_change_request_url(
        ProviderKind::GitHub,
        Deployment::Cloud,
        &origin(GITHUB_ORIGIN),
        "owner/repository",
        Some("release/next"),
        "feature/a b/ü",
    )
    .expect("cloud GitHub compare URL");
    assert_eq!(url, "https://github.com/owner/repository/compare/release%2Fnext...feature%2Fa%20b%2F%C3%BC?expand=1");
}

#[test]
fn gitlab_start_url_uses_synced_default_branch_and_encoded_query() {
    let url = new_change_request_url(
        ProviderKind::GitLab,
        Deployment::Cloud,
        &origin(GITLAB_ORIGIN),
        "group/subgroup/project",
        Some("release/next"),
        "feature/a b/ü",
    )
    .expect("cloud GitLab merge request URL");
    assert_eq!(url, "https://gitlab.com/group/subgroup/project/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature%2Fa+b%2F%C3%BC&merge_request%5Btarget_branch%5D=release%2Fnext");
}

#[test]
fn start_url_refuses_github_enterprise() {
    let result = new_change_request_url(
        ProviderKind::GitHub,
        Deployment::SelfHosted,
        &origin("https://ghe.example.com"),
        "group/project",
        Some("main"),
        "topic",
    );
    assert!(matches!(
        result,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::UnsupportedHost })
    ));
}

#[test]
fn start_url_refuses_self_hosted_gitlab() {
    let result = new_change_request_url(
        ProviderKind::GitLab,
        Deployment::SelfHosted,
        &origin("https://gitlab.example.com"),
        "group/project",
        Some("main"),
        "topic",
    );
    assert!(matches!(
        result,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::UnsupportedHost })
    ));
}

#[test]
fn start_url_refuses_missing_default_branch() {
    let result = new_change_request_url(
        ProviderKind::GitHub,
        Deployment::Cloud,
        &origin(GITHUB_ORIGIN),
        "owner/repository",
        None,
        "topic",
    );
    assert!(matches!(
        result,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::MissingDefaultBranch })
    ));
}
