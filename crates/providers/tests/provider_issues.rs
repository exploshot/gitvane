use providers::contract::identity::{
    Deployment, ProviderInstance, ProviderKind, RepositoryLocator,
};
use providers::issue_sources;
use providers::provider_issues::{github_issue, gitlab_issue, issue_browser_url};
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
    let locator = RepositoryLocator::parse("acme/repo").unwrap();
    let rows = [
        json!({"number": 7, "state": "open", "title": "Fix bug", "user": {"login": "alice"}, "assignee": {"login": "bob"}, "labels": [{"name": "bug"}], "html_url": "https://github.com/acme/repo/issues/7"}),
        json!({"number": 8, "state": "open", "title": "PR", "pull_request": {}, "user": {"login": "alice"}, "html_url": "https://github.com/acme/repo/pull/8"}),
    ];
    let parsed = rows
        .iter()
        .map(|row| github_issue(row, &provider, &locator))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(parsed.iter().flatten().count() >= 1);
    assert_eq!(parsed.iter().flatten().count(), 1);
    assert_eq!(parsed[0].as_ref().unwrap().number, 7);
    let normalized = issue_sources::provider(parsed[0].as_ref().unwrap());
    assert_eq!(normalized.assignee.as_deref(), Some("bob"));
    assert_eq!(normalized.labels, vec!["bug".to_owned()]);
    let foreign = json!({"number": 9, "state": "open", "title": "Bad", "user": {"login": "alice"}, "html_url": "https://attacker.example/issues/9"});
    assert!(github_issue(&foreign, &provider, &locator).is_err());
}

#[test]
fn github_issue_rejects_a_null_pull_request_marker() {
    let provider = instance(ProviderKind::GitHub);
    let locator = RepositoryLocator::parse("acme/repo").unwrap();
    let row = json!({
        "number": 8,
        "state": "open",
        "title": "Issue",
        "pull_request": null,
        "user": {"login": "alice"},
        "html_url": "https://github.com/acme/repo/issues/8"
    });

    assert!(github_issue(&row, &provider, &locator).is_err());
}

#[test]
fn gitlab_issue_uses_project_iid_and_validates_required_fields() {
    let provider = instance(ProviderKind::GitLab);
    let locator = RepositoryLocator::parse("acme/repo").unwrap();
    let rows = [
        json!({"iid": 12, "state": "opened", "title": "Fix bug", "author": {"username": "alice"}, "assignee": {"username": "bob"}, "labels": ["triage"], "web_url": "https://gitlab.com/acme/repo/-/issues/12"}),
        json!({"iid": 0, "state": "opened", "title": "Bad", "author": {"username": "alice"}, "web_url": "https://gitlab.com/acme/repo/-/issues/0"}),
    ];
    let parsed = rows.iter().map(|row| gitlab_issue(row, &provider, &locator)).collect::<Vec<_>>();
    assert!(parsed.iter().filter(|outcome| outcome.is_ok()).count() >= 1);
    assert_eq!(parsed[0].as_ref().unwrap().number, 12);
    let normalized = issue_sources::provider(parsed[0].as_ref().unwrap());
    assert_eq!(normalized.assignee.as_deref(), Some("bob"));
    assert_eq!(normalized.labels, vec!["triage".to_owned()]);
    assert!(parsed[1].is_err());
}

#[test]
fn issue_links_bind_to_repository_and_number_for_both_providers() {
    let github = instance(ProviderKind::GitHub);
    let github_locator = RepositoryLocator::parse("acme/repo").unwrap();
    let github_url = issue_browser_url(&github, &github_locator, 973).unwrap();
    assert_eq!(github_url, "https://github.com/acme/repo/issues/973");
    for wrong_url in [
        "https://github.com/other/repo/issues/973",
        "https://github.com/acme/repo/issues/974",
        "https://github.com/acme/repo/settings",
    ] {
        let row = json!({"number": 973, "state": "open", "title": "Fix bug", "user": {"login": "alice"}, "html_url": wrong_url});
        assert!(github_issue(&row, &github, &github_locator).is_err());
    }

    let gitlab = instance(ProviderKind::GitLab);
    let gitlab_locator = RepositoryLocator::parse("group/subgroup/repo").unwrap();
    let gitlab_url = issue_browser_url(&gitlab, &gitlab_locator, 973).unwrap();
    assert_eq!(gitlab_url, "https://gitlab.com/group/subgroup/repo/-/issues/973");
    let wrong = json!({"iid": 973, "state": "opened", "title": "Fix bug", "author": {"username": "alice"},
        "web_url": "https://gitlab.com/group/other/repo/-/issues/973"});
    assert!(gitlab_issue(&wrong, &gitlab, &gitlab_locator).is_err());
}

