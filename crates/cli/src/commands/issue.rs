use crate::interrupted;
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::issue_trackers::{
    self, JiraIssueAction, JiraIssueRead, JiraIssueReadOutcome, TrackerPersistence, TrackerService,
    TrackerWrite, TrackerWriteOutcome,
};
use gitvane_core::provider_commands::{self, ProviderIssueBrowserSource};
use providers::issue_tracker::TrackerIssueQuery;
use serde::Serialize;
use shared_errors::{Error, ErrorClass};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::provider::{
    ProviderIssueCommentOutcome, ProviderIssuePage, ProviderIssueState, ProviderIssueTransition,
    ProviderRepository,
};
use shared_types::{
    NewTrackerIssue, RepositoryEndpoint, RepositoryTrackerBinding, TrackerConnection,
    TrackerFieldUpdate, TrackerIssueListOutcome, TrackerIssueOutcome, TrackerIssuePreview,
    TrackerLinkType, TrackerProject, TrackerSource, parse_repository_endpoint,
    repository_endpoint_uri,
};

use workspace_runtime::agent_author::{ticket_task, ticket_title};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::issue_previews::{TrackerPreviewOperation, TrackerPreviewResult};
use workspace_runtime::reads::{IssuePrefixSources, ReadOperation};

use crate::GlobalArgs;
use crate::commands::account::token;
use crate::commands::git::read_text_file;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;

const UNKNOWN_SSH_HOST_WARNING: &str = "warning: no tracker binding for --ssh-host";
const KNOWN_SSH_HOSTS: &str = "hosts with bindings";
const NO_KNOWN_SSH_HOSTS: &str = "none";
const REMOTE_ENDPOINT_PREFIX: &str = "remote://";
const ENDPOINT_ROOT: &str = "/";
const TRACKER_TOKEN_ENV_MISSING: &str = "issue tracker token environment variable is unavailable";
const BINDINGS_OPERATION: &str = "issue tracker bindings";
const TRACKER_ISSUES_TABLE: &str = "issue tracker issues";
const TRACKER_ASSETS_TABLE: &str = "issue tracker assets";
const MAX_INLINE_TRACKER_ASSETS: usize = 8;
const MAX_INLINE_TRACKER_BYTES: usize = 32 * 1024;
const INLINE_ASSET_LIMIT_REACHED: &str = "inline asset limit reached";
const TRACKER_CONNECT_PARTIAL_CODE: &str = "tracker_connect_partial";
const TRACKER_CONNECT_PARTIAL_MESSAGE: &str = "Issue tracker connection requires repair";
const ISSUE_BROWSER_FAILED: &str = "could not open the issue in your browser";
const ISSUE_BROWSER_OPENED: &str = "Issue opened in browser\n";
const JIRA_ACTION_REQUIRES_REPOSITORY: &str = "Jira action requires a local repository";
const JIRA_TRANSITIONS_COMMAND: &str = "issue.jira.transitions";
const JIRA_TRANSITION_COMMAND: &str = "issue.jira.transition";
const JIRA_COMMENT_COMMAND: &str = "issue.jira.comment";
const JIRA_LINK_PR_COMMAND: &str = "issue.jira.link-pr";
const JIRA_LIST_COMMAND: &str = "issue.jira.list";
const JIRA_SHOW_COMMAND: &str = "issue.jira.show";
const JIRA_SEARCH_COMMAND: &str = "issue.jira.search";
const CLI_PREVIEW_REQUEST_ID: &str = "cli-issue-previews";
const JIRA_UPDATED: &str = "Jira issue updated\n";
const ISSUE_COMMENT_COMMAND: &str = "issue.comment";
const ISSUE_UNREAD: &str = "the issue could not be read";
const ISSUE_SET_COMMAND: &str = "issue.set";
const ISSUE_TIME_COMMAND: &str = "issue.time";
const ISSUE_LINK_COMMAND: &str = "issue.link";
const ISSUE_CREATE_COMMAND: &str = "issue.create";
const ISSUE_FILE_UNREADABLE: &str = "issue text file is unreadable";
const ISSUE_APPLIED: &str = "Issue updated\n";
const ISSUE_TRANSITION_COMMAND: &str = "issue.provider.transition";
const ISSUE_PROVIDER_COMMENT_COMMAND: &str = "issue.provider.comment";
const TRACKER_CONNECT_COMMAND: &str = "issue.tracker.connect";
const TRACKER_UPDATE_COMMAND: &str = "issue.tracker.update";
const TRACKER_FORGET_COMMAND: &str = "issue.tracker.forget-credentials";
const TRACKER_PROJECTS_FAILED: &str = "tracker projects could not be listed";
const TRACKER_EMAIL_JIRA_ONLY: &str = "only a Jira tracker has an account email";
const TRACKER_CREDENTIALS_FORGOTTEN: &str = "Issue tracker credentials removed\n";

crate::value_enum! { pub enum ProviderIssueStateArg => ProviderIssueState { Open, Closed, } }

