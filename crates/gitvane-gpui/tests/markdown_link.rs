use gitvane_gpui::model::{MarkdownTarget, markdown_target, tracker_markdown_target};
use shared_types::provider::{ProviderKind, ProviderRepository};
use shared_types::{TrackerConnection, TrackerSource};

fn repository(url: &str) -> ProviderRepository {
    ProviderRepository {
        connection_id: "connected".into(),
        remote_id: "widgets".into(),
        full_path: "acme/widgets".into(),
        web_url: url.into(),
        can_write: false,
    }
}

#[test]
fn connected_provider_links_preserve_repository_and_entity_for_in_app_navigation() {
    let github = repository("https://github.com/acme/widgets");
    assert_eq!(
        markdown_target(
            "https://github.com/acme/widgets/pull/572#discussion",
            &github,
            ProviderKind::GitHub
        ),
        Some(MarkdownTarget::PullRequest(572))
    );
    assert_eq!(
        markdown_target(
            "https://github.com/acme/widgets/issues/573?tab=comments",
            &github,
            ProviderKind::GitHub
        ),
        Some(MarkdownTarget::Reference("acme/widgets#573".into()))
    );
    let gitlab = repository("https://forge.example/team/acme/widgets/");
    assert_eq!(
        markdown_target(
            "https://forge.example/team/acme/widgets/-/merge_requests/572",
            &gitlab,
            ProviderKind::GitLab
        ),
        Some(MarkdownTarget::PullRequest(572))
    );
    assert_eq!(
        markdown_target(
            "https://forge.example/team/acme/widgets/-/issues/573",
            &gitlab,
            ProviderKind::GitLab
        ),
        Some(MarkdownTarget::Reference("acme/widgets#573".into()))
    );
    let oid = "a".repeat(40);
    assert_eq!(
        markdown_target(
            &format!("https://github.com/acme/widgets/commit/{oid}"),
            &github,
            ProviderKind::GitHub
        ),
        Some(MarkdownTarget::Commit(oid.clone()))
    );
    assert_eq!(
        markdown_target(
            &format!("https://forge.example/team/acme/widgets/-/commit/{oid}"),
            &gitlab,
            ProviderKind::GitLab
        ),
        Some(MarkdownTarget::Commit(oid))
    );
}

#[test]
fn foreign_malformed_and_unsafe_links_do_not_resolve_to_connected_entities() {
    let github = repository("https://github.com/acme/widgets");
    for url in [
        "https://github.com.evil.example/acme/widgets/pull/572",
        "https://github.com/other/widgets/pull/572",
        "https://github.com/acme/widgets-more/pull/572",
        "https://github.com/acme/widgets/pull/0",
        "https://github.com/acme/widgets/pull/+572",
        "https://github.com/acme/widgets/pull/572/../../other",
        "https://github.com/acme/widgets/commit/HEAD",
        "https://github.com/acme/widgets/commit/aaaaaaa/extra",
        "javascript:alert(1)",
        "file:///repository/commit/aaaaaaa",
    ] {
        assert_eq!(markdown_target(url, &github, ProviderKind::GitHub), None, "{url}");
    }
}

#[test]
fn tracker_links_require_the_connected_origin_and_a_complete_issue_key() {
    let connection = TrackerConnection {
        connection_id: "jira".into(),
        label: "Jira".into(),
        base_url: "https://tracker.example/jira/".into(),
        source: TrackerSource::Jira,
    };
    assert_eq!(
        tracker_markdown_target("https://tracker.example/jira/browse/NGG-4288", &connection),
        Some(MarkdownTarget::Reference("NGG-4288".into()))
    );
    assert_eq!(
        tracker_markdown_target("https://tracker.example.evil/jira/browse/NGG-4288", &connection),
        None
    );
    assert_eq!(
        tracker_markdown_target("https://tracker.example/jira/browse/NGG-4288/extra", &connection),
        None
    );
    let youtrack = TrackerConnection { source: TrackerSource::YouTrack, ..connection };
    for suffix in ["NGG-4288", "ngg-4288", "NGG-4288/Markdown-links", "ngg-4288/Markdown-links"] {
        assert_eq!(
            tracker_markdown_target(
                &format!("https://tracker.example/jira/issue/{suffix}"),
                &youtrack
            ),
            Some(MarkdownTarget::Reference("NGG-4288".into()))
        );
    }
    for suffix in ["NGG-4288/../other", "NGG-4288/.", "NGG-4288/title/extra"] {
        assert_eq!(
            tracker_markdown_target(
                &format!("https://tracker.example/jira/issue/{suffix}"),
                &youtrack
            ),
            None
        );
    }
}
