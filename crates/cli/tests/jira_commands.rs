use std::future::Future;
use std::pin::Pin;
use std::process::{Command, Output};

use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::Command as CliCommand;
use gitvane_cli::commands::issue::{
    IssueCommand, JiraIssueCommand, TrackerCommand, jira_with_source,
};
use gitvane_core::issue_trackers::JiraIssueSource;
use providers::jira::{parse_issue_preview, parse_search_results};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::{TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview, TrackerSource};

const CONNECTION_ID: &str = "jira-missing";
const PROJECT_KEY: &str = "PROJ";
const ISSUE_ID: &str = "PROJ-123";
const JQL: &str = "project = PROJ";
const ABSENT_TOKEN_ENV: &str = "GV_NGG_1813_ABSENT_JIRA_TOKEN";
const EXIT_NOT_FOUND: i32 = 3;
const EXIT_CREDENTIAL: i32 = 7;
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
    let output = jira_with_source(
        JiraIssueCommand::List {
            connection_id: CONNECTION_ID.to_owned(),
            project_key: PROJECT_KEY.to_owned(),
            offset: 0,
        },
        &source,
    )
    .await
    .expect("list output");
    assert_eq!(output.command, "issue.jira.list");
    assert_eq!(output.result["issues"][0]["issueId"], json!(ISSUE_ID));
    assert_eq!(output.result["hasMore"], json!(true));
    assert!(output.text.contains("More issues: use --offset 20"));
}

#[tokio::test]
async fn jira_show_renders_fixture_success() {
    let source = FixtureJiraSource { expected_jql: JQL, more: false };
    let output = jira_with_source(
        JiraIssueCommand::Show {
            connection_id: CONNECTION_ID.to_owned(),
            issue_id: ISSUE_ID.to_owned(),
        },
        &source,
    )
    .await
    .expect("show output");
    assert_eq!(output.command, "issue.jira.show");
    assert_eq!(output.result["kind"], json!("found"));
    assert_eq!(output.result["issue"]["issueId"], json!(ISSUE_ID));
    assert!(output.text.contains("Ship the Jira adapter"));
}

#[tokio::test]
async fn jira_search_renders_fixture_success() {
    let source = FixtureJiraSource { expected_jql: JQL, more: false };
    let output = jira_with_source(
        JiraIssueCommand::Search {
            connection_id: CONNECTION_ID.to_owned(),
            jql: JQL.to_owned(),
            offset: 0,
        },
        &source,
    )
    .await
    .expect("search output");
    assert_eq!(output.command, "issue.jira.search");
    assert_eq!(output.result["issues"][0]["issueId"], json!(ISSUE_ID));
    assert_eq!(output.result["hasMore"], json!(false));
    assert!(!output.text.contains("More issues"));
}

#[tokio::test]
async fn jira_list_rejects_invalid_project_before_fetch() {
    let source = FixtureJiraSource { expected_jql: LIST_JQL, more: false };
    let error = jira_with_source(
        JiraIssueCommand::List {
            connection_id: CONNECTION_ID.to_owned(),
            project_key: "bad key".to_owned(),
            offset: 0,
        },
        &source,
    )
    .await
    .expect_err("invalid Jira project");
    assert!(matches!(error, gitvane_cli::reply::Failure::Local(Error::Validation { .. })));
}

#[tokio::test]
async fn jira_show_rejects_invalid_key_before_fetch() {
    let source = FixtureJiraSource { expected_jql: JQL, more: false };
    let error = jira_with_source(
        JiraIssueCommand::Show {
            connection_id: CONNECTION_ID.to_owned(),
            issue_id: "bad key".to_owned(),
        },
        &source,
    )
    .await
    .expect_err("invalid Jira issue key");
    assert!(matches!(error, gitvane_cli::reply::Failure::Local(Error::Validation { .. })));
}

fn run(arguments: &[&str], directory: &tempfile::TempDir) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .env_remove(ABSENT_TOKEN_ENV)
        .output()
        .expect("run gv")
}

fn assert_missing_connection(output: Output) {
    assert_eq!(output.status.code(), Some(EXIT_NOT_FOUND));
    let reply: Value = serde_json::from_slice(&output.stdout).expect("JSON failure");
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "record_not_found");
    assert_eq!(reply["class"], "not_found");
    assert!(reply["message"].as_str().expect("message").contains(CONNECTION_ID));
}

