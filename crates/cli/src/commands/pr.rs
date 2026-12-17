use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Subcommand, ValueEnum};
use gitvane_core::cli_provider::LinkedAccount;
use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, list_saved_pr_inbox_filters_impl,
    upsert_saved_pr_inbox_filter_impl,
};
use gitvane_core::pull_request_deferrals::{
    defer_pull_request, linked_pull_request_key, list_deferrals, parse_defer_minutes,
    undefer_pull_request,
};
use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_view_matches_impl, list_saved_pr_views_impl,
    preview_saved_pr_view_matches_impl, reorder_saved_pr_views_impl, search_pull_requests_impl,
    upsert_saved_pr_view_impl,
};
use gitvane_core::stack_submission::now_unix_ms;
use gitvane_core::stack_submission_session::resolve_linked_account_blocking;
use providers::contract::time::SystemClock;
use providers::contract::{
    auth::{ApiCredentialStore, ApiToken, OsApiCredentialStore},
    identity::AccountScope,
};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::SpendCaller;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass};
use shared_types::outbox::OutboxAnchorResolution;
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::provider::{ProviderMergeMethod, ProviderPullRequestAction};
use shared_types::pull_request_inbox::{
    PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxFilter, PrInboxListRequest, SavedPrInboxFilterInput,
};
use shared_types::pull_request_ipc::PrSyncSummary;
use shared_types::saved_pr_view_ipc::SavedPrViewInput;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

use crate::GlobalArgs;
use crate::commands::pr_action::{
    self, CLOSE_NAMES, DEQUEUE_NAMES, DISABLE_AUTO_MERGE_NAMES, DRAFT_NAMES,
    ENABLE_AUTO_MERGE_NAMES, ENQUEUE_NAMES, LABELS_NAMES, MERGE_NAMES, PullRequestCheckoutArgs,
    PullRequestMergeOptionsArgs, PullRequestWriteArgs, READY_NAMES, REMOVE_REVIEWERS_NAMES,
    REOPEN_NAMES, REQUEST_REVIEWERS_NAMES, RERUN_CHECKS_NAMES, RERUN_JOB_NAMES,
};
use crate::commands::pr_create::{self, PullRequestCreateArgs};
use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_COMMAND: &str = "pr.list";
const SHOW_COMMAND: &str = "pr.show";
const SYNC_COMMAND: &str = "pr.sync";
const LIST_ABOUT: &str = "List cached pull requests for this repository";
const SHOW_ABOUT: &str = "Show a cached pull request by its local id";
const SYNC_ABOUT: &str = "Refresh pull requests from the linked provider";
const SYNC_COMPLETE: &str = "pull request sync completed";
const INVALID_PAYLOAD: &str = "pull request payload is invalid";
const ACCOUNT_REQUIRED: &str = "provider account id is required";
const LINK_LOCAL_INPUT_REQUIRED: &str = "remote URL or local repository ID is required";
const REPOSITORY_PATH_INVALID: &str = "repository path is not UTF-8";
const REMOTE_LINK_READ_MISMATCH: &str = "remote repository link read returned a different result";
const REVIEW_TAB_BIND_COMPLETE: &str = "review tab repository linked\n";
const REVIEW_TAB_LOCAL_ONLY: &str = "review tab links require a local session";
const DEFER_COMMAND: &str = "pr.defer";
const UNDEFER_COMMAND: &str = "pr.undefer";
const DEFERRED_COMMAND: &str = "pr.deferred";
const UNDEFER_COMPLETE: &str = "pull request deferral removed\n";
const BROWSE_COMMAND: &str = "pr.browse";
const START_COMMAND: &str = "pr.start";
const BROWSER_OPEN_FAILED: &str = "could not open the pull request in your browser";
const BROWSE_COMPLETE: &str = "pull request opened in browser\n";
const START_COMPLETE: &str = "pull request start page opened in browser\n";
const SNAPSHOT_COMMAND_MISMATCH: &str = "pull request snapshot command did not match its handler";
const BROWSER_COMMAND_MISMATCH: &str = "pull request browser command did not match its handler";
const BROWSER_STARTUP_WINDOW: Duration = Duration::from_millis(500);
const BROWSER_STARTUP_POLL: Duration = Duration::from_millis(10);
#[cfg(target_os = "macos")]
const BROWSER_LAUNCHER: &str = "open";
#[cfg(not(target_os = "macos"))]
const BROWSER_LAUNCHER: &str = "xdg-open";

