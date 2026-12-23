use providers::contract::identity::{
    Deployment, ProviderInstance, ProviderKind, RepositoryLocator,
};
use providers::issue_sources;
use providers::provider_issues::{
    attach_details, github_comment, github_issue, github_reference, github_reference_is_pull,
    gitlab_comment, gitlab_issue, gitlab_relation, issue_browser_url,
};
use providers::transport::origin::InstanceOrigin;
use serde_json::json;

fn instance(kind: ProviderKind) -> ProviderInstance {
    let (api, web) = match kind {
        ProviderKind::GitHub => ("https://api.github.com", "https://github.com"),
        ProviderKind::GitLab => ("https://gitlab.com/api/v4", "https://gitlab.com"),
        ProviderKind::Forgejo => ("https://codeberg.org/api/v1", "https://codeberg.org"),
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
fn issue_detail_comments_and_links_preserve_provider_identity() {
    let github = instance(ProviderKind::GitHub);
    let gitlab = instance(ProviderKind::GitLab);
    let github_comment = github_comment(
        &json!({"body":"**review**","user":{"login":"alice"},"created_at":"2026-10-07T09:30:00Z"}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(github_comment.body, "**review**");
    assert_eq!(github_comment.author.as_deref(), Some("alice"));
    assert_eq!(github_comment.created_at_millis, 1_791_365_400_000);
    let note = gitlab_comment(&json!({"body":"note","author":{"username":"bob"},"created_at":"2026-10-07T09:30:00Z","system":false})).unwrap().unwrap();
    assert_eq!(note.author.as_deref(), Some("bob"));
    assert!(gitlab_comment(&json!({"system":true})).unwrap().is_none());
    let event = json!({"event":"cross-referenced","source":{"type":"issue","issue":{"number":19,"title":"Fix","html_url":"https://github.com/acme/repo/pull/19","pull_request":{}}}});
    let reference = github_reference(&event, &github).unwrap().unwrap();
    assert!(github_reference_is_pull(&event).unwrap());
    assert_eq!(reference.source, shared_types::IssueSource::GitHub);
    assert_eq!(reference.id, "https://github.com/acme/repo/pull/19");
    let relation = gitlab_relation(&json!({"iid":20,"title":"Blocker","web_url":"https://gitlab.com/acme/repo/-/issues/20","link_type":"blocks"}), &gitlab, false).unwrap();
    assert_eq!(relation.source, shared_types::IssueSource::GitLab);
    assert_eq!(relation.relationship, "blocks");
    assert_eq!(relation.id, "https://gitlab.com/acme/repo/-/issues/20");
    assert!(github_reference(&json!({"event":"cross-referenced","source":{"type":"issue","issue":{"number":19,"title":"Bad","html_url":"https://evil.example/19"}}}), &github).is_err());
}

#[test]
fn comments_stay_shown_when_the_reported_count_is_out_of_date() {
    let row = json!({"number": 7, "state": "open", "title": "Fix bug", "comments": 2,
        "user": {"login": "alice"}, "html_url": "https://github.com/acme/repo/issues/7"});
    let locator = RepositoryLocator::parse("acme/repo").unwrap();
    let mut issue = github_issue(&row, &instance(ProviderKind::GitHub), &locator).unwrap().unwrap();
    assert_eq!(issue.comment_count, Some(2));
    let comment = github_comment(
        &json!({"body":"kept","user":{"login":"alice"},"created_at":"2026-10-07T09:30:00Z"}),
    )
    .unwrap()
    .unwrap();

    attach_details(&mut issue, vec![comment.clone()], Vec::new(), Vec::new(), true);

    let details = issue.details.unwrap();
    assert_eq!(details.comments, Some(vec![comment]));
    assert!(details.partial);
}
