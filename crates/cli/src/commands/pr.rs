use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::cli_provider::{LinkedAccount, resolve_linked_account};
use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, list_saved_pr_inbox_filters_impl,
    upsert_saved_pr_inbox_filter_impl,
};
use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_view_matches_impl, list_saved_pr_views_impl,
    preview_saved_pr_view_matches_impl, reorder_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use providers::contract::time::SystemClock;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass};
use shared_types::pr_query::PrQuery;
use shared_types::pull_request_inbox::{
    PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxFilter, PrInboxListRequest, SavedPrInboxFilterInput,
};
use shared_types::saved_pr_view_ipc::SavedPrViewInput;
use workspace_runtime::jobs::MutationInterruption;

use crate::GlobalArgs;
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

#[derive(serde::Serialize)]
struct LinkedAccountMutation {
    #[serde(skip)]
    linked: LinkedAccount,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PrCommand {
    #[command(about = LIST_ABOUT)]
    List {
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
    #[command(about = SYNC_ABOUT)]
    Sync {
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Inspect and refresh the pull request inbox")]
    Inbox {
        #[command(subcommand)]
        command: InboxCommand,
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
    #[command(about = "Check whether a remote branch can start a pull request")]
    StartCheck {
        #[arg(long, value_parser = crate::parse_text, help = "Remote branch ref name")]
        remote_ref_name: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit expected at the remote ref")]
        expected_oid: String,
    },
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
}

impl PrCommand {
    pub fn detached(&self) -> bool {
        matches!(
            self,
            Self::Inbox { .. }
                | Self::View { .. }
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
            } | Self::View { .. }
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
    let mut deserializer = serde_json::Deserializer::from_str(payload);
    let value = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_PAYLOAD}: {error}") })?;
    deserializer
        .end()
        .map_err(|error| Error::Validation { reason: format!("{INVALID_PAYLOAD}: {error}") })?;
    Ok(value)
}

fn parse_query(query: &str) -> Result<PrQuery, Error> {
    let query: PrQuery = parse_payload(query)?;
    query.validated()?;
    Ok(query)
}

fn sql_store() -> Result<Arc<store::SqlStore>, Failure> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

fn provider_service(
    sql: &Arc<store::SqlStore>,
) -> Result<gitvane_core::provider_service::ProviderService, Failure> {
    Ok(gitvane_core::provider_service::ProviderService::new(Arc::clone(sql), Arc::clone(sql))?)
}

pub async fn run_global(command: PrCommand) -> Result<Output, Failure> {
    let sql = sql_store()?;
    match command {
        PrCommand::Inbox { command } => run_inbox(command, &sql).await,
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
    Output::new("pr.link.resolve", &result, crate::views::pr_link(&result))
}

fn unavailable_target_failure(error: &Failure) -> bool {
    matches!(error.class(), ErrorClass::NotFound | ErrorClass::Transport)
        || matches!(error, Failure::Remote { .. })
        || matches!(
            error,
            Failure::Local(
                Error::Repo { .. }
                    | Error::Git { .. }
                    | Error::Worktree { .. }
                    | Error::RemoteTransport { .. }
                    | Error::Validation { .. }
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
        InboxCommand::List { bucket, limit, provider_account_id, include_drafts, query } => {
            let service = provider_service(sql)?;
            service.restore().await?;
            let query = query.as_deref().map(parse_query).transpose()?;
            let request = PrInboxListRequest {
                bucket: bucket.into(),
                filter: PrInboxFilter { query, include_drafts },
                limit,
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
            let discovery = gitvane_core::repository_provider_links::repository_link_discovery(
                &canonical, &common,
            )?;
            let linked =
                gitvane_core::stack_journal::block_on(resolve_linked_account(&sql, discovery))?;
            Ok(LinkedAccountMutation { linked })
        })
        .await?;
    Ok(result.linked)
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
        return Output::new("pr.link.resolve", &result, crate::views::pr_link(&result));
    }
    let local = target.local()?;
    let sql = sql_store()?;
    match command {
        PrCommand::List { page, limit } => {
            let linked = linked_account(&sql, local).await?;
            let result = linked.list(&sql, page, limit).await?;
            Output::new(LIST_COMMAND, &result, crate::views::pull_request_list(&result))
        }
        PrCommand::Show { id } => {
            let linked = linked_account(&sql, local).await?;
            let result = linked.show(&sql, id).await?;
            Output::new(SHOW_COMMAND, &result, crate::views::pull_request_show(&result))
        }
        PrCommand::Sync { token } => {
            let linked = linked_account(&sql, local).await?;
            let connection = linked.connect(token.provider_token(&linked.profile)?)?;
            let sql = Arc::clone(&sql);
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(linked.sync(&sql, &connection))
                })
                .await?;
            Output::new(SYNC_COMMAND, &result, SYNC_COMPLETE.to_owned())
        }
        PrCommand::Link { command } => run_link(command, local, &sql).await,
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
        PrCommand::Inbox { .. } | PrCommand::View { .. } => {
            Err(Error::Validation { reason: ACCOUNT_REQUIRED.to_owned() }.into())
        }
    }
}

fn branch_request(
    local: &Local,
    remote_ref_name: String,
    expected_oid: String,
) -> Result<shared_types::ResolveRemoteBranchReviewRequest, Failure> {
    let repo_path = local
        .path()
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
            Output::new("pr.link.resolve", &result, crate::views::pr_link(&result))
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
    }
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
