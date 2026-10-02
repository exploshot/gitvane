use gitvane_core::provider_commands::{
    change_request_browser_url, validate_change_request_browser_url,
};
use providers::contract::identity::{
    Deployment, ProviderInstance, ProviderKind, RepositoryLocator,
};
use providers::transport::origin::{InstanceOrigin, MAX_REQUEST_URL_BYTES};
use shared_errors::Error;

const PROVIDER_ORIGIN: &str = "https://github.com";
const CHANGE_REQUEST_URL: &str = "https://github.com/owner/repository/pull/7";

#[test]
fn change_request_browser_refuses_mismatched_host() {
    let origin = InstanceOrigin::parse(PROVIDER_ORIGIN).expect("provider origin");
    let error = validate_change_request_browser_url(
        &origin,
        "https://github.com.attacker.example/owner/repository/pull/7",
    )
    .expect_err("cross-host URL must not reach the opener");
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn change_request_browser_refuses_http_url() {
    let origin = InstanceOrigin::parse(PROVIDER_ORIGIN).expect("provider origin");
    let error =
        validate_change_request_browser_url(&origin, "http://github.com/owner/repository/pull/7")
            .expect_err("HTTP URL must not reach the opener");
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn change_request_browser_accepts_configured_https_web_origin() {
    let origin = InstanceOrigin::parse(PROVIDER_ORIGIN).expect("provider origin");
    assert_eq!(
        validate_change_request_browser_url(&origin, CHANGE_REQUEST_URL)
            .expect("matching HTTPS provider URL"),
        CHANGE_REQUEST_URL
    );
    let github = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        origin,
    );
    let locator = RepositoryLocator::parse("owner/repository").unwrap();
    assert_eq!(change_request_browser_url(&github, &locator, 7).unwrap(), CHANGE_REQUEST_URL);
    assert!(change_request_browser_url(&github, &locator, 0).is_err());

    let gitlab = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    let gitlab_locator = RepositoryLocator::parse("group/subgroup/repository").unwrap();
    assert_eq!(
        change_request_browser_url(&gitlab, &gitlab_locator, 7).unwrap(),
        "https://gitlab.com/group/subgroup/repository/-/merge_requests/7"
    );
}

#[test]
fn change_request_browser_refuses_embedded_credentials() {
    let origin = InstanceOrigin::parse(PROVIDER_ORIGIN).expect("provider origin");
    let error = validate_change_request_browser_url(
        &origin,
        "https://username:password@github.com/owner/repository/pull/7",
    )
    .expect_err("credentials must not reach the opener");
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn change_request_browser_refuses_oversized_url() {
    let origin = InstanceOrigin::parse(PROVIDER_ORIGIN).expect("provider origin");
    let url = format!("{CHANGE_REQUEST_URL}{}", "x".repeat(MAX_REQUEST_URL_BYTES));
    let error = validate_change_request_browser_url(&origin, &url)
        .expect_err("oversized URL must not reach the opener");
    assert!(matches!(error, Error::Validation { .. }));
}