#[test]
fn jira_list_reaches_connection_lookup() {
    let directory = tempfile::tempdir().expect("data directory");
    let parsed = Cli::try_parse_from([
        "gv",
        "issue",
        "jira",
        "list",
        "--connection-id",
        CONNECTION_ID,
        "--project-key",
        PROJECT_KEY,
    ])
    .expect("Jira list route");
    assert!(matches!(
        parsed.command,
        CliCommand::Issue {
            command: IssueCommand::Jira {
                command: JiraIssueCommand::List { connection_id, project_key, offset: 0 }
            }
        } if connection_id == CONNECTION_ID && project_key == PROJECT_KEY
    ));
    assert_missing_connection(run(
        &["issue", "jira", "list", "--connection-id", CONNECTION_ID, "--project-key", PROJECT_KEY],
        &directory,
    ));
}

#[test]
fn jira_show_reaches_connection_lookup() {
    let directory = tempfile::tempdir().expect("data directory");
    let parsed = Cli::try_parse_from([
        "gv",
        "issue",
        "jira",
        "show",
        "--connection-id",
        CONNECTION_ID,
        ISSUE_ID,
    ])
    .expect("Jira show route");
    assert!(matches!(
        parsed.command,
        CliCommand::Issue {
            command: IssueCommand::Jira {
                command: JiraIssueCommand::Show { connection_id, issue_id }
            }
        } if connection_id == CONNECTION_ID && issue_id == ISSUE_ID
    ));
    assert_missing_connection(run(
        &["issue", "jira", "show", "--connection-id", CONNECTION_ID, ISSUE_ID],
        &directory,
    ));
}

#[test]
fn jira_search_reaches_connection_lookup() {
    let directory = tempfile::tempdir().expect("data directory");
    let parsed = Cli::try_parse_from([
        "gv",
        "issue",
        "jira",
        "search",
        "--connection-id",
        CONNECTION_ID,
        JQL,
    ])
    .expect("Jira search route");
    assert!(matches!(
        parsed.command,
        CliCommand::Issue {
            command: IssueCommand::Jira {
                command: JiraIssueCommand::Search { connection_id, jql, offset: 0 }
            }
        } if connection_id == CONNECTION_ID && jql == JQL
    ));
    assert_missing_connection(run(
        &["issue", "jira", "search", "--connection-id", CONNECTION_ID, JQL],
        &directory,
    ));
}

#[test]
fn jira_list_and_search_accept_second_page_offset() {
    let page_offset = providers::jira::JIRA_PAGE_SIZE.to_string();
    for arguments in [
        vec![
            "gv",
            "issue",
            "jira",
            "list",
            "--connection-id",
            CONNECTION_ID,
            "--project-key",
            PROJECT_KEY,
            "--offset",
            &page_offset,
        ],
        vec![
            "gv",
            "issue",
            "jira",
            "search",
            "--connection-id",
            CONNECTION_ID,
            JQL,
            "--offset",
            &page_offset,
        ],
    ] {
        let parsed = Cli::try_parse_from(arguments).expect("second Jira page route");
        assert!(matches!(
            parsed.command,
            CliCommand::Issue { command: IssueCommand::Jira {
                command: JiraIssueCommand::List { offset, .. }
                    | JiraIssueCommand::Search { offset, .. }
            } } if offset == providers::jira::JIRA_PAGE_SIZE
        ));
    }
}

#[test]
fn tracker_add_reaches_jira_token_lookup() {
    let directory = tempfile::tempdir().expect("data directory");
    let parsed = Cli::try_parse_from([
        "gv",
        "issue",
        "tracker",
        "add",
        "--connection-id",
        CONNECTION_ID,
        "--base-url",
        "https://fixture.atlassian.net/",
        "--label",
        "Jira fixture",
        "--email",
        "fixture@example.com",
        "--token-env",
        ABSENT_TOKEN_ENV,
    ])
    .expect("Jira tracker add route");
    assert!(matches!(
        parsed.command,
        CliCommand::Issue {
            command: IssueCommand::Tracker {
                command: TrackerCommand::Add { connection_id, token_env, .. }
            }
        } if connection_id == CONNECTION_ID && token_env == ABSENT_TOKEN_ENV
    ));
    let output = run(
        &[
            "issue",
            "tracker",
            "add",
            "--connection-id",
            CONNECTION_ID,
            "--base-url",
            "https://fixture.atlassian.net/",
            "--label",
            "Jira fixture",
            "--email",
            "fixture@example.com",
            "--token-env",
            ABSENT_TOKEN_ENV,
        ],
        &directory,
    );
    assert_eq!(output.status.code(), Some(EXIT_CREDENTIAL));
    let reply: Value = serde_json::from_slice(&output.stdout).expect("JSON failure");
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "missing_credential");
    assert_eq!(reply["class"], "credential");
    assert!(reply["message"].as_str().expect("message").contains("issue tracker token"));
}
