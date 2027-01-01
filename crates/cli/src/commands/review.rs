use crate::interrupted;
use crate::repo_error;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use gitvane_core::cli_provider::require_draft_for_checkout_impl;
use gitvane_core::review_drafts::follow_recorded_head;
use providers::contract::time::SystemClock;
use providers::transport::SpendCaller;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass, LocalReviewRefusal};
use shared_types::review_draft_ipc::{
    SaveReviewDraftRequest, SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use shared_types::{
    LocalPullRequestRecord, LocalPullRequestState, LocalRepositoryIdentity, LocalReviewThread,
    LocalReviewThreadListOutcome,
};
use workspace_runtime::agent_author::{PullRequestRef, runs_behind_pull_request};
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::local_review_quality::{self, LocalReviewSnapshotRead};
use workspace_runtime::local_review_threads::ReviewThreads;

use crate::GlobalArgs;
use crate::commands::pr::linked_account;
use crate::commands::review_analysis::{self, AnalysisCommand};
use crate::commands::review_auto::{self, AutoCommand};
use crate::commands::review_lifecycle::{self, DraftLifecycleCommand};
use crate::commands::review_mark::{self, ReviewMarkCommand};
use crate::commands::review_provider::{
    self, ProviderReviewCommand, confirmation_token, require_confirmation,
};
use crate::commands::transport::TokenArgs;
use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{REPOSITORY_PATH_NOT_UTF8, Target};
use crate::views;

const DRAFT_COMMAND: &str = "review.draft";
const SUBMIT_COMMAND: &str = "review.submit";
const DRAFT_ABOUT: &str = "Save a review draft from a JSON payload";
const SUBMIT_ABOUT: &str = "List the comments of a saved review draft, then send it with --confirm";
const SUBMIT_PREVIEW_COMMAND: &str = "review.submit-preview";
const ON_FILE_HELP: &str =
    "Stale comment to send on its file, with the quoted old lines; repeat for each";
const CONFIRM_HELP: &str = "Confirmation token from the preview";
const CREATE_COMMAND: &str = "review.create";
const LIST_COMMAND: &str = "review.list";
const SHOW_COMMAND: &str = "review.show";
const COMMENT_COMMAND: &str = "review.comment";
const CREATE_ABOUT: &str = "Create a local review from two Git revisions";
const LIST_ABOUT: &str = "List local reviews";
const SHOW_ABOUT: &str = "Show a local review and its threads";
const COMMENT_ABOUT: &str = "Add a comment to a local review";
const RUNS_ABOUT: &str = "List the agent runs that made a pull request head";
const RUNS_COMMAND: &str = "review.runs";
const MCP_COMMENT_AUTHOR: &str = "MCP client";
const REVIEW_REF_TABLE: &str = "local reviews";
const REVIEW_TIME_OPERATION: &str = "local_review_comment_time";
const ID_HELP: &str = "Identifier of the local review";
const TITLE_HELP: &str = "Title of the new local review";
const BASE_HELP: &str = "Base revision the review compares against";
const HEAD_HELP: &str = "Head revision under review";
const REVISION_HELP: &str = "Review revision oid the comment expects";
const THREAD_HELP: &str = "Identifier of the thread to create or reply to";
const COMMENT_ID_HELP: &str = "Identifier of the new comment";
const BODY_HELP: &str = "Text of the comment";
const FILE_HELP: &str = "File to anchor a new thread to; requires --line";
const LINE_HELP: &str = "Line to anchor a new thread to; requires --file";
const OLD_HELP: &str = "Anchor the new thread to the old side of the diff";
const LOCAL_ABOUT: &str = "Manage local review quality gates";
const AUTO_ABOUT: &str = "Manage automatic reviews of pull requests";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ListedDraftComment {
    id: String,
    path: String,
    line: i32,
    text: String,
    stale: bool,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DraftListing {
    revision: String,
    verdict: String,
    body: String,
    comments: Vec<ListedDraftComment>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SubmitPreview {
    request: SubmitReviewDraftRequest,
    #[serde(flatten)]
    listing: DraftListing,
    confirmation_token: String,
}

async fn draft_listing(
    sql: &store::SqlStore,
    common: &Path,
    draft_id: &str,
) -> Result<DraftListing, Error> {
    follow_recorded_head(sql, &SystemClock, draft_id).await?;
    let draft = require_draft_for_checkout_impl(sql, common, draft_id).await?;
    let comments = sql.list_draft_comments(draft.id.clone()).await?;
    let revision = store::review_draft_revision(&draft, &comments)?;
    let comments = comments
        .into_iter()
        .map(|stored| ListedDraftComment {
            id: stored.comment.id.as_str().to_owned(),
            path: stored.comment.path.as_str().to_owned(),
            line: stored.comment.line_start,
            text: stored.comment.body,
            stale: stored.anchor_state == store::AnchorState::Stale,
        })
        .collect();
    let verdict = draft.verdict.as_str().to_owned();
    Ok(DraftListing { revision, verdict, body: draft.body, comments })
}

fn push_listed(text: &mut String, head: &str, body: &str) {
    let mut lines = body.lines().map(views::sanitize);
    match lines.next() {
        Some(first) => text.push_str(&format!("{head}\t{first}\n")),
        None => text.push_str(&format!("{head}\n")),
    }
    for line in lines {
        text.push_str(&format!("\t{line}\n"));
    }
}

fn submit_preview(
    request: SubmitReviewDraftRequest,
    listing: DraftListing,
    confirmation_token: String,
) -> Result<Output, Failure> {
    let mut text = format!("#{}\nverdict\t{}\n", request.number, listing.verdict);
    push_listed(&mut text, "summary", &listing.body);
    for comment in &listing.comments {
        let mut head = format!("{}:{}", views::sanitize(&comment.path), comment.line);
        if comment.stale {
            head.push_str(&format!(" stale ({})", views::sanitize(&comment.id)));
        }
        push_listed(&mut text, &head, &comment.text);
    }
    text.push_str(&format!("confirm\t{confirmation_token}\n"));
    let preview = SubmitPreview { request, listing, confirmation_token };
    Output::new(SUBMIT_PREVIEW_COMMAND, &preview, text)
}

pub fn submit_review_output(result: SubmitReviewDraftReceipt) -> Result<Output, Failure> {
    if result.confirmed {
        Output::new(SUBMIT_COMMAND, &result, copy::REVIEW_SUBMITTED.to_owned())
    } else {
        Ok(Output::new(SUBMIT_COMMAND, &result, copy::REVIEW_UNCONFIRMED_LINE.to_owned())?
            .with_exit_class(ErrorClass::Conflict))
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalReviewRecord {
    id: String,
    title: String,
    state: &'static str,
    base_oid: String,
    head_oid: String,
    revision: u64,
    revision_oid: String,
}

impl From<LocalPullRequestRecord> for LocalReviewRecord {
    fn from(value: LocalPullRequestRecord) -> Self {
        Self {
            id: value.id.as_str().to_owned(),
            title: value.title,
            state: match value.state {
                LocalPullRequestState::Open => "open",
                LocalPullRequestState::Closed => "merged",
            },
            base_oid: value.base_oid.as_str().to_owned(),
            head_oid: value.head_oid.as_str().to_owned(),
            revision: value.revision,
            revision_oid: value.revision_oid.as_str().to_owned(),
        }
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalReviewDetail {
    #[serde(flatten)]
    record: LocalReviewRecord,
    threads: Vec<LocalReviewThread>,
    #[serde(flatten)]
    runs: AgentRuns,
}

#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentRuns {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    agent_runs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unreadable_agent_runs: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_runs_unavailable: Option<String>,
}

impl AgentRuns {
    pub(super) async fn of_checkout(
        sql: &store::SqlStore,
        start: &Path,
        honor_environment: bool,
        pull_request: PullRequestRef,
    ) -> Self {
        let read = async {
            let root = engine_git::discover_repository_root(start, honor_environment)?;
            let path = root
                .to_str()
                .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
            Self::behind(sql, path, pull_request).await
        };
        match read.await {
            Ok(runs) => runs,
            Err(error) => {
                Self { agent_runs_unavailable: Some(error.to_string()), ..Self::default() }
            }
        }
    }

    pub(super) async fn behind(
        sql: &store::SqlStore,
        repository_path: &str,
        pull_request: PullRequestRef,
    ) -> Result<Self, Error> {
        let found =
            runs_behind_pull_request(sql, repository_path.to_owned(), pull_request, None).await?;
        Ok(match found {
            Some(found) => Self {
                agent_runs: found.runs.iter().map(|run| run.run_id.to_hex()).collect(),
                unreadable_agent_runs: (found.unreadable > 0).then_some(found.unreadable),
                agent_runs_unavailable: None,
            },
            None => Self::default(),
        })
    }

    pub(super) fn lines(&self) -> impl Iterator<Item = String> {
        let unreadable = self
            .unreadable_agent_runs
            .map(|count| format!("{}\t{count}", copy::REVIEW_RUNS_UNREADABLE_LINE));
        let unavailable = self.agent_runs_unavailable.as_ref().map(|reason| {
            format!("{}\t{}", copy::REVIEW_RUNS_UNAVAILABLE, views::sanitize(reason))
        });
        self.agent_runs
            .iter()
            .map(|run_id| format!("run\t{run_id}"))
            .chain(unreadable)
            .chain(unavailable)
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum LocalReviewResult {
    Create(LocalReviewRecord),
    List(Vec<LocalReviewRecord>),
    Show(LocalReviewDetail),
    Comment(LocalReviewDetail),
}

fn review_path(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })
}

fn local_record(path: &str, value: &engine_git::LocalPullRequest) -> LocalReviewRecord {
    local_review_quality::record(LocalRepositoryIdentity::new(path), value).into()
}

fn read_refusal(reason: impl Into<LocalReviewRefusal>) -> Error {
    Error::LocalReviewRefused { reason: reason.into() }
}

fn open_review(
    store: &store::SqlStore,
    path: &str,
    id: &shared_types::LocalPullRequestId,
) -> Result<LocalReviewDetail, Error> {
    match local_review_quality::read_snapshot(Path::new(path), store, id)? {
        LocalReviewSnapshotRead::Found { record, threads } => match threads {
            LocalReviewThreadListOutcome::Listed { result } => Ok(LocalReviewDetail {
                record: (*record).into(),
                threads: result.threads,
                runs: AgentRuns::default(),
            }),
            LocalReviewThreadListOutcome::Refused { reason } => Err(read_refusal(&reason)),
        },
        LocalReviewSnapshotRead::Missing => Err(Error::RecordNotFound {
            table: REVIEW_REF_TABLE,
            detail: copy::REVIEW_MISSING.to_owned(),
        }),
        LocalReviewSnapshotRead::Unreadable { cause } => Err(read_refusal(cause)),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct HeadRuns {
    head: String,
    runs: Vec<String>,
    unreadable_agent_runs: usize,
}

fn detail_text(detail: &LocalReviewDetail) -> String {
    let mut lines = vec![
        format!(
            "{}\t{}",
            views::sanitize(&detail.record.id),
            views::sanitize(&detail.record.title)
        ),
        format!("base\t{}", views::sanitize(&detail.record.base_oid)),
        format!("head\t{}", views::sanitize(&detail.record.head_oid)),
        format!("revision\t{}", views::sanitize(&detail.record.revision_oid)),
    ];
    lines.extend(detail.runs.lines());
    for thread in &detail.threads {
        lines.push(format!("thread\t{}", views::sanitize(&thread.id)));
        for comment in &thread.comments {
            lines.push(format!(
                "  {}\t{}",
                views::sanitize(&comment.id),
                views::sanitize(&comment.body)
            ));
        }
    }
    lines.join("\n")
}

pub(super) fn parse_payload<T: DeserializeOwned>(payload: &str, label: &str) -> Result<T, Error> {
    crate::commands::json_payload::parse(payload, label, None)
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ReviewCommand {
    #[command(about = LOCAL_ABOUT)]
    Local {
        #[command(subcommand)]
        command: super::review_local::LocalCommand,
    },
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
        #[arg(help = TITLE_HELP, long, value_parser = crate::parse_text)]
        title: String,
        #[arg(help = BASE_HELP, long, value_parser = crate::parse_text)]
        base: String,
        #[arg(help = HEAD_HELP, long, value_parser = crate::parse_text)]
        head: String,
    },
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
    },
    #[command(about = RUNS_ABOUT)]
    Runs {
        #[arg(help = HEAD_HELP, long, value_parser = crate::parse_text)]
        head: String,
    },
    #[command(about = COMMENT_ABOUT)]
    Comment {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
        #[arg(help = REVISION_HELP, long, value_parser = crate::parse_text)]
        revision: String,
        #[arg(help = THREAD_HELP, long, value_parser = crate::parse_text)]
        thread: String,
        #[arg(help = COMMENT_ID_HELP, long, value_parser = crate::parse_text)]
        comment_id: String,
        #[arg(help = BODY_HELP, long, value_parser = crate::parse_text)]
        body: String,
        #[arg(help = FILE_HELP, long, requires = "line", value_parser = crate::parse_text)]
        file: Option<String>,
        #[arg(help = LINE_HELP, long, requires = "file")]
        line: Option<u32>,
        #[arg(help = OLD_HELP, long, requires = "file")]
        old: bool,
    },
    #[command(about = DRAFT_ABOUT)]
    Draft {
        #[arg(help = "JSON review draft request", long, value_name = "JSON", value_parser = crate::parse_text)]
        payload: Option<String>,
        #[command(subcommand)]
        command: Option<DraftLifecycleCommand>,
    },
    #[command(about = SUBMIT_ABOUT)]
    Submit {
        #[arg(help = "JSON review submission request", long, value_name = "JSON", value_parser = crate::parse_text)]
        payload: String,
        #[arg(help = ON_FILE_HELP, long, value_name = "COMMENT_ID", value_parser = crate::parse_text)]
        on_file: Vec<String>,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Read and submit provider reviews")]
    Provider {
        #[command(subcommand)]
        command: ProviderReviewCommand,
    },
    #[command(about = "Manage review marks")]
    Mark {
        #[command(subcommand)]
        command: ReviewMarkCommand,
    },
    #[command(about = "Analyze and inspect provider pull requests")]
    Analysis {
        #[command(subcommand)]
        command: AnalysisCommand,
    },
    #[command(about = AUTO_ABOUT)]
    Auto {
        #[command(subcommand)]
        command: AutoCommand,
    },
}

impl ReviewCommand {
    pub fn detached(&self) -> bool {
        match self {
            Self::Mark { .. } | Self::Auto { .. } => true,
            Self::Analysis { command } => command.detached(),
            Self::Provider { command } => command.detached(),
            _ => false,
        }
    }
}

pub async fn run_global(command: ReviewCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        ReviewCommand::Mark { command } => review_mark::run(command).await,
        ReviewCommand::Auto { command } => review_auto::run(command, global).await,
        ReviewCommand::Analysis { command } => review_analysis::run_global(command, global).await,
        ReviewCommand::Provider { command } if command.detached() => {
            review_provider::run_global(command, global).await
        }
        _ => Err(Error::Validation { reason: copy::REVIEW_MISSING.to_owned() }.into()),
    }
}

pub async fn run(
    command: ReviewCommand,
    target: &Target,
    global: &GlobalArgs,
    mcp: bool,
) -> Result<Output, Failure> {
    let command = match command {
        ReviewCommand::Mark { command } => return review_mark::run(command).await,
        ReviewCommand::Auto { command } => return review_auto::run(command, global).await,
        ReviewCommand::Analysis { command } if command.detached() => {
            return review_analysis::run_global(command, global).await;
        }
        ReviewCommand::Provider { command } if command.detached() => {
            return review_provider::run(command, target).await;
        }
        other => other,
    };
    let local = target.local()?;
    match command {
        ReviewCommand::Local { command } => super::review_local::run(command, target).await,
        ReviewCommand::Create { id, title, base, head } => {
            let request = engine_git::CreateLocalPullRequestRequest {
                id: engine_git::LocalPullRequestId::parse(&id)?,
                title,
                base,
                head,
            };
            let created = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
                    context.checkpoint()?;
                    let path = review_path(&canonical)?;
                    match engine_git::create_local_pull_request(
                        path,
                        &request,
                        engine_git::GitEnvironmentPolicy::HonourCaller,
                    )? {
                        engine_git::CreateLocalPullRequestOutcome::Created(value) => {
                            Ok(local_record(path, &value))
                        }
                        engine_git::CreateLocalPullRequestOutcome::Refused(reason) => {
                            Err(read_refusal(&reason))
                        }
                    }
                })
                .await?;
            Output::new(
                CREATE_COMMAND,
                &LocalReviewResult::Create(created),
                copy::REVIEW_CREATED.to_owned(),
            )
        }
        ReviewCommand::List => {
            let path = local.repository_path()?;
            let records = gitvane_core::repository_pull_requests::local_pull_request_records(path)?
                .iter()
                .map(|value| local_record(path, value))
                .collect::<Vec<_>>();
            let text = records
                .iter()
                .map(|record| {
                    format!("{}\t{}", views::sanitize(&record.id), views::sanitize(&record.title))
                })
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(LIST_COMMAND, &LocalReviewResult::List(records), text)
        }
        ReviewCommand::Show { id } => {
            let id = shared_types::LocalPullRequestId::new(id);
            let sql = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
            let path = local.repository_path()?;
            let mut detail = open_review(&sql, path, &id)?;
            let pull_request = PullRequestRef::Local(id.as_str().to_owned());
            detail.runs = AgentRuns::behind(&sql, path, pull_request).await?;
            let text = detail_text(&detail);
            Output::new(SHOW_COMMAND, &LocalReviewResult::Show(detail), text)
        }
        ReviewCommand::Runs { head } => {
            let sql = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
            let path = local.repository_path()?.to_owned();
            let head = engine_git::resolve_revision(&path, &head)?;
            let pull_request = PullRequestRef::Head(head.clone());
            let found = runs_behind_pull_request(&sql, path, pull_request, None).await?;
            let mut result = HeadRuns { head, runs: Vec::new(), unreadable_agent_runs: 0 };
            if let Some(found) = found {
                result.runs.extend(found.runs.iter().map(|run| run.run_id.to_hex()));
                result.unreadable_agent_runs += found.unreadable;
            }
            let mut lines = result.runs.clone();
            if result.unreadable_agent_runs > 0 {
                lines.push(format!(
                    "{}\t{}",
                    copy::REVIEW_RUNS_UNREADABLE_LINE,
                    result.unreadable_agent_runs
                ));
            }
            Output::new(RUNS_COMMAND, &result, lines.join("\n"))
        }
        ReviewCommand::Comment { id, revision, thread, comment_id, body, file, line, old } => {
            let author = if mcp {
                shared_types::LocalReviewAuthor::Agent { name: MCP_COMMENT_AUTHOR.to_owned() }
            } else {
                shared_types::LocalReviewAuthor::Human
            };
            let id = engine_git::LocalPullRequestId::parse(&id)?;
            let created_at = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error| {
                repo_error(
                    REVIEW_TIME_OPERATION,
                    None,
                    format!("{}: {error}", copy::REVIEW_CLOCK_INVALID),
                )
            })?;
            let created_at = i64::try_from(created_at.as_secs()).map_err(|error| {
                repo_error(
                    REVIEW_TIME_OPERATION,
                    None,
                    format!("{}: {error}", copy::REVIEW_CLOCK_INVALID),
                )
            })?;
            let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
            let detail = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
                    context.checkpoint()?;
                    let path = review_path(&canonical)?;
                    let threads = ReviewThreads::open(&sql, path, &id)?;
                    let expected_revision_oid =
                        shared_types::LocalPullRequestRevisionOid::new(revision);
                    let result = match (file, line) {
                        (Some(file_path), Some(line)) => {
                            threads.create(&shared_types::CreateLocalReviewThreadRequest {
                                repository_path: path.to_owned(),
                                local_pull_request_id: shared_types::LocalPullRequestId::new(
                                    id.as_str(),
                                ),
                                expected_revision_oid,
                                thread_id: thread,
                                comment_id,
                                author,
                                body,
                                created_at,
                                file_path,
                                side: if old {
                                    shared_types::DiffSide::Old
                                } else {
                                    shared_types::DiffSide::New
                                },
                                line,
                            })?
                        }
                        (None, None) => {
                            threads.reply(&shared_types::ReplyLocalReviewThreadRequest {
                                repository_path: path.to_owned(),
                                local_pull_request_id: shared_types::LocalPullRequestId::new(
                                    id.as_str(),
                                ),
                                expected_revision_oid,
                                thread_id: thread,
                                comment_id,
                                author,
                                body,
                                created_at,
                            })?
                        }
                        _ => {
                            return Err(Error::Validation {
                                reason: copy::REVIEW_FILE_LINE_REQUIRED.to_owned(),
                            });
                        }
                    };
                    match result {
                        shared_types::LocalReviewThreadMutationOutcome::Updated { .. } => {
                            let id = shared_types::LocalPullRequestId::new(id.as_str());
                            open_review(&sql, path, &id)
                        }
                        shared_types::LocalReviewThreadMutationOutcome::Refused { reason } => {
                            Err(read_refusal(&reason))
                        }
                    }
                })
                .await?;
            let text = format!("{}\n{}", copy::REVIEW_COMMENT_SAVED, detail_text(&detail));
            Output::new(COMMENT_COMMAND, &LocalReviewResult::Comment(detail), text)
        }
        ReviewCommand::Draft { payload: Some(payload), command: None } => {
            let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
            let request: SaveReviewDraftRequest =
                parse_payload(&payload, &copy::REVIEW_DRAFT_INVALID)?;
            linked_account(&sql, local).await?;
            let common = local.admission()?.common().to_path_buf();
            let sql = Arc::clone(&sql);
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(
                        gitvane_core::cli_provider::save_draft_for_checkout_impl(
                            &sql, &common, request,
                        ),
                    )
                })
                .await?;
            Output::new(DRAFT_COMMAND, &result, copy::REVIEW_DRAFT_SAVED.to_owned())
        }
        ReviewCommand::Draft { payload: None, command: Some(command) } => {
            review_lifecycle::run(command, target).await
        }
        ReviewCommand::Draft { payload: None, command: None } => {
            Err(Error::Validation { reason: copy::REVIEW_DRAFT_INPUT_REQUIRED.to_owned() }.into())
        }
        ReviewCommand::Draft { payload: Some(_), command: Some(_) } => {
            Err(Error::Validation { reason: copy::REVIEW_DRAFT_INPUT_CONFLICT.to_owned() }.into())
        }
        ReviewCommand::Submit { payload, on_file, confirm, token } => {
            let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
            let request: SubmitReviewDraftRequest =
                parse_payload(&payload, &copy::REVIEW_SUBMISSION_INVALID)?;
            let linked = linked_account(&sql, local).await?;
            let common = local.admission()?.common().to_path_buf();
            let draft_id = &request.review_draft_id;
            super::review_lifecycle::fetch_base(&sql, local, draft_id, &on_file).await?;
            let listing = {
                let sql = Arc::clone(&sql);
                let (common, draft_id) = (common.clone(), draft_id.clone());
                local
                    .stack_mutation(MutationInterruption::Unsupported, move |_, context| {
                        context.checkpoint()?;
                        gitvane_core::stack_journal::block_on(draft_listing(
                            &sql, &common, &draft_id,
                        ))
                    })
                    .await?
            };
            let mut chosen = on_file.clone();
            chosen.sort();
            chosen.dedup();
            let revision = listing.revision.clone();
            let shown = (request.clone(), revision.clone(), chosen);
            let Some(confirm) = confirm else {
                let token = confirmation_token(&shown)?;
                return submit_preview(request, listing, token);
            };
            require_confirmation(&confirm, &shown)?;
            let connection =
                linked.connect(&sql, token.provider_token(&linked.profile)?, SpendCaller::Cli)?;
            let sql = Arc::clone(&sql);
            interrupted::reaching(interrupted::PROVIDER);
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(linked.submit_draft(
                        &connection,
                        &sql,
                        &common,
                        request,
                        revision,
                        &on_file,
                    ))
                })
                .await?;
            submit_review_output(result)
        }
        ReviewCommand::Provider { command } => review_provider::run(command, target).await,
        ReviewCommand::Mark { command } => review_mark::run(command).await,
        ReviewCommand::Analysis { command } => review_analysis::run_global(command, global).await,
        ReviewCommand::Auto { command } => review_auto::run(command, global).await,
    }
}
