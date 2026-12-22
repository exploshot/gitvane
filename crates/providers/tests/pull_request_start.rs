use providers::contract::identity::{Deployment, ProviderKind};
use providers::pull_request_start::new_change_request_url;
use providers::transport::origin::InstanceOrigin;
use shared_errors::{Error, PullRequestStartRejection};

const GITHUB_ORIGIN: &str = "https://github.com";
const GITLAB_ORIGIN: &str = "https://gitlab.com";
const MAX_BRANCH_BYTES: usize = 255;

fn origin(raw: &str) -> InstanceOrigin {
    InstanceOrigin::parse(raw).expect("valid provider origin")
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
    assert_eq!(
        url,
        "https://gitlab.com/group/subgroup/project/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature%2Fa+b%2F%C3%BC&merge_request%5Btarget_branch%5D=release%2Fnext"
    );
}

#[test]
fn start_urls_encode_reserved_branch_characters() {
    let github = new_change_request_url(
        ProviderKind::GitHub,
        Deployment::Cloud,
        &origin(GITHUB_ORIGIN),
        "owner/repository",
        Some("main"),
        "topic#?%",
    )
    .expect("encoded GitHub branch");
    assert!(github.contains("main...topic%23%3F%25"));
    let gitlab = new_change_request_url(
        ProviderKind::GitLab,
        Deployment::Cloud,
        &origin(GITLAB_ORIGIN),
        "group/project",
        Some("main"),
        "topic#?%",
    )
    .expect("encoded GitLab branch");
    assert!(gitlab.contains("source_branch%5D=topic%23%3F%25"));
}

#[test]
fn start_url_refuses_invalid_and_oversized_source_branches() {
    fn assert_invalid_source(source: &str) {
        let result = new_change_request_url(
            ProviderKind::GitHub,
            Deployment::Cloud,
            &origin(GITHUB_ORIGIN),
            "owner/repository",
            Some("main"),
            source,
        );
        assert!(matches!(
            result,
            Err(Error::PullRequestStart { reason: PullRequestStartRejection::StaleRemoteBranch })
        ));
    }
    assert_invalid_source("topic\nname");
    assert_invalid_source(&"x".repeat(MAX_BRANCH_BYTES + 1));
}

#[test]
fn start_url_refuses_provider_kind_host_mismatch() {
    let result = new_change_request_url(
        ProviderKind::GitHub,
        Deployment::Cloud,
        &origin(GITLAB_ORIGIN),
        "group/project",
        Some("main"),
        "topic",
    );
    assert!(matches!(
        result,
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::UnsupportedHost })
    ));
}