#[derive(Clone, serde::Serialize)]
struct ReviewTabLinkMutation {
    #[serde(skip)]
    outcome: store::RepositoryProviderLinkOutcome,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PrCommand {
    #[command(about = LIST_ABOUT)]
    List {
        #[arg(long, value_enum, help = "Pull request state to list")]
        state: Option<PrStateArg>,
        #[arg(help = "Zero-based page of cached pull requests", long, default_value_t = 0)]
        page: u32,
        #[arg(help = "Maximum pull requests in one page", long, default_value_t = shared_types::MAX_PULL_REQUEST_PAGE_SIZE)]
        limit: u32,
    },
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = "Local pull request ID to show", value_parser = crate::parse_text)]
        id: String,
    },
    #[command(about = "Open a pull request in the system browser")]
    Browse {
        #[arg(value_parser = crate::parse_text, help = "Provider connection ID")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Provider remote repository ID")]
        remote_id: String,
        #[arg(help = "Pull request number")]
        number: u64,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = SYNC_ABOUT)]
    Sync {
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Inspect and manage the offline pull request snapshot cache")]
    Cache {
        #[command(subcommand)]
        command: PrCacheCommand,
    },
    #[command(about = "Inspect and refresh the pull request inbox")]
    Inbox {
        #[command(subcommand)]
        command: InboxCommand,
    },
    #[command(about = "Search cached pull requests across repositories with a query")]
    Search {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to search, default all")]
        provider_account_id: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Search query to apply")]
        query: String,
    },
    #[command(about = "Manage saved pull request views")]
    View {
        #[command(subcommand)]
        command: ViewCommand,
    },
    #[command(about = "Resolve repository and remote branch provider links")]
    Link {
        #[command(subcommand)]
        command: LinkCommand,
    },
    #[command(about = "Link issues to a pull request locally")]
    Issue {
        #[command(subcommand)]
        command: crate::commands::pr_issue::PrIssueCommand,
    },
    #[command(about = "List queued review outbox entries of the repository")]
    OutboxList,
    #[command(about = "Send queued review outbox entries of the repository")]
    OutboxFlush,
    #[command(about = "Requeue one review outbox entry")]
    OutboxRetry {
        #[arg(help = "Pull request record id of the entry")]
        pull_request_id: String,
        #[arg(help = "Idempotency key of the entry")]
        idempotency_key: String,
    },
    #[command(about = "Discard one review outbox entry")]
    OutboxDiscard {
        #[arg(help = "Pull request record id of the entry")]
        pull_request_id: String,
        #[arg(help = "Idempotency key of the entry")]
        idempotency_key: String,
    },
    #[command(about = "Re-anchor or send as general one outdated-anchor outbox entry")]
    OutboxResolve {
        #[arg(help = "Pull request record id of the entry")]
        pull_request_id: String,
        #[arg(help = "Idempotency key of the entry")]
        idempotency_key: String,
        #[arg(value_enum, help = "How to resolve the outdated anchor")]
        resolution: OutboxResolutionArg,
    },
    #[command(about = "Open a local review thread on a pull request")]
    ThreadOpen {
        #[arg(help = "Pull request number")]
        number: u64,
        #[arg(long, help = "File path of the thread anchor")]
        path: String,
        #[arg(long, help = "Line of the thread anchor")]
        line: u64,
        #[arg(long, help = "Comment body")]
        body: String,
    },
    #[command(about = "Post a local review thread to the provider as a pull request comment")]
    ThreadPostBack {
        #[arg(help = "Pull request number")]
        number: u64,
        #[arg(help = "Local thread id")]
        local_id: String,
    },
    #[command(about = "Create a pull request after a preview and confirmation")]
    Create {
        #[command(flatten)]
        args: PullRequestCreateArgs,
    },
    #[command(about = "Check whether a remote branch can start a pull request")]
    StartCheck {
        #[arg(long, value_parser = crate::parse_text, help = "Remote branch ref name")]
        remote_ref_name: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit expected at the remote ref")]
        expected_oid: String,
    },
    #[command(about = "Merge a pull request after a preview and confirmation")]
    Merge {
        #[arg(long, value_enum, help = "Merge method")]
        method: MergeMethodArg,
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Show the provider merge mode, allowed methods and auto-merge state")]
    MergeOptions {
        #[command(flatten)]
        read: PullRequestMergeOptionsArgs,
    },
    #[command(about = "Enable auto-merge after a preview and confirmation")]
    EnableAutoMerge {
        #[arg(
            long,
            value_enum,
            help = "Merge method; required when no merge queue applies, omit when the merge queue picks it"
        )]
        method: Option<MergeMethodArg>,
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Disable auto-merge after a preview and confirmation")]
    DisableAutoMerge {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Add a pull request to the merge queue after a preview and confirmation")]
    Enqueue {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(
        about = "Remove a pull request from the merge queue after a preview and confirmation"
    )]
    Dequeue {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Close a pull request after a preview and confirmation")]
    Close {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Reopen a pull request after a preview and confirmation")]
    Reopen {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Mark a draft pull request ready after a preview and confirmation")]
    Ready {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Convert an open pull request to draft after a preview and confirmation")]
    Draft {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Rerun failed checks after a preview and confirmation")]
    RerunChecks {
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Rerun one CI job after a preview and confirmation")]
    RerunJob {
        #[arg(value_parser = crate::parse_text, help = "Provider job id")]
        job_id: String,
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Request reviewers after a preview and confirmation")]
    RequestReviewers {
        #[arg(long = "reviewer", required = true, value_parser = crate::parse_text, help = "Reviewer login")]
        reviewers: Vec<String>,
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(
        about = "Remove requested reviewers, including yourself, after a preview and confirmation"
    )]
    RemoveReviewers {
        #[arg(long = "reviewer", required = true, value_parser = crate::parse_text, help = "Reviewer login")]
        reviewers: Vec<String>,
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Replace pull request labels after a preview and confirmation")]
    Labels {
        #[arg(long = "label", value_parser = crate::parse_text, help = "Label name; none clears all labels")]
        labels: Vec<String>,
        #[command(flatten)]
        write: PullRequestWriteArgs,
    },
    #[command(about = "Check out a pull request head as a local branch")]
    Checkout {
        #[command(flatten)]
        args: PullRequestCheckoutArgs,
    },
    #[command(
        about = "Hide a pull request from the inbox for a duration such as 90m, 12h, 3d or 1w"
    )]
    Defer {
        #[arg(help = "Pull request number")]
        number: u64,
        #[arg(value_parser = crate::parse_text, help = "How long to hide it, for example 3d")]
        duration: String,
    },
    #[command(about = "Show a deferred pull request in the inbox again")]
    Undefer {
        #[arg(help = "Pull request number")]
        number: u64,
    },
    #[command(about = "List deferred pull requests")]
    Deferred,
    #[command(about = "Open the pull request start page in the system browser")]
    Start {
        #[arg(long, value_parser = crate::parse_text, help = "Remote branch ref name")]
        remote_ref_name: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit expected at the remote ref")]
        expected_oid: String,
        #[command(flatten)]
        token: TokenArgs,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PrCacheCommand {
    #[command(about = "Show the snapshot manifest of one or every cached pull request")]
    Ls {
        #[arg(help = "Pull request number; omit to list every cached pull request")]
        number: Option<u64>,
    },
    #[command(about = "Pin a pull request snapshot for offline review")]
    Pin {
        #[arg(help = "Pull request number")]
        number: u64,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Unpin a pull request snapshot so budget enforcement may evict it")]
    Unpin {
        #[arg(help = "Pull request number")]
        number: u64,
    },
    #[command(about = "Evict one unpinned snapshot, or enforce the offline budget when omitted")]
    Evict {
        #[arg(help = "Pull request number; omit to enforce the offline budget")]
        number: Option<u64>,
    },
    #[command(about = "Refresh one pull request snapshot, or every pinned snapshot when omitted")]
    Sync {
        #[arg(help = "Pull request number; omit to refresh every pinned snapshot")]
        number: Option<u64>,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Show the bytes held by one snapshot, or by every cached snapshot")]
    Usage {
        #[arg(help = "Pull request number; omit for the total")]
        number: Option<u64>,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum, PartialEq, Eq)]
pub enum OutboxResolutionArg {
    ReAnchor,
    SendAsGeneral,
}

impl From<OutboxResolutionArg> for OutboxAnchorResolution {
    fn from(value: OutboxResolutionArg) -> Self {
        match value {
            OutboxResolutionArg::ReAnchor => Self::ReAnchor,
            OutboxResolutionArg::SendAsGeneral => Self::SendAsGeneral,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum, PartialEq, Eq)]
pub enum PrStateArg {
    Open,
    Merged,
    Closed,
    Locked,
}

impl From<PrStateArg> for PrQueryState {
    fn from(value: PrStateArg) -> Self {
        match value {
            PrStateArg::Open => Self::Open,
            PrStateArg::Merged => Self::Merged,
            PrStateArg::Closed => Self::Closed,
            PrStateArg::Locked => Self::Locked,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InboxCommand {
    #[command(about = "Reconcile pull request inbox state")]
    Sweep {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: Option<String>,
    },
    #[command(about = "Poll a provider pull request inbox")]
    Poll {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: Option<String>,
    },
    #[command(about = "List pull requests in the inbox")]
    List {
        #[arg(long, value_enum, default_value_t = InboxBucketArg::Authored, help = "Pull request inbox bucket to list")]
        bucket: InboxBucketArg,
        #[arg(long, value_enum, default_value_t = PrStateArg::Open, help = "Pull request state to list")]
        state: PrStateArg,
        #[arg(long, default_value_t = PR_INBOX_LIST_LIMIT, help = "Maximum number of entries to return")]
        limit: u32,
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: Option<String>,
        #[arg(long, help = "Include draft pull requests")]
        include_drafts: bool,
        #[arg(long, value_parser = crate::parse_text, help = "Search query to apply")]
        query: Option<String>,
    },
    #[command(about = "Manage saved pull request filters")]
    Filter {
        #[command(subcommand)]
        command: InboxFilterCommand,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum, PartialEq, Eq)]
pub enum InboxBucketArg {
    Authored,
    ReviewRequested,
}

impl From<InboxBucketArg> for PrInboxBucket {
    fn from(value: InboxBucketArg) -> Self {
        match value {
            InboxBucketArg::Authored => Self::Authored,
            InboxBucketArg::ReviewRequested => Self::ReviewRequested,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InboxFilterCommand {
    #[command(about = "List saved pull request filters")]
    List,
    #[command(about = "Create or update a pull request filter")]
    Upsert {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
    },
    #[command(about = "Delete a saved pull request filter")]
    Delete {
        #[arg(long, value_parser = crate::parse_text, help = "Saved inbox filter to change")]
        filter_id: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ViewCommand {
    #[command(about = "List saved pull request views")]
    List {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: String,
    },
    #[command(about = "Create or update a pull request view")]
    Upsert {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
    },
    #[command(about = "Delete a saved pull request view")]
    Delete {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Saved pull request view to change")]
        view_id: String,
    },
    #[command(about = "Reorder saved pull request views")]
    Reorder {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: String,
        #[arg(long, value_parser = crate::parse_text, required = true, help = "View ID in the requested order")]
        ordered_id: Vec<String>,
    },
    #[command(about = "Preview a pull request view")]
    Preview {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Search query to apply")]
        query: String,
    },
    #[command(about = "List pull requests matching a view")]
    Matches {
        #[arg(long, value_parser = crate::parse_text, help = "Provider account to use")]
        provider_account_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Search query to apply")]
        query: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LinkCommand {
    #[command(about = "Resolve a pull request link")]
    Resolve,
    #[command(about = "Resolve a local repository link")]
    Local {
        #[arg(long, value_parser = crate::parse_text, conflicts_with = "local_repository_id", help = "Remote URL to resolve")]
        remote_url: Option<String>,
        #[arg(long, value_parser = crate::parse_text, conflicts_with = "remote_url", help = "Local repository record to resolve")]
        local_repository_id: Option<String>,
    },
    #[command(about = "Resolve a remote branch link")]
    Branch {
        #[arg(long, value_parser = crate::parse_text, help = "Remote branch ref name")]
        remote_ref_name: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit expected at the remote ref")]
        expected_oid: String,
    },
    #[command(about = "Link a local repository to a review tab provider repository")]
    Bind {
        #[arg(value_parser = crate::parse_path, help = "Local repository directory")]
        repo_path: PathBuf,
        #[arg(value_parser = crate::parse_text, help = "Provider connection ID")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Provider remote repository ID")]
        remote_id: String,
    },
    #[command(about = "Resolve a review tab provider repository to an admitted local repository")]
    ReviewTab {
        #[arg(value_parser = crate::parse_text, help = "Provider connection ID")]
        connection_id: String,
        #[arg(value_parser = crate::parse_text, help = "Provider remote repository ID")]
        remote_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum MergeMethodArg {
    Merge,
    Squash,
    Rebase,
}

impl From<MergeMethodArg> for ProviderMergeMethod {
    fn from(method: MergeMethodArg) -> Self {
        match method {
            MergeMethodArg::Merge => Self::Merge,
            MergeMethodArg::Squash => Self::Squash,
            MergeMethodArg::Rebase => Self::Rebase,
        }
    }
}

impl PrCommand {
    pub fn detached(&self) -> bool {
        matches!(
            self,
            Self::Browse { .. }
                | Self::Deferred
                | Self::Issue { .. }
                | Self::Inbox { .. }
                | Self::Search { .. }
                | Self::View { .. }
                | Self::Link { command: LinkCommand::Bind { .. } | LinkCommand::ReviewTab { .. } }
                | Self::Link {
                    command: LinkCommand::Local { remote_url: Some(_), local_repository_id: None }
                        | LinkCommand::Local { remote_url: None, local_repository_id: Some(_) },
                }
        )
    }

    pub fn needs_mcp_account_scope(&self) -> bool {
        matches!(
            self,
            Self::Inbox {
                command: InboxCommand::Sweep { .. }
                    | InboxCommand::Poll { .. }
                    | InboxCommand::List { .. }
            } | Self::Search { .. }
                | Self::View { .. }
        )
    }

    pub fn enforce_mcp_account_scope(&mut self, granted_id: &str) -> Result<(), Error> {
        let selected = match self {
            Self::Inbox {
                command:
                    InboxCommand::Sweep { provider_account_id }
                    | InboxCommand::Poll { provider_account_id }
                    | InboxCommand::List { provider_account_id, .. },
            } => {
                if provider_account_id.is_none() {
                    *provider_account_id = Some(granted_id.to_owned());
                }
                provider_account_id.as_deref()
            }
            Self::Search { provider_account_id, .. } => {
                if provider_account_id.is_none() {
                    *provider_account_id = Some(granted_id.to_owned());
                }
                provider_account_id.as_deref()
            }
            Self::View { command } => Some(
                match command {
                    ViewCommand::List { provider_account_id }
                    | ViewCommand::Upsert { provider_account_id, .. }
                    | ViewCommand::Delete { provider_account_id, .. }
                    | ViewCommand::Reorder { provider_account_id, .. }
                    | ViewCommand::Preview { provider_account_id, .. }
                    | ViewCommand::Matches { provider_account_id, .. } => provider_account_id,
                }
                .as_str(),
            ),
            _ => None,
        };
        if selected.is_some_and(|id| id != granted_id) {
            return Err(Error::ProviderRepositoryNotAdmitted { repository: granted_id.to_owned() });
        }
        Ok(())
    }
}

fn parse_payload<T: DeserializeOwned>(payload: &str) -> Result<T, Error> {
    crate::commands::json_payload::parse(payload, INVALID_PAYLOAD, None)
}

fn parse_query(query: &str) -> Result<PrQuery, Error> {
    let query: PrQuery = parse_payload(query)?;
    query.validated()?;
    Ok(query)
}

pub(crate) fn sql_store() -> Result<Arc<store::SqlStore>, Failure> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

pub(crate) fn provider_service(
    sql: &Arc<store::SqlStore>,
) -> Result<gitvane_core::provider_service::ProviderService, Error> {
    gitvane_core::provider_service::ProviderService::new(
        Arc::clone(sql),
        Arc::clone(sql),
        SpendCaller::Cli,
    )
}

struct ScopedCredentialStore {
    scope_id: String,
    token: TokenArgs,
}

impl ApiCredentialStore for ScopedCredentialStore {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken, Error> {
        if scope.id() != self.scope_id {
            return OsApiCredentialStore.load(scope);
        }
        match self.token.provider_token_for_origin(&scope.instance().web_origin().canonical()) {
            Ok(Some(token)) => Ok(token),
            Ok(None) => Err(Error::MissingCredential {
                host: scope.instance().web_origin().host().to_owned(),
                username: None,
            }),
            Err(Failure::Local(error)) => Err(error),
            Err(failure) => Err(Error::Ipc { detail: failure.message() }),
        }
    }

    fn save(&self, scope: &AccountScope, token: &ApiToken) -> Result<(), Error> {
        OsApiCredentialStore.save(scope, token)
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<(), Error> {
        OsApiCredentialStore.disconnect(scope)
    }
}

fn provider_service_with_token(
    sql: &Arc<store::SqlStore>,
    token: &TokenArgs,
    connection_id: &str,
) -> Result<gitvane_core::provider_service::ProviderService, Failure> {
    if !token.selected() {
        return Ok(provider_service(sql)?);
    }
    Ok(gitvane_core::provider_service::ProviderService::deferred_with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        Arc::new(ScopedCredentialStore {
            scope_id: connection_id.to_owned(),
            token: token.clone(),
        }),
        Arc::new(OsOAuthCredentialStore),
        Arc::new(gitvane_core::provider_adapter::SystemProviderTransportFactory),
        SpendCaller::Cli,
    )?)
}

struct SelectedRepository {
    path: PathBuf,
    common: PathBuf,
}

async fn selected_repository(global: &GlobalArgs) -> Result<SelectedRepository, Failure> {
    let target = Target::open(global).await?;
    let local = target.local()?;
    let selected = SelectedRepository {
        path: local.path().to_path_buf(),
        common: local.admission()?.common().to_path_buf(),
    };
    target.close().await?;
    Ok(selected)
}

async fn selected_review_tab_repository(
    global: &GlobalArgs,
    mcp: bool,
) -> Result<Option<SelectedRepository>, Failure> {
    if !mcp && global.repo.is_none() {
        return Ok(None);
    }
    Ok(Some(selected_repository(global).await?))
}

fn review_tab_identity(
    sql: &store::SqlStore,
    connection_id: &str,
) -> Result<gitvane_core::review_drafts::ConnectedAccountIdentity, Failure> {
    let profile =
        store::get_provider_profile(sql, connection_id)?.ok_or_else(|| Error::Validation {
            reason: gitvane_core::provider_service::PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned(),
        })?;
    let scope = gitvane_core::provider_commands::profile_scope(&profile)?;
    Ok(gitvane_core::provider_adapter::scope_identity(&scope)?)
}

pub async fn run_global(
    command: PrCommand,
    global: &GlobalArgs,
    mcp: bool,
) -> Result<Output, Failure> {
    if let PrCommand::Link { command: LinkCommand::Bind { repo_path, connection_id, remote_id } } =
        &command
    {
        if global.remote.is_some() {
            return Err(Error::Validation { reason: REVIEW_TAB_LOCAL_ONLY.to_owned() }.into());
        }
        let selected = if mcp { Some(selected_repository(global).await?) } else { None };
        if let Some(selected) = &selected {
            let requested =
                git_engine::repository_identity(repo_path.to_str().ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() }
                })?)?;
            if requested != selected.common {
                return Err(Error::RepositoryNotInSession { path: Some(repo_path.clone()) }.into());
            }
        }
        let sql = sql_store()?;
        let identity = review_tab_identity(&sql, connection_id)?;
        let local = Local::open(
            repo_path.clone(),
            repo_path.clone(),
            repo_path.clone(),
            false,
            false,
            None,
        )?;
        return bind_review_tab_repository(
            &sql,
            &local,
            &identity,
            connection_id,
            remote_id,
            selected.as_ref().map(|selected| selected.common.as_path()),
        )
        .await;
    }
    if let PrCommand::Link { command: LinkCommand::ReviewTab { connection_id, remote_id } } =
        &command
    {
        if global.remote.is_some() {
            return Err(Error::Validation { reason: REVIEW_TAB_LOCAL_ONLY.to_owned() }.into());
        }
        let selected = selected_review_tab_repository(global, mcp).await?;
        let sql = sql_store()?;
        let identity = review_tab_identity(&sql, connection_id)?;
        return resolve_review_tab_repository_scoped(
            &sql,
            &identity,
            connection_id,
            remote_id,
            selected.as_ref(),
        )
        .await;
    }
    let sql = sql_store()?;
    match command {
        browse @ PrCommand::Browse { .. } => {
            let PrCommand::Browse { connection_id, token, .. } = &browse else {
                return Err(
                    Error::Validation { reason: BROWSER_COMMAND_MISMATCH.to_owned() }.into()
                );
            };
            let service = provider_service_with_token(&sql, token, connection_id)?;
            if token.selected() {
                service.restore_with_personal_access(connection_id).await?;
            } else {
                service.restore().await?;
            }
            browse_command_with_source(browse, &service, open_browser_url).await
        }
        PrCommand::Deferred => {
            let deferrals = list_deferrals(&sql).await?;
            Output::new(DEFERRED_COMMAND, &deferrals, crate::views::pr_deferred(&deferrals))
        }
        PrCommand::Inbox { command } => run_inbox(command, &sql).await,
        PrCommand::Issue { command } => crate::commands::pr_issue::run(command, &sql).await,
        PrCommand::Search { provider_account_id, query } => {
            let matches =
                search_pull_requests_impl(&sql, provider_account_id, parse_query(&query)?).await?;
            Output::new("pr.search", &matches, crate::views::pr_saved_view_matches(&matches))
        }
        PrCommand::View { command } => run_view(command, &sql).await,
        PrCommand::Link {
            command: LinkCommand::Local { remote_url: Some(remote_url), local_repository_id: None },
        } => run_reverse_link(&sql, &remote_url).await,
        PrCommand::Link {
            command: LinkCommand::Local { remote_url: None, local_repository_id: Some(id) },
        } => run_local_repository_id(&sql, &id).await,
        _ => Err(Error::Validation { reason: ACCOUNT_REQUIRED.to_owned() }.into()),
    }
}

async fn run_local_repository_id(sql: &store::SqlStore, id: &str) -> Result<Output, Failure> {
    let result =
        gitvane_core::repository_provider_links::resolve_local_repository_id(sql, id).await?;
    Output::new("pr.link.local", &result, crate::views::pr_local_repository(&result))
}

fn unavailable_link() -> Result<Output, Failure> {
    let result = shared_types::ForwardRepositoryLinkOutcome {
        resolution: shared_types::ForwardRepositoryLinkResolution::Unavailable,
        unrecognized_remotes: Vec::new(),
        unconnected_hosts: Vec::new(),
    };
    forward_link_output(&result)
}

pub fn forward_link_output(
    result: &shared_types::ForwardRepositoryLinkOutcome,
) -> Result<Output, Failure> {
    let output = Output::new("pr.link.resolve", result, crate::views::pr_link(result))?;
    if matches!(
        &result.resolution,
        shared_types::ForwardRepositoryLinkResolution::Superseded { .. }
    ) {
        Ok(output.with_exit_class(ErrorClass::Unavailable))
    } else {
        Ok(output)
    }
}

pub fn unavailable_target_failure(error: &Failure) -> bool {
    matches!(
        super::insights::insight_failure(error),
        Some(
            shared_errors::InsightUnavailability::Repository
                | shared_errors::InsightUnavailability::RemoteSession
        )
    )
}

pub async fn run_resolve(global: &GlobalArgs) -> Result<Output, Failure> {
    let target = match Target::open(global).await {
        Ok(target) => target,
        Err(error) if unavailable_target_failure(&error) => return unavailable_link(),
        Err(error) => return Err(error),
    };
    let result = run(PrCommand::Link { command: LinkCommand::Resolve }, &target).await;
    match Failure::settle(result, target.close().await) {
        Ok(output) => Ok(output),
        Err(error) if unavailable_target_failure(&error) => unavailable_link(),
        Err(error) => Err(error),
    }
}

async fn run_inbox(command: InboxCommand, sql: &Arc<store::SqlStore>) -> Result<Output, Failure> {
    use gitvane_core::pull_request_inbox as inbox;

    match command {
        InboxCommand::Sweep { provider_account_id } => {
            let service = provider_service(sql)?;
            service.restore().await?;
            let summary = inbox::sweep_pull_request_inbox_service_scoped(
                &service,
                sql,
                &Default::default(),
                provider_account_id.as_deref(),
                &SystemClock,
            )
            .await?;
            Output::new("pr.inbox.sweep", &summary, "pull request inbox swept\n".to_owned())
        }
        InboxCommand::Poll { provider_account_id } => {
            let service = provider_service(sql)?;
            service.restore().await?;
            let outcome = inbox::poll_pull_request_inbox_service_scoped(
                &service,
                sql,
                &Default::default(),
                provider_account_id.as_deref(),
                &CliInboxSink,
                &SystemClock,
            )
            .await?;
            Output::new("pr.inbox.poll", &outcome, "pull request inbox polled\n".to_owned())
        }
        InboxCommand::List { bucket, state, limit, provider_account_id, include_drafts, query } => {
            let service = provider_service(sql)?;
            service.restore().await?;
            let query = query.as_deref().map(parse_query).transpose()?;
            let request = PrInboxListRequest {
                bucket: bucket.into(),
                state: state.into(),
                filter: PrInboxFilter { query, include_drafts },
                limit,
                provider_account_id: None,
                connection_id: None,
            };
            let page = inbox::list_pull_request_inbox_service_scoped(
                &service,
                sql,
                provider_account_id.as_deref(),
                request,
                &SystemClock,
            )
            .await?;
            Output::new("pr.inbox.list", &page, crate::views::pr_inbox(&page))
        }
        InboxCommand::Filter { command } => match command {
            InboxFilterCommand::List => {
                let page = list_saved_pr_inbox_filters_impl(sql).await?;
                Output::new("pr.inbox.filter.list", &page, crate::views::pr_inbox_filters(&page))
            }
            InboxFilterCommand::Upsert { payload } => {
                let input: SavedPrInboxFilterInput = parse_payload(&payload)?;
                let filter = upsert_saved_pr_inbox_filter_impl(sql, input, &SystemClock).await?;
                let text = format!(
                    "{}  {}\n",
                    crate::views::sanitize(&filter.id),
                    crate::views::sanitize(&filter.name),
                );
                Output::new("pr.inbox.filter.upsert", &filter, text)
            }
            InboxFilterCommand::Delete { filter_id } => {
                delete_saved_pr_inbox_filter_impl(sql, filter_id.clone()).await?;
                Output::new(
                    "pr.inbox.filter.delete",
                    &filter_id,
                    "inbox filter deleted\n".to_owned(),
                )
            }
        },
    }
}

struct CliInboxSink;

impl gitvane_core::pull_request_inbox::PrInboxChangeSink for CliInboxSink {
    fn inbox_changed(
        &self,
        _event: shared_types::pull_request_inbox::PrInboxChangedEvent,
    ) -> Result<(), Error> {
        Ok(())
    }
}

async fn run_view(command: ViewCommand, sql: &store::SqlStore) -> Result<Output, Failure> {
    match command {
        ViewCommand::List { provider_account_id } => {
            let page = list_saved_pr_views_impl(sql, provider_account_id, &SystemClock).await?;
            Output::new("pr.view.list", &page, crate::views::pr_saved_views(&page))
        }
        ViewCommand::Upsert { provider_account_id, payload } => {
            let input: SavedPrViewInput = parse_payload(&payload)?;
            let view =
                upsert_saved_pr_view_impl(sql, provider_account_id, input, &SystemClock).await?;
            let text = format!(
                "{}  {}\n",
                crate::views::sanitize(&view.id),
                crate::views::sanitize(&view.name),
            );
            Output::new("pr.view.upsert", &view, text)
        }
        ViewCommand::Delete { provider_account_id, view_id } => {
            delete_saved_pr_view_impl(sql, provider_account_id, view_id.clone()).await?;
            Output::new("pr.view.delete", &view_id, "saved view deleted\n".to_owned())
        }
        ViewCommand::Reorder { provider_account_id, ordered_id } => {
            reorder_saved_pr_views_impl(sql, provider_account_id, ordered_id.clone(), &SystemClock)
                .await?;
            Output::new("pr.view.reorder", &ordered_id, "saved views reordered\n".to_owned())
        }
        ViewCommand::Preview { provider_account_id, query } => {
            let preview =
                preview_saved_pr_view_matches_impl(sql, provider_account_id, parse_query(&query)?)
                    .await?;
            Output::new("pr.view.preview", &preview, format!("{} matches\n", preview.matched))
        }
        ViewCommand::Matches { provider_account_id, query } => {
            let matches =
                list_saved_pr_view_matches_impl(sql, provider_account_id, parse_query(&query)?)
                    .await?;
            Output::new("pr.view.matches", &matches, crate::views::pr_saved_view_matches(&matches))
        }
    }
}

pub async fn linked_account(
    sql: &Arc<store::SqlStore>,
    local: &Local,
) -> Result<LinkedAccount, Failure> {
    let common = local.admission()?.common().to_path_buf();
    let sql = Arc::clone(sql);
    let result = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            resolve_linked_account_blocking(&sql, &canonical, &common)
        })
        .await?;
    Ok(result.linked)
}

fn cache_operation(command: &PrCacheCommand) -> (PullRequestSnapshotOperation, TokenArgs) {
    match command {
        PrCacheCommand::Pin { number, token } => {
            (PullRequestSnapshotOperation::Pin { number: *number }, token.clone())
        }
        PrCacheCommand::Unpin { number } => {
            (PullRequestSnapshotOperation::Unpin { number: *number }, TokenArgs::default())
        }
        PrCacheCommand::Ls { number: Some(number) } => {
            (PullRequestSnapshotOperation::Read { number: *number }, TokenArgs::default())
        }
        PrCacheCommand::Ls { number: None } => {
            (PullRequestSnapshotOperation::List, TokenArgs::default())
        }
        PrCacheCommand::Sync { number, token } => {
            (PullRequestSnapshotOperation::Sync { number: *number }, token.clone())
        }
        PrCacheCommand::Evict { number } => {
            (PullRequestSnapshotOperation::Evict { number: *number }, TokenArgs::default())
        }
        PrCacheCommand::Usage { number } => {
            (PullRequestSnapshotOperation::Usage { number: *number }, TokenArgs::default())
        }
    }
}

fn snapshot_operation(command: &PrCommand) -> Option<(PullRequestSnapshotOperation, TokenArgs)> {
    match command {
        PrCommand::Cache { command } => Some(cache_operation(command)),
        PrCommand::OutboxRetry { pull_request_id, idempotency_key } => Some((
            PullRequestSnapshotOperation::OutboxRetry {
                pull_request_id: pull_request_id.clone(),
                idempotency_key: idempotency_key.clone(),
            },
            TokenArgs::default(),
        )),
        PrCommand::OutboxDiscard { pull_request_id, idempotency_key } => Some((
            PullRequestSnapshotOperation::OutboxDiscard {
                pull_request_id: pull_request_id.clone(),
                idempotency_key: idempotency_key.clone(),
            },
            TokenArgs::default(),
        )),
        PrCommand::OutboxResolve { pull_request_id, idempotency_key, resolution } => Some((
            PullRequestSnapshotOperation::OutboxResolve {
                pull_request_id: pull_request_id.clone(),
                idempotency_key: idempotency_key.clone(),
                resolution: (*resolution).into(),
            },
            TokenArgs::default(),
        )),
        PrCommand::OutboxList => {
            Some((PullRequestSnapshotOperation::OutboxList, TokenArgs::default()))
        }
        PrCommand::OutboxFlush => {
            Some((PullRequestSnapshotOperation::OutboxFlush, TokenArgs::default()))
        }
        PrCommand::ThreadOpen { number, path, line, body } => Some((
            PullRequestSnapshotOperation::ThreadOpen {
                number: *number,
                path: path.clone(),
                line: *line,
                body: body.clone(),
            },
            TokenArgs::default(),
        )),
        PrCommand::ThreadPostBack { number, local_id } => Some((
            PullRequestSnapshotOperation::ThreadPostBack {
                number: *number,
                local_id: local_id.clone(),
            },
            TokenArgs::default(),
        )),
        _ => None,
    }
}

pub async fn run(command: PrCommand, target: &Target) -> Result<Output, Failure> {
    if matches!(&command, PrCommand::Link { command: LinkCommand::Resolve })
        && matches!(target, Target::Remote(_))
    {
        let remotes = match target.read(ReadOperation::Remotes {}).await? {
            ReadResult::Remotes(remotes) => remotes,
            _ => {
                return Err(
                    Error::Validation { reason: REMOTE_LINK_READ_MISMATCH.to_owned() }.into()
                );
            }
        };
        let sql = sql_store()?;
        let result =
            gitvane_core::repository_provider_links::resolve_remote_forward_link(&sql, &remotes)
                .await?;
        return forward_link_output(&result);
    }
    if matches!(target, Target::Remote(_))
        && let Some((operation, token)) = snapshot_operation(&command)
    {
        return crate::commands::pr_snapshot::operate_remote(target, operation, &token).await;
    }
    let local = target.local()?;
    let sql = sql_store()?;
    match command {
        PrCommand::List { state, page, limit } => {
            let linked = linked_account(&sql, local).await?;
            let result = linked.list(&sql, state.map(Into::into), page, limit).await?;
            Output::new(LIST_COMMAND, &result, crate::views::pull_request_list(&result))
        }
        PrCommand::Defer { number, duration } => {
            let minutes = parse_defer_minutes(&duration)?;
            let linked = linked_account(&sql, local).await?;
            let key = linked_pull_request_key(&linked, &sql, number).await?;
            let deferral = defer_pull_request(&sql, &key, now_unix_ms()?, minutes).await?;
            Output::new(
                DEFER_COMMAND,
                &deferral,
                crate::views::pr_deferred(std::slice::from_ref(&deferral)),
            )
        }
        PrCommand::Undefer { number } => {
            let linked = linked_account(&sql, local).await?;
            let key = linked_pull_request_key(&linked, &sql, number).await?;
            undefer_pull_request(&sql, &key).await?;
            Output::new(UNDEFER_COMMAND, &key, UNDEFER_COMPLETE.to_owned())
        }
        PrCommand::Show { id } => {
            let linked = linked_account(&sql, local).await?;
            let result = linked.show(&sql, id).await?;
            Output::new(SHOW_COMMAND, &result, crate::views::pull_request_show(&result))
        }
        PrCommand::Sync { token } => {
            let linked = linked_account(&sql, local).await?;
            let connection =
                linked.connect(token.provider_token(&linked.profile)?, SpendCaller::Cli)?;
            let sql = Arc::clone(&sql);
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(linked.sync(&sql, &connection))
                })
                .await?;
            let mut text = SYNC_COMPLETE.to_owned();
            if let PrSyncSummary::Synced { skipped, .. } = &result.summary
                && *skipped > 0
            {
                text.push('\n');
                text.push_str(&crate::views::pr_sync_skipped(*skipped));
            }
            if let Some(stale) = &result.stale_remote_url {
                text.push('\n');
                text.push_str(&crate::views::pr_stale_remote_url(stale));
            }
            Output::new(SYNC_COMMAND, &result, text)
        }
        PrCommand::Link { command } => run_link(command, local, &sql).await,
        PrCommand::Merge { method, write } => {
            let action = ProviderPullRequestAction::Merge { method: method.into() };
            pr_action::run_action(local, &sql, write, action, MERGE_NAMES).await
        }
        PrCommand::MergeOptions { read } => pr_action::run_merge_options(local, &sql, read).await,
        PrCommand::EnableAutoMerge { method, write } => {
            let action = ProviderPullRequestAction::EnableAutoMerge {
                method: method.map(ProviderMergeMethod::from),
            };
            pr_action::run_action(local, &sql, write, action, ENABLE_AUTO_MERGE_NAMES).await
        }
        PrCommand::DisableAutoMerge { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::DisableAutoMerge,
                DISABLE_AUTO_MERGE_NAMES,
            )
            .await
        }
        PrCommand::Enqueue { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::Enqueue,
                ENQUEUE_NAMES,
            )
            .await
        }
        PrCommand::Dequeue { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::Dequeue,
                DEQUEUE_NAMES,
            )
            .await
        }
        PrCommand::Close { write } => {
            pr_action::run_action(local, &sql, write, ProviderPullRequestAction::Close, CLOSE_NAMES)
                .await
        }
        PrCommand::Reopen { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::Reopen,
                REOPEN_NAMES,
            )
            .await
        }
        PrCommand::Ready { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::MarkReady,
                READY_NAMES,
            )
            .await
        }
        PrCommand::Draft { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::ConvertToDraft,
                DRAFT_NAMES,
            )
            .await
        }
        PrCommand::RerunChecks { write } => {
            pr_action::run_action(
                local,
                &sql,
                write,
                ProviderPullRequestAction::RerunFailedChecks,
                RERUN_CHECKS_NAMES,
            )
            .await
        }
        PrCommand::RerunJob { job_id, write } => {
            let action = ProviderPullRequestAction::RerunJob { job_id };
            pr_action::run_action(local, &sql, write, action, RERUN_JOB_NAMES).await
        }
        PrCommand::RequestReviewers { reviewers, write } => {
            let action = ProviderPullRequestAction::RequestReviewers { reviewers };
            pr_action::run_action(local, &sql, write, action, REQUEST_REVIEWERS_NAMES).await
        }
        PrCommand::RemoveReviewers { reviewers, write } => {
            let action = ProviderPullRequestAction::RemoveReviewers { reviewers };
            pr_action::run_action(local, &sql, write, action, REMOVE_REVIEWERS_NAMES).await
        }
        PrCommand::Labels { labels, write } => {
            let action = ProviderPullRequestAction::SetLabels { labels };
            pr_action::run_action(local, &sql, write, action, LABELS_NAMES).await
        }
        PrCommand::Checkout { args } => pr_action::run_checkout(target, local, &sql, args).await,
        PrCommand::Create { args } => pr_create::run(target, local, &sql, args).await,
        PrCommand::StartCheck { remote_ref_name, expected_oid } => {
            let service = provider_service(&sql)?;
            service.restore().await?;
            let admission = local.admission()?;
            gitvane_core::repository_provider_links::check_start_pull_request_for_local(
                &sql,
                &service,
                admission.common(),
                branch_request(local, remote_ref_name, expected_oid)?,
            )
            .await?;
            Output::new("pr.start-check", &true, "pull request can be started\n".to_owned())
        }
        start @ PrCommand::Start { .. } => {
            let PrCommand::Start { token, .. } = &start else {
                return Err(
                    Error::Validation { reason: BROWSER_COMMAND_MISMATCH.to_owned() }.into()
                );
            };
            let service = if token.selected() {
                let linked = linked_account(&sql, local).await?;
                let connection_id = &linked.profile.account.connection_id;
                let service = provider_service_with_token(&sql, token, connection_id)?;
                service.restore_with_personal_access(connection_id).await?;
                service
            } else {
                let service = provider_service(&sql)?;
                service.restore().await?;
                service
            };
            let admission = local.admission()?;
            let source = gitvane_core::repository_provider_links::LocalRemoteBranchReviewSource {
                store: &sql,
                provider: &service,
                canonical_git_dir: admission.common(),
            };
            start_command_with_source(start, local.path(), &source, open_browser_url).await
        }
        PrCommand::Browse { .. }
        | PrCommand::Issue { .. }
        | PrCommand::Inbox { .. }
        | PrCommand::Search { .. }
        | PrCommand::View { .. } => {
            Err(Error::Validation { reason: ACCOUNT_REQUIRED.to_owned() }.into())
        }
        snapshot => {
            let Some((operation, token)) = snapshot_operation(&snapshot) else {
                return Err(
                    Error::Validation { reason: SNAPSHOT_COMMAND_MISMATCH.to_owned() }.into()
                );
            };
            crate::commands::pr_snapshot::operate_local(local, &sql, operation, &token).await
        }
    }
}

fn open_browser_url(url: &str) -> Result<(), Failure> {
    open_browser_url_with_launcher(url, BROWSER_LAUNCHER)
}

pub fn open_browser_url_with_launcher(url: &str, launcher: &str) -> Result<(), Failure> {
    let mut child = std::process::Command::new(launcher)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| Error::Ipc { detail: BROWSER_OPEN_FAILED.to_owned() })?;
    let deadline = Instant::now() + BROWSER_STARTUP_WINDOW;
    await_browser_startup(&mut child, deadline)
}

pub fn await_browser_startup(
    child: &mut std::process::Child,
    deadline: Instant,
) -> Result<(), Failure> {
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        if remaining.is_zero() {
            return Ok(());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) | Err(_) => {
                return Err(Error::Ipc { detail: BROWSER_OPEN_FAILED.to_owned() }.into());
            }
            Ok(None) => std::thread::sleep(remaining.min(BROWSER_STARTUP_POLL)),
        }
    }
}

pub async fn browse_command_with_source<S, F>(
    command: PrCommand,
    source: &S,
    open: F,
) -> Result<Output, Failure>
where
    S: gitvane_core::provider_commands::ProviderCommandSource,
    F: FnOnce(&str) -> Result<(), Failure>,
{
    let PrCommand::Browse { connection_id, remote_id, number, .. } = command else {
        return Err(Error::Validation { reason: BROWSER_COMMAND_MISMATCH.to_owned() }.into());
    };
    browse_with_source(source, connection_id, remote_id, number, open).await
}

pub async fn start_command_with_source<S, F>(
    command: PrCommand,
    repo_path: &Path,
    source: &S,
    open: F,
) -> Result<Output, Failure>
where
    S: gitvane_core::repository_provider_links::PullRequestStartSource<Error>
        + gitvane_core::repository_provider_links::RemoteBranchReviewSource<Error>,
    F: FnOnce(&str) -> Result<(), Failure>,
{
    let PrCommand::Start { remote_ref_name, expected_oid, .. } = command else {
        return Err(Error::Validation { reason: BROWSER_COMMAND_MISMATCH.to_owned() }.into());
    };
    start_with_source(source, branch_request_path(repo_path, remote_ref_name, expected_oid)?, open)
        .await
}

pub async fn browse_with_source<S, F>(
    source: &S,
    connection_id: String,
    remote_id: String,
    number: u64,
    open: F,
) -> Result<Output, Failure>
where
    S: gitvane_core::provider_commands::ProviderCommandSource,
    F: FnOnce(&str) -> Result<(), Failure>,
{
    let url = gitvane_core::provider_commands::change_request_browser_url_impl(
        source,
        connection_id,
        remote_id,
        number,
    )
    .await?;
    open(&url)?;
    Output::new(BROWSE_COMMAND, &true, BROWSE_COMPLETE.to_owned())
}

pub async fn start_with_source<S, F>(
    source: &S,
    request: shared_types::ResolveRemoteBranchReviewRequest,
    open: F,
) -> Result<Output, Failure>
where
    S: gitvane_core::repository_provider_links::PullRequestStartSource<Error>
        + gitvane_core::repository_provider_links::RemoteBranchReviewSource<Error>,
    F: FnOnce(&str) -> Result<(), Failure>,
{
    let first = source.snapshot(request.repo_path.clone(), request.remote_ref_name.clone()).await?;
    let url = gitvane_core::repository_provider_links::start_pull_request_url_impl(
        source, request, first,
    )
    .await?;
    open(&url)?;
    Output::new(START_COMMAND, &true, START_COMPLETE.to_owned())
}

fn branch_request(
    local: &Local,
    remote_ref_name: String,
    expected_oid: String,
) -> Result<shared_types::ResolveRemoteBranchReviewRequest, Failure> {
    branch_request_path(local.path(), remote_ref_name, expected_oid)
}

fn branch_request_path(
    repo_path: &Path,
    remote_ref_name: String,
    expected_oid: String,
) -> Result<shared_types::ResolveRemoteBranchReviewRequest, Failure> {
    let repo_path = repo_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() })?;
    Ok(shared_types::ResolveRemoteBranchReviewRequest {
        repo_path: repo_path.to_owned(),
        remote_ref_name,
        expected_oid,
    })
}

async fn run_link(
    command: LinkCommand,
    local: &Local,
    sql: &Arc<store::SqlStore>,
) -> Result<Output, Failure> {
    match command {
        LinkCommand::Resolve => {
            let result = resolve_local_forward_link(local, sql).await?;
            forward_link_output(&result)
        }
        LinkCommand::Local { remote_url: Some(remote_url), local_repository_id: None } => {
            run_reverse_link(sql, &remote_url).await
        }
        LinkCommand::Local { remote_url: None, local_repository_id: Some(id) } => {
            run_local_repository_id(sql, &id).await
        }
        LinkCommand::Local { .. } => {
            Err(Error::Validation { reason: LINK_LOCAL_INPUT_REQUIRED.to_owned() }.into())
        }
        LinkCommand::Branch { remote_ref_name, expected_oid } => {
            let service = provider_service(sql)?;
            service.restore().await?;
            let admission = local.admission()?;
            let result =
                gitvane_core::repository_provider_links::resolve_remote_branch_review_for_local(
                    sql,
                    &service,
                    admission.common(),
                    branch_request(local, remote_ref_name, expected_oid)?,
                )
                .await?;
            Output::new("pr.link.branch", &result, crate::views::pr_branch_review(&result))
        }
        LinkCommand::Bind { .. } | LinkCommand::ReviewTab { .. } => {
            Err(Error::Validation { reason: ACCOUNT_REQUIRED.to_owned() }.into())
        }
    }
}

pub async fn bind_review_tab_repository(
    sql: &Arc<store::SqlStore>,
    local: &Local,
    identity: &gitvane_core::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    admitted_common: Option<&Path>,
) -> Result<Output, Failure> {
    let common = local.admission()?.common().to_path_buf();
    let sql = Arc::clone(sql);
    let identity = gitvane_core::review_drafts::ConnectedAccountIdentity {
        provider_kind: identity.provider_kind,
        deployment: identity.deployment,
        host: identity.host.clone(),
        origin: identity.origin.clone(),
        remote_account_id: identity.remote_account_id.clone(),
    };
    let connection_id = connection_id.to_owned();
    let remote_id = remote_id.to_owned();
    let admitted_common = admitted_common.map(Path::to_path_buf);
    local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            let repository_identity =
                git_engine::repository_identity(canonical.to_str().ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() }
                })?)?;
            if repository_identity != common {
                return Err(Error::Validation {
                    reason: gitvane_core::repository_provider_links::REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED
                        .to_owned(),
                });
            }
            let discovery = gitvane_core::repository_provider_links::repository_link_discovery(
                &canonical,
                &repository_identity,
            )?;
            match admitted_common.as_deref() {
                Some(common) => gitvane_core::stack_journal::block_on(
                    gitvane_core::repository_provider_links::link_review_tab_repository_admitted(
                        &sql,
                        &identity,
                        &connection_id,
                        &remote_id,
                        discovery,
                        common,
                    ),
                ),
                None => gitvane_core::stack_journal::block_on(
                    gitvane_core::repository_provider_links::link_review_tab_repository_impl(
                        &sql,
                        &identity,
                        &connection_id,
                        &remote_id,
                        discovery,
                    ),
                ),
            }
        })
        .await?;
    Output::new("pr.link.bind", &true, REVIEW_TAB_BIND_COMPLETE.to_owned())
}

struct ReviewTabAdmission {
    scope: Arc<RepositoryScope>,
    store: Arc<store::SqlStore>,
    selected_common: Option<PathBuf>,
}

impl gitvane_core::repository_provider_links::ReviewTabRepositoryAdmission for ReviewTabAdmission {
    fn candidate_git_dirs(&self) -> Result<Option<Vec<String>>, Error> {
        match self.selected_common.as_deref() {
            Some(path) => Ok(Some(vec![
                path.to_str()
                    .ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_INVALID.to_owned(),
                    })?
                    .to_owned(),
            ])),
            None => Ok(None),
        }
    }

    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, Error> {
        match self.scope.admitted_worktree_for_common_directory(git_dir) {
            Ok(path) => Ok(Some(
                path.to_str()
                    .ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_INVALID.to_owned(),
                    })?
                    .to_owned(),
            )),
            Err(error) => Err(error),
        }
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        '_,
        gitvane_core::repository_provider_links::RepositoryLinkDiscovery,
        Error,
    > {
        Box::pin(async move {
            let admission = self.scope.admit(Path::new(&repo_path))?;
            gitvane_core::repository_provider_links::checked_admitted_repository_link_discovery(
                &self.scope,
                &admission,
                Path::new(&git_dir),
            )
        })
    }

    fn discover_for_relink(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        '_,
        gitvane_core::repository_provider_links::RepositoryLinkDiscovery,
        Error,
    > {
        Box::pin(async move {
            gitvane_core::repository_provider_links::checked_relink_repository_link_discovery(
                &self.scope,
                Path::new(&repo_path),
                Path::new(&git_dir),
            )
        })
    }

    fn persist<'a>(
        &'a self,
        _store: &'a store::SqlStore,
        repository: store::RepositoryRecord,
        provider_repository: store::ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: gitvane_core::repository_provider_links::ProviderEndpoint,
        updated_at: i64,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        'a,
        store::RepositoryProviderLinkOutcome,
        Error,
    > {
        Box::pin(async move {
            if self.selected_common.is_some()
                && expected_link
                    .as_ref()
                    .is_some_and(|link| link.local_repository_id != repository.id)
            {
                return Err(Error::RepositoryNotInSession { path: None });
            }
            let path = self.scope.admitted_worktree_for_common_directory(Path::new(
                repository.canonical_git_dir.as_str(),
            ))?;
            let local = Local::open(path.clone(), path.clone(), path, false, false, None)
                .map_err(failure_to_error)?;
            let store = Arc::clone(&self.store);
            let scope = Arc::clone(&self.scope);
            let selected_common = self.selected_common.clone();
            let outcome = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
                    context.checkpoint()?;
                    let identity =
                        git_engine::repository_identity(canonical.to_str().ok_or_else(|| {
                            Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() }
                        })?)?;
                    if identity.to_str() != Some(repository.canonical_git_dir.as_str()) {
                        return Err(Error::Validation {
                            reason: gitvane_core::repository_provider_links::REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED
                                .to_owned(),
                        });
                    }
                    let outcome = gitvane_core::stack_journal::block_on(
                        gitvane_core::repository_provider_links::persist_review_tab_link(
                            &store,
                            &ReviewTabAdmission {
                                scope,
                                store: Arc::clone(&store),
                                selected_common,
                            },
                            repository,
                            provider_repository,
                            expected_link,
                            &endpoint,
                            updated_at,
                        ),
                    )?;
                    Ok(ReviewTabLinkMutation { outcome })
                })
                .await
                .map_err(failure_to_error)?;
            Ok(outcome.outcome)
        })
    }
}