crate::value_enum! {
    pub enum ProviderIssueTransitionArg => ProviderIssueTransition {
        Reopen,
        Close,
        CloseNotPlanned,
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum IssueCommand {
    #[command(about = "Inspect Jira Cloud issues")]
    Jira {
        #[command(subcommand)]
        command: JiraIssueCommand,
    },
    #[command(about = "Inspect issues from a connected provider")]
    Provider {
        #[command(subcommand)]
        command: ProviderIssueCommand,
    },
    #[command(about = "Manage issue tracker connections and repository bindings")]
    Tracker {
        #[command(subcommand)]
        command: TrackerCommand,
    },
    #[command(about = "Comment on a tracker issue using text from a file")]
    Comment {
        #[arg(long, value_parser = crate::parse_text, help = "Tracker connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue to comment on")]
        issue_id: String,
        #[arg(long, short = 'F', help = "File containing the comment text")]
        body_file: std::path::PathBuf,
    },
    #[command(about = "Set the state, assignee or priority of a tracker issue")]
    Set {
        #[arg(long, value_parser = crate::parse_text, help = "Tracker connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue to update")]
        issue_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "New state")]
        state: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Assignee login")]
        assignee: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "New priority")]
        priority: Option<String>,
    },
    #[command(about = "Append a work item to a tracker issue")]
    Time {
        #[arg(long, value_parser = crate::parse_text, help = "Tracker connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue to log work on")]
        issue_id: String,
        #[arg(value_parser = crate::parse_text, help = "Duration such as 1h 30m")]
        duration: String,
        #[arg(long, short = 'm', value_parser = crate::parse_text, help = "Work item text")]
        text: Option<String>,
    },
    #[command(about = "Link two tracker issues")]
    Link {
        #[arg(long, value_parser = crate::parse_text, help = "Tracker connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue the link starts from")]
        issue_id: String,
        #[arg(value_parser = TrackerLinkType::parse, help = "Link type such as depends on")]
        link: TrackerLinkType,
        #[arg(value_parser = crate::parse_text, help = "Issue the link points to")]
        target: String,
    },
    #[command(about = "Create a tracker issue")]
    Create {
        #[arg(long, value_parser = crate::parse_text, help = "Tracker connection to use")]
        connection_id: String,
        #[arg(long, short = 'p', value_parser = crate::parse_text, help = "Project key")]
        project: String,
        #[arg(long, short = 's', value_parser = crate::parse_text, help = "Issue summary")]
        summary: String,
        #[arg(long, short = 'D', help = "File containing the description")]
        description_file: Option<std::path::PathBuf>,
        #[arg(long, value_parser = crate::parse_text, help = "Priority")]
        priority: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Assignee login")]
        assignee: Option<String>,
        #[arg(long = "type", value_parser = crate::parse_text, help = "Issue type")]
        issue_type: Option<String>,
        #[arg(long = "field", value_parser = named_value, help = "List field as NAME=VALUE")]
        list_fields: Vec<(String, String)>,
        #[arg(long = "text-field", value_parser = named_value, help = "Text field as NAME=VALUE")]
        text_fields: Vec<(String, String)>,
    },
}

fn named_value(raw: &str) -> Result<(String, String), String> {
    let (name, value) = raw.split_once('=').ok_or(FIELD_SHAPE)?;
    Ok((name.to_owned(), value.to_owned()))
}

