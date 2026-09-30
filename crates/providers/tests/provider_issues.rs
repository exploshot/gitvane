use providers::contract::identity::{Deployment, ProviderInstance, ProviderKind};
use providers::provider_issues::{github_issue, gitlab_issue};
use providers::transport::origin::InstanceOrigin;
use serde_json::json;

fn instance(kind: ProviderKind) -> ProviderInstance {
    let (api, web) = match kind {
        ProviderKind::GitHub => ("https://api.github.com", "https://github.com"),
        ProviderKind::GitLab => ("https://gitlab.com/api/v4", "https://gitlab.com"),
    };
    ProviderInstance::new(
        kind,
        Deployment::Cloud,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    )
}

#[test]
fn github_issue_filters_pull_requests_and_rejects_foreign_urls() {
    let provider = instance(ProviderKind::GitHub);
    let rows = [
        json!({"number": 7, "title": "Fix bug", "user": {"login": "alice"}, "html_url": "https://github.com/acme/repo/issues/7"}),
        json!({"number": 8, "title": "PR", "pull_request": {}, "user": {"login": "alice"}, "html_url": "https://github.com/acme/repo/pull/8"}),
    ];
    let parsed =
        rows.iter().map(|row| github_issue(row, &provider)).collect::<Result<Vec<_>, _>>().unwrap();
    assert!(parsed.iter().flatten().count() >= 1);
    assert_eq!(parsed.iter().flatten().count(), 1);
    assert_eq!(parsed[0].as_ref().unwrap().number, 7);
    let foreign = json!({"number": 9, "title": "Bad", "user": {"login": "alice"}, "html_url": "https://attacker.example/issues/9"});
    assert!(github_issue(&foreign, &provider).is_err());
}

#[test]
fn gitlab_issue_uses_project_iid_and_validates_required_fields() {
    let provider = instance(ProviderKind::GitLab);
    let rows = [
        json!({"iid": 12, "title": "Fix bug", "author": {"username": "alice"}, "web_url": "https://gitlab.com/acme/repo/-/issues/12"}),
        json!({"iid": 0, "title": "Bad", "author": {"username": "alice"}, "web_url": "https://gitlab.com/acme/repo/-/issues/0"}),
    ];
    let parsed = rows.iter().map(|row| gitlab_issue(row, &provider)).collect::<Vec<_>>();
    assert!(parsed.iter().filter(|outcome| outcome.is_ok()).count() >= 1);
    assert_eq!(parsed[0].as_ref().unwrap().number, 12);
    assert!(parsed[1].is_err());
}