fn failure_to_error(failure: Failure) -> Error {
    match failure {
        Failure::Local(error) => error,
        other => Error::Ipc { detail: other.message() },
    }
}

pub async fn resolve_review_tab_repository(
    sql: &Arc<store::SqlStore>,
    identity: &gitvane_core::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    selected: Option<&Path>,
) -> Result<Output, Failure> {
    let selected = selected
        .map(|path| -> Result<SelectedRepository, Failure> {
            Ok(SelectedRepository {
                path: path.to_path_buf(),
                common: git_engine::repository_identity(path.to_str().ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() }
                })?)?,
            })
        })
        .transpose()?;
    resolve_review_tab_repository_scoped(sql, identity, connection_id, remote_id, selected.as_ref())
        .await
}

async fn resolve_review_tab_repository_scoped(
    sql: &Arc<store::SqlStore>,
    identity: &gitvane_core::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    selected: Option<&SelectedRepository>,
) -> Result<Output, Failure> {
    let scope = Arc::new(RepositoryScope::default());
    let mut stale_paths = Vec::new();
    let mut warnings = Vec::new();
    if let Some(selected) = selected {
        scope.grant_repository_identity(
            repository_identity_from_directory(&selected.path)?,
            &selected.path,
            GrantSource::HostConfiguration,
        )?;
    } else {
        let grants = store::load_authorized_repositories(sql, store::DurableGrantee::Gui)?;
        for grant in grants.grants {
            let restored =
                workspace_runtime::operational_repository::restore_repository_grant_with_store(
                    sql,
                    &scope,
                    &grant.identity,
                    Path::new(&grant.canonical_path),
                )?;
            if restored == workspace_runtime::repository_scope::RestoredGrant::IdentityMismatch {
                warnings.push(format!(
                    "repository grant identity changed at {}; run gv repo grant regrant {}",
                    grant.canonical_path, grant.canonical_path
                ));
                stale_paths.push(grant.canonical_path);
            }
        }
    }
    let resolution = gitvane_core::repository_provider_links::resolve_review_tab_repository_impl(
        sql,
        identity,
        connection_id,
        remote_id,
        ReviewTabAdmission {
            scope: Arc::clone(&scope),
            store: Arc::clone(sql),
            selected_common: selected.map(|selected| selected.common.clone()),
        },
    )
    .await;
    let (local_repository_id, canonical_git_dir, recoveries) = match resolution {
        Ok(resolved) => resolved,
        Err(error) => {
            let error = match error {
                Error::RepositoryNotInSession { path: Some(git_dir) } => {
                    let mut changed = None;
                    for stale_path in &stale_paths {
                        match git_engine::repository_identity(stale_path) {
                            Ok(candidate) if candidate == git_dir => {
                                changed = Some(PathBuf::from(stale_path));
                                break;
                            }
                            Ok(_) => {}
                            Err(cause) => {
                                warnings.push(format!(
                                    "could not inspect stale repository at {stale_path}: {cause}"
                                ));
                            }
                        }
                    }
                    match changed {
                        Some(path) => Error::RepositoryIdentityChanged { path },
                        None => Error::RepositoryNotInSession { path: Some(git_dir) },
                    }
                }
                other => other,
            };
            return Err(match warnings.is_empty() {
                true => error.into(),
                false => Failure::LocalWithWarning {
                    error: Box::new(error),
                    warning: warnings.join("\n"),
                },
            });
        }
    };
    let path = scope.admitted_worktree_for_common_directory(Path::new(&canonical_git_dir))?;
    let repo_path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() })?;
    let result = shared_types::ReviewTabRepositoryResolution {
        local_repository_id: local_repository_id.as_str().to_owned(),
        repo_path: repo_path.to_owned(),
        grant_recovery_count: recoveries.len(),
    };
    Output::new("pr.link.review-tab", &result, crate::views::pr_review_tab(&result))
        .map(|output| output.with_warning((!warnings.is_empty()).then(|| warnings.join("\n"))))
}

pub async fn resolve_local_forward_link(
    local: &Local,
    sql: &Arc<store::SqlStore>,
) -> Result<shared_types::ForwardRepositoryLinkOutcome, Failure> {
    let common = local.admission()?.common().to_path_buf();
    let sql = Arc::clone(sql);
    local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            gitvane_core::stack_journal::block_on(
                gitvane_core::repository_provider_links::resolve_forward_link_for_local(
                    &sql, &canonical, &common,
                ),
            )
        })
        .await
}

async fn run_reverse_link(sql: &store::SqlStore, remote_url: &str) -> Result<Output, Failure> {
    let result = gitvane_core::repository_provider_links::resolve_reverse_link_for_remote_url(
        sql, remote_url,
    )
    .await?;
    Output::new("pr.link.local", &result, crate::views::pr_reverse_link(&result))
}
