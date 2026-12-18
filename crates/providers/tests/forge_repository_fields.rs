use providers::contract::identity::{Deployment, ProviderInstance};
use providers::transport::origin::InstanceOrigin;
use providers::{github, gitlab};
use serde_json::json;
use shared_types::forge_repository::{ForgeRepositoryQuery, ForgeVisibility};
use shared_types::provider::ProviderKind;

const GITHUB_STARS: u64 = 1234;
const GITLAB_STARS: u64 = 7;
const PUSHED_AT: &str = "2026-12-01T10:00:00Z";

fn cloud_instance(kind: ProviderKind, api: &str, web: &str) -> ProviderInstance {
    ProviderInstance::new(
        kind,
        Deployment::Cloud,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    )
}

#[test]
fn github_listing_maps_visibility_stars_and_push_time() {
    let instance =
        cloud_instance(ProviderKind::GitHub, "https://api.github.com", "https://github.com");
    let value = json!({"id":42,"full_name":"group/project","fork":false,"visibility":"internal",
        "private":true,"stargazers_count":GITHUB_STARS,"pushed_at":PUSHED_AT,
        "html_url":"https://github.com/group/project"});
    let mapped = github::parse_forge_repository(&value, &instance).unwrap();
    assert_eq!(mapped.visibility, ForgeVisibility::Internal);
    assert_eq!(mapped.stars, GITHUB_STARS);
    assert_eq!(mapped.pushed_at.as_deref(), Some(PUSHED_AT));
    assert_eq!(mapped.summary.full_path, "group/project");
}

#[test]
fn github_listing_without_visibility_falls_back_to_the_private_flag() {
    let instance =
        cloud_instance(ProviderKind::GitHub, "https://api.github.com", "https://github.com");
    let base = json!({"id":42,"full_name":"group/project","fork":false,"stargazers_count":0,
        "pushed_at":null,"html_url":"https://github.com/group/project"});
    let mut visibilities = Vec::new();
    for private in [true, false] {
        let mut value = base.clone();
        value["private"] = json!(private);
        let mapped = github::parse_forge_repository(&value, &instance).unwrap();
        assert_eq!(mapped.pushed_at, None);
        visibilities.push(mapped.visibility);
    }
    assert_eq!(visibilities, [ForgeVisibility::Private, ForgeVisibility::Public]);
}

#[test]
fn github_listing_rejects_an_unknown_visibility() {
    let instance =
        cloud_instance(ProviderKind::GitHub, "https://api.github.com", "https://github.com");
    let value = json!({"id":42,"full_name":"group/project","fork":false,"visibility":"secret",
        "stargazers_count":0,"html_url":"https://github.com/group/project"});
    assert!(github::parse_forge_repository(&value, &instance).is_err());
}

#[test]
fn gitlab_listing_maps_visibility_stars_and_last_activity() {
    let instance =
        cloud_instance(ProviderKind::GitLab, "https://gitlab.com/api/v4", "https://gitlab.com");
    let value = json!({"id":42,"path_with_namespace":"group/sub/project","visibility":"private",
        "star_count":GITLAB_STARS,"last_activity_at":PUSHED_AT,
        "web_url":"https://gitlab.com/group/sub/project"});
    let mapped = gitlab::parse_forge_repository(&value, &instance).unwrap();
    assert_eq!(mapped.visibility, ForgeVisibility::Private);
    assert_eq!(mapped.stars, GITLAB_STARS);
    assert_eq!(mapped.pushed_at.as_deref(), Some(PUSHED_AT));
    assert_eq!(mapped.summary.full_path, "group/sub/project");
}

#[test]
fn github_search_text_cannot_inject_qualifiers() {
    for search in ["user:other", "tool -user:other", "org:other tool"] {
        let query = ForgeRepositoryQuery::new(Some(search.to_owned()), Some("mine".to_owned()), 1);
        assert!(query.is_err());
    }
    assert!(ForgeRepositoryQuery::new(Some("tool".to_owned()), Some("mine".to_owned()), 1).is_ok());
}