#[test]
fn provider_issue_preserves_all_assignees_for_github_and_gitlab() {
    let cases = [
        (
            ProviderKind::GitHub,
            json!({"number": 17, "state": "open", "title": "Review", "user": {"login": "author"}, "assignees": [{"login": "first"}, {"login": "second"}], "html_url": "https://github.com/acme/repo/issues/17"}),
        ),
        (
            ProviderKind::GitLab,
            json!({"iid": 17, "state": "opened", "title": "Review", "author": {"username": "author"}, "assignees": [{"username": "first"}, {"username": "second"}], "web_url": "https://gitlab.com/acme/repo/-/issues/17"}),
        ),
    ];
    assert_eq!(cases.len(), 2);
    for (kind, row) in cases {
        let provider = instance(kind);
        let locator = RepositoryLocator::parse("acme/repo").unwrap();
        let issue = match kind {
            ProviderKind::GitHub => github_issue(&row, &provider, &locator).unwrap().unwrap(),
            ProviderKind::GitLab => gitlab_issue(&row, &provider, &locator).unwrap(),
        };
        assert_eq!(issue.assignees, ["first", "second"]);
        assert_eq!(issue.assignee.as_deref(), Some("first"));
    }
}

#[test]
fn closed_issue_outside_first_page_preserves_state_and_assignee() {
    let github = instance(ProviderKind::GitHub);
    let gitlab = instance(ProviderKind::GitLab);
    let locator = RepositoryLocator::parse("acme/repo").unwrap();
    let github_issue = github_issue(
        &json!({"number": 973, "state": "closed", "title": "Older issue",
        "user": {"login": "alice"}, "assignee": {"login": "bob"},
        "html_url": "https://github.com/acme/repo/issues/973"}),
        &github,
        &locator,
    )
    .unwrap()
    .unwrap();
    let gitlab_issue = gitlab_issue(
        &json!({"iid": 973, "state": "closed", "title": "Older issue",
        "author": {"username": "alice"}, "assignee": {"username": "bob"},
        "web_url": "https://gitlab.com/acme/repo/-/issues/973"}),
        &gitlab,
        &locator,
    )
    .unwrap();
    assert_eq!(github_issue.number, 973);
    assert_eq!(gitlab_issue.number, 973);
    assert_eq!(github_issue.state, shared_types::provider::ProviderRequestState::Closed);
    assert_eq!(gitlab_issue.state, shared_types::provider::ProviderRequestState::Closed);
    assert_eq!(issue_sources::provider(&github_issue).state, "closed");
    assert_eq!(issue_sources::provider(&gitlab_issue).state, "closed");
    assert_eq!(github_issue.assignee.as_deref(), Some("bob"));
    assert_eq!(gitlab_issue.assignee.as_deref(), Some("bob"));
}

#[test]
fn provider_issue_preserves_update_description_and_comment_count() {
    let cases = [
        (
            ProviderKind::GitHub,
            json!({"number": 17, "state": "open", "title": "Review", "user": {"login": "alice"},
            "html_url": "https://github.com/acme/repo/issues/17", "updated_at": "2026-10-07T09:30:00Z",
            "body": "Github **details**", "comments": 4}),
            "Github **details**",
            4,
        ),
        (
            ProviderKind::GitLab,
            json!({"iid": 17, "state": "opened", "title": "Review", "author": {"username": "alice"},
            "web_url": "https://gitlab.com/acme/repo/-/issues/17", "updated_at": "2026-10-07T09:30:00Z",
            "description": "GitLab **details**", "user_notes_count": 6}),
            "GitLab **details**",
            6,
        ),
    ];
    assert_eq!(cases.len(), 2);
    for (kind, row, description, count) in cases {
        let provider = instance(kind);
        let locator = RepositoryLocator::parse("acme/repo").unwrap();
        let issue = match kind {
            ProviderKind::GitHub => github_issue(&row, &provider, &locator).unwrap().unwrap(),
            ProviderKind::GitLab => gitlab_issue(&row, &provider, &locator).unwrap(),
        };
        assert_eq!(issue.updated_at_millis, Some(1_791_365_400_000));
        assert_eq!(issue.description.as_deref(), Some(description));
        assert_eq!(issue.comment_count, Some(count));
    }
}

#[test]
fn provider_issue_rejects_invalid_update_and_comment_count() {
    let provider = instance(ProviderKind::GitHub);
    let locator = RepositoryLocator::parse("acme/repo").unwrap();
    let mut row = json!({"number": 17, "state": "open", "title": "Review", "user": {"login": "alice"},
        "html_url": "https://github.com/acme/repo/issues/17", "updated_at": "invalid", "comments": 1});
    assert!(github_issue(&row, &provider, &locator).is_err());
    row["updated_at"] = json!("2026-10-07T09:30:00Z");
    row["comments"] = json!(-1);
    assert!(github_issue(&row, &provider, &locator).is_err());
}
