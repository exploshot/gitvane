use std::future::Future;
use std::pin::Pin;

use gitvane_core::issue_trackers::{
    JiraIssueRead, JiraIssueReadOutcome, JiraIssueSource, jira_read_with_source,
};
use providers::jira::{parse_issue_preview, parse_search_results};
use serde_json::Value;
use shared_errors::Error;
use shared_types::{TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview, TrackerSource};

const CONNECTION_ID: &str = "jira-missing";
const PROJECT_KEY: &str = "PROJ";
const ISSUE_ID: &str = "PROJ-123";
const JQL: &str = "project = PROJ";
const LIST_JQL: &str = "project = PROJ AND statusCategory != Done ORDER BY updated DESC";

struct FixtureJiraSource {
    expected_jql: &'static str,
    more: bool,
}

fn fixture_connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: CONNECTION_ID.to_owned(),
        base_url: "https://fixture.atlassian.net/".to_owned(),
        label: "Fixture Jira".to_owned(),
        source: TrackerSource::Jira,
    }
}

impl JiraIssueSource for FixtureJiraSource {
    fn search<'a>(
        &'a self,
        jql: &'a str,
        top: u32,
        offset: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(Vec<TrackerIssuePreview>, bool), Error>> + Send + 'a>>
    {
        Box::pin(async move {
            assert_eq!(jql, self.expected_jql);
            assert_eq!(top, providers::jira::JIRA_PAGE_SIZE);
            assert_eq!(offset, 0);
            let response: Value = serde_json::from_str(include_str!(
                "../../providers/tests/fixtures/jira/cloud_v3_search.json"
            ))
            .expect("search fixture");
            Ok((parse_search_results(&fixture_connection(), &response, top)?, self.more))
        })
    }

    fn preview<'a>(
        &'a self,
        issue_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<TrackerIssueOutcome, Error>> + Send + 'a>> {
        Box::pin(async move {
            let response: Value = serde_json::from_str(include_str!(
                "../../providers/tests/fixtures/jira/cloud_v3_issue.json"
            ))
            .expect("issue fixture");
            Ok(TrackerIssueOutcome::Found {
                issue: Box::new(parse_issue_preview(&fixture_connection(), issue_id, &response)?),
            })
        })
    }
}

#[tokio::test]
async fn jira_list_renders_fixture_success_and_next_page() {
    let source = FixtureJiraSource { expected_jql: LIST_JQL, more: true };
    let output = jira_read_with_source(
        JiraIssueRead::List { project_key: PROJECT_KEY.to_owned(), offset: 0 },
        &source,
    )
    .await
    .expect("list output");
    let JiraIssueReadOutcome::Page { issues, offset, has_more } = output else {
        panic!("expected Jira issue page");
    };
    assert!(!issues.is_empty());
    assert_eq!(issues[0].issue_id, ISSUE_ID);
    assert_eq!(offset, 0);
    assert!(has_more);
}

#[tokio::test]
async fn jira_show_renders_fixture_success() {
    let source = FixtureJiraSource { expected_jql: JQL, more: false };
    let output =
        jira_read_with_source(JiraIssueRead::Show { issue_id: ISSUE_ID.to_owned() }, &source)
            .await
            .expect("show output");
    let JiraIssueReadOutcome::Issue(TrackerIssueOutcome::Found { issue }) = output else {
        panic!("expected Jira issue");
    };
    assert_eq!(issue.issue_id, ISSUE_ID);
    assert_eq!(issue.summary, "Ship the Jira adapter");
}

#[tokio::test]
async fn jira_show_rejects_invalid_key_before_fetch() {
    let source = FixtureJiraSource { expected_jql: JQL, more: false };
    let error =
        jira_read_with_source(JiraIssueRead::Show { issue_id: "bad key".to_owned() }, &source)
            .await
            .err()
            .expect("invalid Jira issue key");
    assert!(matches!(error, Error::Validation { .. }));
}