const FIELD_SHAPE: &str = "expected NAME=VALUE";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum JiraIssueCommand {
    #[command(about = "List available Jira issue transitions")]
    Transitions {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira issue to inspect")]
        issue_id: String,
    },
    #[command(about = "Transition a Jira issue")]
    Transition {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira issue to transition")]
        issue_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira transition to apply")]
        transition_id: String,
    },
    #[command(about = "Comment on a Jira issue")]
    Comment {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira issue to comment on")]
        issue_id: String,
        #[arg(value_parser = crate::parse_text, help = "Comment text")]
        body: String,
    },
    #[command(name = "link-pr", about = "Link a pull request to a Jira issue")]
    LinkPr {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira issue to link")]
        issue_id: String,
        #[arg(value_parser = crate::parse_text, help = "Pull request URL")]
        url: String,
        #[arg(value_parser = crate::parse_text, help = "Pull request title")]
        title: String,
    },
    #[command(about = "List open issues in a Jira project")]
    List {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Jira project key")]
        project_key: String,
        #[arg(long, default_value_t = 0, help = "Number of issues to skip")]
        offset: u32,
    },
    #[command(about = "Show a Jira issue")]
    Show {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira issue to show")]
        issue_id: String,
    },
    #[command(about = "Search Jira using JQL")]
    Search {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Jira Query Language expression")]
        jql: String,
        #[arg(long, default_value_t = 0, help = "Number of issues to skip")]
        offset: u32,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProviderIssueCommand {
    #[command(about = "List issues in a provider repository")]
    List {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Continuation cursor from the previous page")]
        cursor: Option<String>,
        #[arg(long, value_enum, default_value_t = ProviderIssueStateArg::Open, help = "Issue state to list")]
        state: ProviderIssueStateArg,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
    #[command(about = "Show one provider issue")]
    Show {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(help = "Issue number to show")]
        number: u64,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
    #[command(about = "Comment on an issue in a provider repository")]
    Comment {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to comment on")]
        repository: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(help = "Issue number to comment on")]
        number: u64,
        #[arg(long, short = 'F', help = "File containing the comment text")]
        body_file: std::path::PathBuf,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
    #[command(about = "Close or reopen a provider issue")]
    Transition {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to change")]
        repository: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(help = "Issue number to change")]
        number: u64,
        #[arg(value_enum, help = "Transition to apply; GitLab has no close-not-planned")]
        transition: ProviderIssueTransitionArg,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
    #[command(about = "Open a provider issue in the browser")]
    Browse {
        #[arg(value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(help = "Issue number to open")]
        number: u64,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TrackerCommand {
    #[command(about = "List configured issue tracker connections")]
    Connections,
    #[command(about = "List the projects of a connected issue tracker")]
    Projects {
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker connection to read")]
        connection_id: String,
    },
    #[command(about = "Connect an issue tracker using a token environment variable")]
    Connect {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker base URL")]
        base_url: String,
        #[arg(long, value_parser = crate::parse_text, help = "Local label for the connection")]
        label: String,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: String,
    },
    #[command(about = "Add a Jira Cloud tracker using an API token")]
    Add {
        #[arg(long, value_parser = crate::parse_text, help = "Jira connection to add")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Jira base URL")]
        base_url: String,
        #[arg(long, value_parser = crate::parse_text, help = "Local connection label")]
        label: String,
        #[arg(long, value_parser = crate::parse_text, help = "Jira account email")]
        email: String,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the Jira token")]
        token_env: String,
    },
    #[command(about = "Replace the token, account email or label of a connected issue tracker")]
    Update {
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker connection to update")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, required_unless_present_any = ["email", "token_env"], help = "New local connection label")]
        label: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "New Jira account email")]
        email: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the new token")]
        token_env: Option<String>,
    },
    #[command(
        about = "Remove credentials left behind by a tracker connection that was never saved"
    )]
    ForgetCredentials {
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker connection that was not saved")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker base URL")]
        base_url: String,
        #[arg(long, help = "The tracker is Jira Cloud instead of YouTrack")]
        jira: bool,
    },
    #[command(about = "Disconnect an issue tracker")]
    Disconnect {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
    },
    #[command(about = "List repository issue tracker bindings")]
    Bindings {
        #[arg(long, help = "Refresh provider bindings before listing")]
        refresh: bool,
    },
    #[command(about = "Set the tracker projects of this repository")]
    Bind {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, required = true, help = "Project key, repeat for several projects")]
        prefix: Vec<String>,
    },
    #[command(about = "Remove a repository issue tracker binding")]
    Unbind {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
    },
    #[command(about = "Preview an issue from a repository binding")]
    Preview {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue to inspect")]
        issue_id: String,
    },
    #[command(about = "Preview a bounded batch of repository issues")]
    Previews {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, required = true, help = "Issue keys to inspect together")]
        issue_id: Vec<String>,
    },
    #[command(about = "Preview an issue key in every tracker bound to its prefix")]
    Sources {
        #[arg(value_parser = crate::parse_text, help = "Issue key to resolve")]
        issue_id: String,
    },
    #[command(about = "Retrieve a preview asset as base64")]
    Asset {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue to inspect")]
        issue_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue attachment to read")]
        asset_id: String,
    },
    #[command(about = "List assigned open issues from a tracker project")]
    Assigned {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker project key")]
        project_key: String,
        #[arg(long, default_value_t = 0, help = "Number of entries to skip")]
        offset: u32,
    },
    #[command(about = "List open issues from a tracker project")]
    Open {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Issue tracker project key")]
        project_key: String,
        #[arg(long, default_value_t = 0, help = "Number of entries to skip")]
        offset: u32,
    },
    #[command(about = "Open a repository-bound issue tracker issue in the browser")]
    Browse {
        #[arg(value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue to open")]
        issue_id: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineTrackerAsset {
    asset_id: String,
    base64: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineTrackerAssetUnavailable {
    asset_id: String,
    reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerPreviewWithAssets {
    #[serde(flatten)]
    pub outcome: TrackerIssueOutcome,
    pub assets: Vec<InlineTrackerAsset>,
    pub unavailable_assets: Vec<InlineTrackerAssetUnavailable>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JiraIssuePage {
    issues: Vec<TrackerIssuePreview>,
    offset: u32,
    has_more: bool,
}

fn jira_page_output(
    kind: &'static str,
    issues: Vec<TrackerIssuePreview>,
    offset: u32,
    has_more: bool,
) -> Result<Output, Failure> {
    let mut text = issues.iter().map(issue_line).collect::<String>();
    if has_more
        && let Some(next_offset) = offset.checked_add(providers::jira::JIRA_PAGE_SIZE)
        && next_offset <= providers::issue_tracker::ISSUE_MAX_OFFSET
    {
        text.push_str(&format!("More issues: use --offset {next_offset}\n"));
    }
    Output::new(kind, &JiraIssuePage { issues, offset, has_more }, text)
}

pub async fn inline_preview_assets<F, Fut>(
    mut outcome: TrackerIssueOutcome,
    mut fetch: F,
) -> TrackerPreviewWithAssets
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, Error>>,
{
    let mut assets = Vec::new();
    let mut unavailable_assets = Vec::new();
    let mut total_bytes = 0;
    let mut attempted_assets = 0;
    if let TrackerIssueOutcome::Found { issue } = &mut outcome {
        let mut references = Vec::new();
        if let Some(asset) = issue.project.icon.take() {
            references.push((asset, true, 0));
        }
        for (index, assignee) in issue.assignees.iter_mut().enumerate() {
            if let Some(asset) = assignee.avatar.take() {
                references.push((asset, false, index));
            }
        }
        for (asset, project, index) in references {
            let asset_id = asset.asset_id.clone();
            if attempted_assets >= MAX_INLINE_TRACKER_ASSETS
                || total_bytes >= MAX_INLINE_TRACKER_BYTES
            {
                unavailable_assets.push(InlineTrackerAssetUnavailable {
                    asset_id,
                    reason: INLINE_ASSET_LIMIT_REACHED.to_owned(),
                });
                continue;
            }
            attempted_assets += 1;
            match fetch(asset_id.clone()).await {
                Ok(bytes) if bytes.len() <= MAX_INLINE_TRACKER_BYTES - total_bytes => {
                    total_bytes += bytes.len();
                    assets.push(InlineTrackerAsset {
                        asset_id,
                        base64: base64::Engine::encode(
                            &base64::engine::general_purpose::STANDARD,
                            bytes,
                        ),
                    });
                    if project {
                        issue.project.icon = Some(asset);
                    } else {
                        issue.assignees[index].avatar = Some(asset);
                    }
                }
                Ok(_) => unavailable_assets.push(InlineTrackerAssetUnavailable {
                    asset_id,
                    reason: INLINE_ASSET_LIMIT_REACHED.to_owned(),
                }),
                Err(error) => unavailable_assets
                    .push(InlineTrackerAssetUnavailable { asset_id, reason: error.to_string() }),
            }
        }
    }
    TrackerPreviewWithAssets { outcome, assets, unavailable_assets }
}

pub async fn asset_output<F, Fut>(
    preview: TrackerIssueOutcome,
    asset_id: String,
    fetch: F,
) -> Result<Output, Failure>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, Error>>,
{
    let issue = match preview {
        TrackerIssueOutcome::Found { issue } => issue,
        TrackerIssueOutcome::NotFound { issue_id, .. } => {
            return Err(
                Error::RecordNotFound { table: TRACKER_ISSUES_TABLE, detail: issue_id }.into()
            );
        }
        TrackerIssueOutcome::SignInRequired { connection_id, .. } => {
            return Err(Error::MissingCredential { host: connection_id, username: None }.into());
        }
        TrackerIssueOutcome::Unavailable { connection_id, reason, .. } => {
            return Err(Error::Provider {
                provider: connection_id,
                detail: format!("issue tracker preview unavailable: {reason:?}"),
            }
            .into());
        }
    };
    let registered = issue.project.icon.as_ref().is_some_and(|asset| asset.asset_id == asset_id)
        || issue.assignees.iter().any(|assignee| {
            assignee.avatar.as_ref().is_some_and(|asset| asset.asset_id == asset_id)
        });
    if !registered {
        return Err(Error::RecordNotFound { table: TRACKER_ASSETS_TABLE, detail: asset_id }.into());
    }
    let bytes = fetch(asset_id.clone()).await?;
    let base64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
    let result = InlineTrackerAsset { asset_id, base64 };
    Output::new("issue.tracker.asset", &result, format!("{}\n", result.base64))
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum ConnectOutcome {
    Connected {
        connection: TrackerConnection,
    },
    Partial {
        connection: TrackerConnection,
        credentials: &'static str,
        metadata_error: String,
        cleanup_error: Option<String>,
    },
}

fn tracker_token(token_env: &str) -> Result<String, Error> {
    std::env::var(token_env).map_err(|_| Error::MissingCredential {
        host: TRACKER_TOKEN_ENV_MISSING.to_owned(),
        username: None,
    })
}

fn tracker_connect_output(
    command: &'static str,
    persistence: TrackerPersistence,
) -> Result<Output, Failure> {
    let outcome = match persistence {
        TrackerPersistence::Connected(connection) => ConnectOutcome::Connected { connection },
        TrackerPersistence::Partial {
            connection,
            previously_configured,
            metadata_error,
            cleanup_error,
        } => ConnectOutcome::Partial {
            connection,
            credentials: if previously_configured { "saved" } else { "cleanupUncertain" },
            metadata_error: metadata_error.to_string(),
            cleanup_error: cleanup_error.map(|error| error.to_string()),
        },
    };
    let partial = matches!(&outcome, ConnectOutcome::Partial { .. });
    let output = Output::new(
        command,
        &outcome,
        format!(
            "{}\n",
            if partial { TRACKER_CONNECT_PARTIAL_MESSAGE } else { "Issue tracker connected" }
        ),
    )?;
    if partial {
        Ok(output.with_partial_failure(Failure::Remote {
            code: TRACKER_CONNECT_PARTIAL_CODE,
            class: ErrorClass::Conflict,
            message: TRACKER_CONNECT_PARTIAL_MESSAGE.to_owned(),
        }))
    } else {
        Ok(output)
    }
}

fn tracker_service() -> Result<TrackerService, Failure> {
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    Ok(TrackerService::new(store))
}

pub(crate) async fn ticket_brief(
    target: &Target,
    key: String,
) -> Result<(String, String), Failure> {
    let operation = TrackerPreviewOperation::Sources {
        repo_path: target.tracker_repository(None)?,
        issue_id: key,
    };
    let sources = prefix_sources(target).await?;
    let outcomes =
        execute_preview(&tracker_service()?, bindings(sources), operation).await?.into_sourced()?;
    let found = outcomes.iter().find_map(|outcome| match outcome {
        TrackerIssueOutcome::Found { issue } => Some(issue),
        _ => None,
    });
    let Some(issue) = found else {
        let looked: String = outcomes.iter().map(source_text).collect();
        return Err(Error::Validation { reason: format!("{ISSUE_UNREAD}\n{looked}") }.into());
    };
    let description = issue.details.as_ref().and_then(|details| details.description.as_deref());
    let text = [Some(issue.summary.as_str()), description];
    let text = text.into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    Ok((ticket_title(&issue.issue_id, &issue.summary), ticket_task(&text)))
}

async fn prefix_sources(target: &Target) -> Result<Arc<IssuePrefixSources>, Failure> {
    Ok(Arc::new(
        target.read(ReadOperation::IssuePrefixSources {}).await?.into_issue_prefix_sources()?,
    ))
}

type BindingsFuture =
    Pin<Box<dyn Future<Output = Result<Vec<RepositoryTrackerBinding>, Error>> + Send>>;

fn bindings(
    sources: Arc<IssuePrefixSources>,
) -> impl Fn(Arc<store::SqlStore>, String) -> BindingsFuture {
    move |store, repo_path| {
        let sources = Arc::clone(&sources);
        Box::pin(run_blocking(BINDINGS_OPERATION, move || {
            issue_trackers::bindings_from_sources(&store, &repo_path, &sources)
        }))
    }
}

async fn execute_preview(
    service: &TrackerService,
    bindings: impl Fn(Arc<store::SqlStore>, String) -> BindingsFuture,
    operation: TrackerPreviewOperation,
) -> Result<TrackerPreviewResult, Failure> {
    gitvane_core::issue_previews::execute(service, operation, |store, repo_path| {
        let resolved = bindings(store, repo_path);
        async move { resolved.await.map_err(Failure::from) }
    })
    .await
}

async fn looked_up_issue(
    service: &TrackerService,
    bindings: impl Fn(Arc<store::SqlStore>, String) -> BindingsFuture,
    repo_path: &str,
    connection_id: &str,
    issue_id: &str,
) -> Result<TrackerIssueOutcome, Failure> {
    let operation = TrackerPreviewOperation::Lookup {
        repo_path: repo_path.to_owned(),
        connection_id: connection_id.to_owned(),
        issue_id: issue_id.to_owned(),
        request_id: None,
    };
    Ok(execute_preview(service, bindings, operation).await?.into_preview()?)
}

fn issue_line(issue: &TrackerIssuePreview) -> String {
    let state = match &issue.state {
        Some(state) => state.name.as_str(),
        None => "state unavailable",
    };
    format!("{}  {}  {}\n", issue.issue_id, state, issue.summary)
}

fn preview_text(result: &TrackerIssueOutcome) -> String {
    match result {
        TrackerIssueOutcome::Found { issue } => issue_line(issue),
        TrackerIssueOutcome::NotFound { issue_id, .. } => format!("{issue_id}  not found\n"),
        TrackerIssueOutcome::SignInRequired { connection_id, .. } => {
            format!("{connection_id}  sign in to preview this issue\n")
        }
        TrackerIssueOutcome::Unavailable { issue_id, reason, .. } => {
            format!("{issue_id}  unavailable: {reason:?}\n")
        }
    }
}

fn source_text(result: &TrackerIssueOutcome) -> String {
    match result {
        TrackerIssueOutcome::Found { issue } => {
            format!("{}  {}", issue.connection_id, issue_line(issue))
        }
        TrackerIssueOutcome::NotFound { connection_id, issue_id } => {
            format!("{connection_id}  {issue_id}  not found\n")
        }
        TrackerIssueOutcome::SignInRequired { connection_id, .. } => {
            format!("{connection_id}  sign in to preview this issue\n")
        }
        TrackerIssueOutcome::Unavailable { connection_id, issue_id, reason } => {
            format!("{connection_id}  {issue_id}  unavailable: {reason:?}\n")
        }
    }
}

fn issue_list_text(result: &TrackerIssueListOutcome) -> String {
    match result {
        TrackerIssueListOutcome::Fresh { issues, .. } => {
            issues.iter().map(issue_line).collect::<String>()
        }
        TrackerIssueListOutcome::Stale { issues, reason, .. } => {
            let mut text = format!("Cached issues; refresh failed: {reason:?}\n");
            for issue in issues {
                text.push_str(&issue_line(issue));
            }
            text
        }
        TrackerIssueListOutcome::Unavailable { reason, .. } => {
            format!("Issues unavailable: {reason:?}\n")
        }
        TrackerIssueListOutcome::MissingMapping { .. } => {
            "No issue tracker mapping; bind this project to the repository\n".to_owned()
        }
    }
}

pub async fn run(command: IssueCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        IssueCommand::Jira { command } => run_jira(command, global).await,
        IssueCommand::Provider { command } => run_provider(command).await,
        IssueCommand::Tracker { command } => run_tracker(command, global).await,
        IssueCommand::Comment { connection_id, issue_id, body_file } => {
            let body = issue_file(&body_file)?;
            let write = TrackerWrite::Comment { issue_id, body };
            run_write(&connection_id, ISSUE_COMMENT_COMMAND, write).await
        }
        IssueCommand::Set { connection_id, issue_id, state, assignee, priority } => {
            let update = TrackerFieldUpdate { state, assignee, priority };
            let write = TrackerWrite::Fields { issue_id, update };
            run_write(&connection_id, ISSUE_SET_COMMAND, write).await
        }
        IssueCommand::Time { connection_id, issue_id, duration, text } => {
            let write = TrackerWrite::Work { issue_id, duration, text };
            run_write(&connection_id, ISSUE_TIME_COMMAND, write).await
        }
        IssueCommand::Link { connection_id, issue_id, link, target } => {
            let write = TrackerWrite::Link { issue_id, link, target };
            run_write(&connection_id, ISSUE_LINK_COMMAND, write).await
        }
        IssueCommand::Create {
            connection_id,
            project,
            summary,
            description_file,
            priority,
            assignee,
            issue_type,
            list_fields,
            text_fields,
        } => {
            let description = description_file.as_deref().map(issue_file).transpose()?;
            let write = TrackerWrite::Create(NewTrackerIssue {
                project_key: project,
                summary,
                description,
                priority,
                assignee,
                issue_type,
                list_fields,
                text_fields,
            });
            run_write(&connection_id, ISSUE_CREATE_COMMAND, write).await
        }
    }
}

fn issue_file(path: &std::path::Path) -> Result<String, Failure> {
    read_text_file(
        path,
        providers::issue_tracker::MAX_WRITE_DESCRIPTION_BYTES,
        ISSUE_FILE_UNREADABLE,
    )
}

async fn run_write(
    connection_id: &str,
    command_name: &'static str,
    write: TrackerWrite,
) -> Result<Output, Failure> {
    let service = tracker_service()?;
    interrupted::reaching(interrupted::PROVIDER);
    let outcome = issue_trackers::tracker_write_impl(&service, connection_id, write).await?;
    let text = match &outcome {
        TrackerWriteOutcome::Applied => ISSUE_APPLIED.to_owned(),
        TrackerWriteOutcome::Created { issue_id } => format!("{issue_id}\n"),
    };
    Output::new(command_name, &outcome, text)
}

pub async fn jira_action_output<F, Fut>(
    command_name: &'static str,
    action: JiraIssueAction,
    execute: F,
) -> Result<Output, Failure>
where
    F: FnOnce(JiraIssueAction) -> Fut,
    Fut: Future<Output = Result<Vec<shared_types::IssueTransition>, Error>>,
{
    let transitions = execute(action).await?;
    let text = if command_name == JIRA_TRANSITIONS_COMMAND {
        transitions
            .iter()
            .map(|transition| {
                format!("{}  {}\n", transition.id, crate::views::sanitize(&transition.name))
            })
            .collect::<String>()
    } else {
        JIRA_UPDATED.to_owned()
    };
    Output::new(command_name, &transitions, text)
}

async fn listed_projects(
    service: &TrackerService,
    connection_id: &str,
) -> Result<Vec<TrackerProject>, Error> {
    service.list_projects(connection_id).await?.map_err(|reason| Error::Validation {
        reason: format!("{TRACKER_PROJECTS_FAILED}: {reason:?}"),
    })
}

async fn run_tracker(command: TrackerCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let service = tracker_service()?;
    match command {
        TrackerCommand::Connections => {
            let connections = issue_trackers::list_connections_impl(&service).await?;
            let text = connections
                .iter()
                .map(|connection| {
                    format!(
                        "{}  {}  {}\n",
                        connection.connection_id, connection.label, connection.base_url
                    )
                })
                .collect::<String>();
            Output::new("issue.tracker.connections", &connections, text)
        }
        TrackerCommand::Projects { connection_id } => {
            let projects = listed_projects(&service, &connection_id).await?;
            let text = projects
                .iter()
                .map(|project| format!("{}  {}\n", project.key, project.name))
                .collect::<String>();
            Output::new("issue.tracker.projects", &projects, text)
        }
        TrackerCommand::Connect { connection_id, base_url, label, token_env } => {
            let token = tracker_token(&token_env)?;
            let connection = TrackerConnection {
                connection_id,
                base_url,
                label,
                source: TrackerSource::YouTrack,
            };
            let outcome = issue_trackers::connect_impl(&service, connection, token).await?;
            tracker_connect_output(TRACKER_CONNECT_COMMAND, outcome)
        }
        TrackerCommand::Add { connection_id, base_url, label, email, token_env } => {
            let token = tracker_token(&token_env)?;
            let connection =
                TrackerConnection { connection_id, base_url, label, source: TrackerSource::Jira };
            let outcome =
                issue_trackers::connect_jira_impl(&service, connection, email, token).await?;
            tracker_connect_output(TRACKER_CONNECT_COMMAND, outcome)
        }
        TrackerCommand::Update { connection_id, label, email, token_env } => {
            let mut connection =
                issue_trackers::require_connection_impl(&service, &connection_id).await?;
            if email.is_some() && connection.source != TrackerSource::Jira {
                return Err(Error::Validation { reason: TRACKER_EMAIL_JIRA_ONLY.to_owned() }.into());
            }
            if let Some(label) = label {
                connection.label = label;
            }
            let token = token_env.as_deref().map(tracker_token).transpose()?;
            let outcome =
                issue_trackers::update_connection_impl(&service, connection, email, token).await?;
            tracker_connect_output(TRACKER_UPDATE_COMMAND, outcome)
        }
        TrackerCommand::ForgetCredentials { connection_id, base_url, jira } => {
            let connection = TrackerConnection {
                label: connection_id.clone(),
                connection_id,
                base_url,
                source: if jira { TrackerSource::Jira } else { TrackerSource::YouTrack },
            };
            issue_trackers::remove_leftover_credentials_impl(&service, connection.clone()).await?;
            Output::new(
                TRACKER_FORGET_COMMAND,
                &connection,
                TRACKER_CREDENTIALS_FORGOTTEN.to_owned(),
            )
        }
        TrackerCommand::Disconnect { connection_id } => {
            let connection =
                issue_trackers::require_connection_impl(&service, &connection_id).await?;
            issue_trackers::disconnect_impl(&service, connection.clone()).await?;
            Output::new(
                "issue.tracker.disconnect",
                &connection,
                "Issue tracker disconnected\n".to_owned(),
            )
        }
        command => {
            let target = Target::open(global).await?;
            let output =
                run_repository_tracker(command, &service, &target, global.ssh_host.as_deref())
                    .await;
            Failure::settle(output, target.close().await)
        }
    }
}

fn ssh_authority(endpoint: &str) -> Result<Option<String>, Error> {
    let RepositoryEndpoint::Remote { host, port, .. } = parse_repository_endpoint(endpoint)? else {
        return Ok(None);
    };
    let root = repository_endpoint_uri(&RepositoryEndpoint::Remote {
        host,
        port,
        path: ENDPOINT_ROOT.to_owned(),
    })?;
    Ok(root
        .strip_prefix(REMOTE_ENDPOINT_PREFIX)
        .and_then(|rest| rest.strip_suffix(ENDPOINT_ROOT))
        .map(str::to_owned))
}

fn warn_unknown_ssh_host(store: &store::SqlStore, repo_path: &str) -> Result<(), Error> {
    if !is_remote_endpoint(repo_path) {
        return Ok(());
    }
    let mut known = BTreeSet::new();
    for key in store::list_bound_repository_keys(store)? {
        if is_remote_endpoint(&key) {
            known.extend(ssh_authority(&key)?);
        }
    }
    if let Some(host) = ssh_authority(repo_path)?.filter(|host| !known.contains(host)) {
        let known = if known.is_empty() {
            NO_KNOWN_SSH_HOSTS.to_owned()
        } else {
            known.into_iter().collect::<Vec<_>>().join(", ")
        };
        eprintln!("{UNKNOWN_SSH_HOST_WARNING} {host}; {KNOWN_SSH_HOSTS}: {known}");
    }
    Ok(())
}

async fn run_repository_tracker(
    command: TrackerCommand,
    service: &TrackerService,
    target: &Target,
    ssh_host: Option<&str>,
) -> Result<Output, Failure> {
    let repo_path = target.tracker_repository(ssh_host)?;
    warn_unknown_ssh_host(&service.store(), &repo_path)?;
    match command {
        TrackerCommand::Bind { connection_id, prefix } => {
            let projects = listed_projects(service, &connection_id).await?;
            issue_trackers::require_known_projects(&prefix, &projects)?;
            let binding = RepositoryTrackerBinding {
                repository_path: repo_path,
                connection_id,
                prefixes: prefix,
            };
            let saving = issue_trackers::put_binding_admitted(
                service,
                binding.clone(),
                |store, binding| async move { issue_trackers::put_binding_impl(&store, &binding) },
            );
            change_binding(service, target, saving).await?;
            Output::new("issue.tracker.bind", &binding, "Issue tracker binding saved\n".to_owned())
        }
        TrackerCommand::Unbind { connection_id } => {
            let removing = issue_trackers::remove_binding_admitted(
                service,
                repo_path,
                connection_id.clone(),
                |store, repo_path, connection_id| async move {
                    issue_trackers::remove_binding_impl(&store, &repo_path, &connection_id)
                },
            );
            change_binding(service, target, removing).await?;
            Output::new(
                "issue.tracker.unbind",
                &connection_id,
                "Issue tracker binding removed\n".to_owned(),
            )
        }
        other => run_sourced_tracker(other, service, target, repo_path).await,
    }
}

async fn change_binding(
    service: &TrackerService,
    target: &Target,
    change: impl Future<Output = Result<(), Error>>,
) -> Result<(), Failure> {
    match target {
        Target::Local(local) => {
            let session = DashboardSession::open_admitted(
                service.store(),
                local.scope(),
                local.mutation_gate(),
            )?;
            Ok(session.with_repository_lease(local.path().to_path_buf(), || change).await?)
        }
        Target::Remote(_) => Ok(change.await?),
    }
}

async fn run_sourced_tracker(
    command: TrackerCommand,
    service: &TrackerService,
    target: &Target,
    repo_path: String,
) -> Result<Output, Failure> {
    let bindings = bindings(prefix_sources(target).await?);
    let assigned = matches!(&command, TrackerCommand::Assigned { .. });
    match command {
        TrackerCommand::Bindings { refresh } => {
            let candidates = bindings(service.store(), repo_path.clone()).await?;
            if refresh {
                service.refresh_project_lists(&candidates).await?;
            }
            let result = service.verify_detected_bindings(&repo_path, candidates, !refresh).await?;
            let text = result
                .bindings
                .iter()
                .map(|binding| {
                    format!("{}  {}\n", binding.connection_id, binding.prefixes.join(", "))
                })
                .collect::<String>();
            Output::new("issue.tracker.bindings", &result, text)
        }
        TrackerCommand::Preview { connection_id, issue_id } => {
            let result =
                looked_up_issue(service, &bindings, &repo_path, &connection_id, &issue_id).await?;
            let bindings = &bindings;
            let result = inline_preview_assets(result, |asset_id| {
                let repo_path = repo_path.clone();
                let connection_id = connection_id.clone();
                let issue_id = issue_id.clone();
                async move {
                    issue_trackers::asset_admitted(
                        service,
                        repo_path,
                        connection_id,
                        issue_id,
                        asset_id,
                        bindings,
                    )
                    .await
                }
            })
            .await;
            let text = preview_text(&result.outcome);
            Output::new("issue.tracker.preview", &result, text)
        }
        TrackerCommand::Previews { connection_id, issue_id } => {
            let result = execute_preview(
                service,
                &bindings,
                TrackerPreviewOperation::Warm {
                    repo_path,
                    connection_id,
                    issue_ids: issue_id,
                    request_id: CLI_PREVIEW_REQUEST_ID.to_owned(),
                },
            )
            .await?
            .into_warmed()?;
            let text = result.iter().map(preview_text).collect::<String>();
            Output::new("issue.tracker.previews", &result, text)
        }
        TrackerCommand::Sources { issue_id } => {
            let result = execute_preview(
                service,
                &bindings,
                TrackerPreviewOperation::Sources { repo_path, issue_id },
            )
            .await?
            .into_sourced()?;
            let text = result.iter().map(source_text).collect::<String>();
            Output::new("issue.tracker.sources", &result, text)
        }
        TrackerCommand::Asset { connection_id, issue_id, asset_id } => {
            let preview =
                looked_up_issue(service, &bindings, &repo_path, &connection_id, &issue_id).await?;
            asset_output(preview, asset_id, |asset_id| async move {
                issue_trackers::asset_admitted(
                    service,
                    repo_path,
                    connection_id,
                    issue_id,
                    asset_id,
                    &bindings,
                )
                .await
            })
            .await
        }
        TrackerCommand::Assigned { connection_id, project_key, offset }
        | TrackerCommand::Open { connection_id, project_key, offset } => {
            let (command, query) = if assigned {
                ("issue.tracker.assigned", TrackerIssueQuery::Assigned)
            } else {
                ("issue.tracker.open", TrackerIssueQuery::Open)
            };
            let result = issue_trackers::list_issues_admitted(
                service,
                repo_path,
                connection_id,
                project_key,
                offset,
                query,
                &bindings,
            )
            .await?;
            Output::new(command, &result, issue_list_text(&result))
        }
        TrackerCommand::Browse { connection_id, issue_id } => {
            tracker_browse_with(
                service,
                repo_path,
                connection_id,
                issue_id,
                &bindings,
                open_issue_url,
            )
            .await
        }
        TrackerCommand::Bind { .. }
        | TrackerCommand::Unbind { .. }
        | TrackerCommand::Connections
        | TrackerCommand::Projects { .. }
        | TrackerCommand::Connect { .. }
        | TrackerCommand::Add { .. }
        | TrackerCommand::Update { .. }
        | TrackerCommand::ForgetCredentials { .. }
        | TrackerCommand::Disconnect { .. } => Err(Error::Validation {
            reason: "issue tracker command has no repository operation".to_owned(),
        }
        .into()),
    }
}

async fn run_jira(command: JiraIssueCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let (connection_id, issue_id, action, command_name) = match command {
        JiraIssueCommand::Transitions { connection_id, issue_id } => {
            (connection_id, issue_id, JiraIssueAction::Transitions, JIRA_TRANSITIONS_COMMAND)
        }
        JiraIssueCommand::Transition { connection_id, issue_id, transition_id } => (
            connection_id,
            issue_id,
            JiraIssueAction::Transition(transition_id),
            JIRA_TRANSITION_COMMAND,
        ),
        JiraIssueCommand::Comment { connection_id, issue_id, body } => {
            (connection_id, issue_id, JiraIssueAction::Comment(body), JIRA_COMMENT_COMMAND)
        }
        JiraIssueCommand::LinkPr { connection_id, issue_id, url, title } => (
            connection_id,
            issue_id,
            JiraIssueAction::RemotePrLink { url, title },
            JIRA_LINK_PR_COMMAND,
        ),
        other => return run_jira_read(other).await,
    };
    let target = Target::open(global).await?;
    let output = async {
        let repo_path = target.tracker_repository(global.ssh_host.as_deref())?;
        let bindings = bindings(prefix_sources(&target).await?);
        let service = tracker_service()?;
        warn_unknown_ssh_host(&service.store(), &repo_path)?;
        if command_name != JIRA_TRANSITIONS_COMMAND {
            interrupted::reaching(interrupted::PROVIDER);
        }
        jira_action_output(command_name, action, |action| async {
            issue_trackers::jira_action_admitted(
                &service,
                repo_path,
                connection_id,
                issue_id,
                action,
                &bindings,
            )
            .await
        })
        .await
    }
    .await;
    Failure::settle(output, target.close().await)
}

async fn run_jira_read(command: JiraIssueCommand) -> Result<Output, Failure> {
    let (connection_id, command_name, query) = jira_read_query(command)?;
    let service = tracker_service()?;
    let result = issue_trackers::jira_read_impl(&service, &connection_id, query).await?;
    jira_read_output(command_name, result)
}

fn jira_read_query(
    command: JiraIssueCommand,
) -> Result<(String, &'static str, JiraIssueRead), Failure> {
    match command {
        JiraIssueCommand::List { connection_id, project_key, offset } => {
            Ok((connection_id, JIRA_LIST_COMMAND, JiraIssueRead::List { project_key, offset }))
        }
        JiraIssueCommand::Show { connection_id, issue_id } => {
            Ok((connection_id, JIRA_SHOW_COMMAND, JiraIssueRead::Show { issue_id }))
        }
        JiraIssueCommand::Search { connection_id, jql, offset } => {
            Ok((connection_id, JIRA_SEARCH_COMMAND, JiraIssueRead::Search { jql, offset }))
        }
        _ => Err(Error::Validation { reason: JIRA_ACTION_REQUIRES_REPOSITORY.to_owned() }.into()),
    }
}

fn jira_read_output(
    command_name: &'static str,
    result: JiraIssueReadOutcome,
) -> Result<Output, Failure> {
    match result {
        JiraIssueReadOutcome::Page { issues, offset, has_more } => {
            jira_page_output(command_name, issues, offset, has_more)
        }
        JiraIssueReadOutcome::Issue(issue) => {
            Output::new(command_name, &issue, preview_text(&issue))
        }
    }
}

fn open_issue_url(url: &str) -> Result<(), Error> {
    gitvane_core::browser::open(url)
        .map_err(|_| Error::Ipc { detail: ISSUE_BROWSER_FAILED.to_owned() })
}

pub async fn tracker_browse_with<F, Fut, O>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    admitted: F,
    open: O,
) -> Result<Output, Failure>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, Error>>,
    O: FnOnce(&str) -> Result<(), Error>,
{
    issue_trackers::open_issue_admitted(
        service,
        repo_path,
        connection_id.clone(),
        issue_id.clone(),
        admitted,
        |url| open(&url),
    )
    .await?;
    Output::new(
        "issue.tracker.browse",
        &serde_json::json!({"connectionId": connection_id, "issueId": issue_id}),
        ISSUE_BROWSER_OPENED.to_owned(),
    )
}

pub async fn provider_browse_with<S, O>(
    source: &S,
    repository: ProviderRepository,
    number: u64,
    open: O,
) -> Result<Output, Failure>
where
    S: ProviderIssueBrowserSource,
    O: FnOnce(&str) -> Result<(), Error>,
{
    let url =
        provider_commands::provider_issue_browser_url_impl(source, repository.clone(), number)
            .await?;
    open(&url)?;
    Output::new(
        "issue.provider.browse",
        &serde_json::json!({
            "connectionId": repository.connection_id,
            "repository": repository.full_path,
            "number": number,
        }),
        ISSUE_BROWSER_OPENED.to_owned(),
    )
}

pub async fn provider_list_with<F, Fut>(
    repository: ProviderRepository,
    cursor: Option<String>,
    state: ProviderIssueState,
    issues: F,
) -> Result<Output, Failure>
where
    F: FnOnce(ProviderRepository, Option<String>, ProviderIssueState) -> Fut,
    Fut: Future<Output = Result<ProviderIssuePage, Error>>,
{
    let result = issues(repository, cursor, state).await?;
    let text = result
        .items
        .iter()
        .map(|issue| format!("#{}  {:?}  {}\n", issue.number, issue.state, issue.title))
        .collect::<String>();
    Output::new("issue.provider.list", &result, text)
}

async fn run_provider(command: ProviderIssueCommand) -> Result<Output, Failure> {
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    match command {
        ProviderIssueCommand::List {
            connection_id,
            repository,
            remote_id,
            cursor,
            state,
            token_env,
        } => {
            let session = provider_session(Arc::clone(&store), &connection_id, token_env).await?;
            let mapped = session
                .map_linked_with_remote_id(&repository, remote_id.as_deref())
                .await?
                .repository;
            provider_list_with(mapped, cursor, state.into(), |repository, cursor, state| {
                provider_commands::list_provider_issues_impl(&session, repository, cursor, state)
            })
            .await
        }
        ProviderIssueCommand::Show { connection_id, repository, remote_id, number, token_env } => {
            let session = provider_session(Arc::clone(&store), &connection_id, token_env).await?;
            let mapped = session
                .map_linked_with_remote_id(&repository, remote_id.as_deref())
                .await?
                .repository;
            let result = session.issue(mapped, number).await?;
            Output::new(
                "issue.provider.show",
                &result,
                format!("#{}  {}\n{}\n", result.number, result.title, result.web_url),
            )
        }
        ProviderIssueCommand::Comment {
            connection_id,
            repository,
            remote_id,
            number,
            body_file,
            token_env,
        } => {
            let session = provider_session(Arc::clone(&store), &connection_id, token_env).await?;
            let mapped = session
                .map_linked_with_remote_id(&repository, remote_id.as_deref())
                .await?
                .repository;
            let body = issue_file(&body_file)?;
            interrupted::reaching(interrupted::PROVIDER);
            let outcome = session.comment_on_issue(mapped, number, body).await?;
            let text = match &outcome {
                ProviderIssueCommentOutcome::Posted { comment } => {
                    format!("{}\n", crate::views::sanitize(&comment.body))
                }
                ProviderIssueCommentOutcome::Uncertain { detail } => {
                    format!("uncertain: {}\n", crate::views::sanitize(detail))
                }
            };
            Output::new(ISSUE_PROVIDER_COMMENT_COMMAND, &outcome, text)
        }
        ProviderIssueCommand::Transition {
            connection_id,
            repository,
            remote_id,
            number,
            transition,
            token_env,
        } => {
            let session = provider_session(store, &connection_id, token_env).await?;
            let mapped = session
                .map_linked_with_remote_id(&repository, remote_id.as_deref())
                .await?
                .repository;
            interrupted::reaching(interrupted::PROVIDER);
            let issue = session.transition_issue(mapped, number, transition.into()).await?;
            let text = format!("#{}  {}\n", issue.number, crate::views::sanitize(&issue.title));
            Output::new(ISSUE_TRANSITION_COMMAND, &issue, text)
        }
        ProviderIssueCommand::Browse {
            connection_id,
            repository,
            remote_id,
            number,
            token_env,
        } => {
            let session = provider_session(store, &connection_id, token_env).await?;
            let mapped = session
                .map_linked_with_remote_id(&repository, remote_id.as_deref())
                .await?
                .repository;
            provider_browse_with(&session, mapped, number, open_issue_url).await
        }
    }
}

pub(crate) async fn provider_session(
    store: Arc<store::SqlStore>,
    connection_id: &str,
    token_env: Option<String>,
) -> Result<gitvane_core::provider_accounts::Session, Failure> {
    let supplied = token_env
        .map(|name| token(&name, connection_id))
        .transpose()?
        .map(|secret| providers::contract::auth::ApiToken::from_secret(secret.into_bytes()))
        .transpose()?;
    Ok(gitvane_core::provider_accounts::Session::open(store, connection_id, supplied).await?)
}
